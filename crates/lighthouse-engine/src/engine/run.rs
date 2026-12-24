//! One run of the engine: choose the rules, load the project, apply the rules,
//! suppress what the source waives and give every finding its identity.

use super::judging::Judgment;
use super::models::Tally;
use super::*;
use lighthouse_graph::Durability;
use lighthouse_model::ucm::{CodeModel, Held, View};
use lighthouse_plugin::{PROJECT_STATE, Runtime, THIS_RUN};
use lighthouse_protocol::Span;
use lighthouse_protocol::hash::Hasher;
use std::time::{SystemTime, UNIX_EPOCH};

/// What a run that is not answered by the report of the graph goes on with:
/// the files read, what the model states of them and the report that stands if
/// the rules it may not keep the answer of say the same.
type Loaded = (Vec<Input>, Stated, Option<report::Body>);

impl Engine {
    /// Brings the cache under its limit after a run, whichever way the run
    /// ended: one that the graph's report answers, or that failed, wrote too.
    pub(super) fn finished(&self, run: Result<Run, Error>) -> Result<Run, Error> {
        let started = Instant::now();
        let trimmed = crate::cache::fit(self.cache.as_ref(), self.lock_graph().as_mut());
        run.map(|mut run| {
            run.notices.extend(trimmed);
            run.timings.cache = started.elapsed();
            run
        })
    }

    pub(super) fn run(
        &self,
        scopes: Scopes,
        parts: Vec<Incomplete>,
        only: &[String],
        (overlays, reuse, tally): (&Overlays, bool, Arc<Tally>),
    ) -> Result<Run, Error> {
        let selected = self.select_checkers(only);
        let ran: BTreeSet<String> = selected.iter().map(|r| r.manifest().id.clone()).collect();
        let mut run = Run {
            incomplete: self.startup.iter().cloned().chain(parts).collect(),
            ran: ran.iter().cloned().collect(),
            active: self.active.iter().cloned().collect(),
            ..Run::default()
        };
        run.keyed.clone_from(&run.incomplete);
        let models = RunModels::new(self, &scopes, self.open_cache().transpose(), tally);
        let reporting = (reuse && overlays.is_empty())
            .then(|| self.reporting(&selected, (&scopes, only), (&models, &run)))
            .flatten();
        let Some((inputs, stated, standing)) =
            self.load(&selected, overlays, (reporting.as_ref(), &mut run))?
        else {
            // The report of an earlier run stands: of the models there is
            // only whether their answers can be kept.
            run.notices.extend(models.pool.finish());
            return Ok(run);
        };
        let directives = Directives::default();
        // The rules read what the run stands in place of files, as the
        // providers do.
        let workspace = Workspace {
            overlays: overlays.clone(),
            ..self.ws.clone()
        };
        let mut guard = self.lock_graph();
        let Some(graph) = guard.as_mut() else {
            return Err(Error::Graph(lighthouse_graph::Error::Encode(
                "the graph is not open".to_owned(),
            )));
        };
        if let Some(attribute_source) = self.registry.attribute_source() {
            attribute_source.inputs(graph, &selected, &workspace)?;
        }
        let refs: Vec<&Input> = inputs.iter().collect();
        let judgment = Judgment {
            rules: &selected,
            inputs: &refs,
            project: &stated,
            models: &models,
            overlaid: !workspace.overlays.is_empty(),
        };
        let mut project = Hasher::new();
        project.update(&self.setup);
        project.update(&run.timings.files.tree);
        // What the providers answered, and the files outside the project they
        // read, which a program may read too.
        project.update(&run.timings.answers);
        graph.set_input(&PROJECT_STATE, &(), project.hex(), Durability::Volatile)?;
        // A program may ask for another value at every run.
        if selected
            .iter()
            .any(|rule| !rule.manifest().tools.is_empty())
        {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            graph.set_input(&THIS_RUN, &(), format!("{now:?}"), Durability::Volatile)?;
        }
        // Of this run alone, not of one that failed before it.
        Runtime::of(graph)?.forget_asked();
        if let Some(body) = standing {
            if self.ask_again(graph, &judgment, &body.asked(), &mut run.timings)? {
                body.report(&mut run);
                run.notices.extend(models.pool.finish());
                Self::commit(graph, &mut run);
                return Ok(run);
            }
            Runtime::of(graph)?.repeat_failures();
        }
        let plan = self.plan(&judgment, false)?;
        let reads = plan.nodes();
        let started = Instant::now();
        self.judging_inputs(graph, &plan, &judgment)?;
        run.timings.commands = started.elapsed();
        {
            let scene = Scene {
                workspace: &workspace,
                rules: &selected,
                inputs: &inputs,
                stated: &stated,
                directives: &directives,
                models: &models,
                graph,
            };
            let (mut found, unsettled) = self.collect(&scene, plan, &mut run)?;
            let started = Instant::now();
            let held = Held::default();
            let view = View::new(graph, &held)?;
            // A finding's identity is given before any directive takes it out, so
            // that it is the same whether or not one allows it or its equals, and
            // whether or not a model decided it or its equals.
            let ordinal = distinguish(&mut found, &view, stated.shared());
            // Nothing was looked for by a rule whose model check did not run,
            // so none of its directives is known to be unused.
            run.unjudged = models.unjudged(&selected);
            let mut unsettled = unsettled;
            unsettled.extend(run.unjudged.iter().map(|id| (id.clone(), None)));
            let found = self.suppress(
                found,
                (&scene, &view),
                (&ran, &unsettled),
                &scopes,
                &mut run,
            )?;
            self.describe((found, ordinal), (&scene, &view), &mut run)?;
            if let Some(failed) = view.failure() {
                return Err(failed.into());
            }
            run.timings.fingerprints = started.elapsed();
        }
        run.notices.extend(models.notice(&run.unjudged));
        Self::conclude(&mut run, &models);
        run.incomplete.sort();
        run.incomplete.dedup();
        run.reported = scopes.0.clone();
        // A run with an incomplete part its key does not decide is not the report of the
        // project: the next one tries again.
        // What a rule said that is not to be kept (a program that takes a
        // variable of the host, found something without saying what it reads,
        // or did not finish) is kept with the report, to be asked again.
        let asked = Runtime::of(graph)?.answers();
        let (again, reads): (Vec<_>, Vec<_>) =
            reads.into_iter().partition(|node| asked.contains_key(node));
        // An answer that is no node of the plan cannot be asked alone.
        if let Some(reporting) = reporting
            .as_ref()
            .filter(|_| again.len() == asked.len() && !run.has_unkeyed_gap(&asked))
        {
            self.remember(graph, reporting, (reads, asked), &run);
        }
        Self::commit(graph, &mut run);
        run.read = inputs
            .iter()
            .map(|input| (input.file.path.clone(), input.sha256.clone()))
            .collect();
        Ok(run)
    }

    /// Writes what the run set in the graph.
    fn commit(graph: &mut Graph, run: &mut Run) {
        let started = Instant::now();
        let committed = graph.commit();
        run.timings.commit += started.elapsed();
        if let Err(e) = committed {
            run.notices.insert(format!("the graph was not saved: {e}"));
        }
    }

    /// Takes what the models say of the run, and closes their answer cache.
    fn conclude(run: &mut Run, models: &RunModels<'_>) {
        run.questions = models.subjects();
        run.probabilities = models.probabilities();
        run.usage = models.pool.tally().usage();
        run.notices.extend(models.pool.finish());
    }

    /// Rejects a rule that is unknown or not enabled.
    pub(super) fn validate_only(&self, only: &[String]) -> Result<(), Error> {
        for id in only {
            if self.registry.checker(id).is_none() {
                return Err(Error::UnknownRule(id.clone()));
            }
            if !self.active.contains(id) {
                return Err(Error::RuleNotEnabled(id.clone()));
            }
        }
        Ok(())
    }

    /// The rules a run applies: those named, else every enforced active one.
    fn select_checkers(&self, only: &[String]) -> Vec<&dyn Checker> {
        self.active
            .iter()
            .filter(|id| only.is_empty() || only.contains(id))
            .filter_map(|id| self.registry.checker(id))
            .filter(|rule| {
                let id = &rule.manifest().id;
                !self.unenforced.contains(id) || only.contains(id)
            })
            .collect()
    }

    /// Reads the files, has the providers index them, and finds the project's
    /// own documents when a selected rule is about them.
    fn load(
        &self,
        selected: &[&dyn Checker],
        overlays: &Overlays,
        (reporting, run): (Option<&report::Reporting>, &mut Run),
    ) -> Result<Option<Loaded>, Error> {
        let started = Instant::now();
        let detected = self.detect(overlays, |rel| self.claimed(rel))?;
        run.notices.extend(detected.listing.notices.iter().cloned());
        run.notices.extend(detected.notices.iter().cloned());
        let listing = &detected.listing;
        let inputs = self.read(&detected, overlays, run);
        run.timings.read = started.elapsed();
        run.timings.files = detected.timing.clone();
        let Some((inputs, project, standing)) = self.build_project(
            inputs,
            overlays,
            (reporting.map(|r| (r, detected.timing.tree.as_str())), run),
        ) else {
            return Ok(None);
        };
        let documented = selected
            .iter()
            .any(|rule| self.documented.contains(&rule.manifest().id));
        if !documented {
            return Ok(Some((inputs, project, standing)));
        }
        let found = Documents::scan(&self.ws.root, &listing.files, overlays);
        run.notices.extend(found.notices);
        let attributes =
            self.document_attributes((selected, &inputs), &found.documents, &mut run.notices);
        let documents = lighthouse_plugin::Documents::new(found.documents, attributes);
        Ok(Some((inputs, project.with_documents(documents), standing)))
    }

    /// Applies the rules and keeps what they found, noticed and could not
    /// finish.
    fn collect(
        &self,
        scene: &Scene,
        plan: super::judging::Plan,
        run: &mut Run,
    ) -> Result<Collected, Error> {
        let started = Instant::now();
        let applied = self.judge_plan(scene, plan, &mut run.timings)?;
        run.timings.rules = started.elapsed();
        run.timings.add_rules(applied.times);
        run.notices.extend(applied.notices);
        run.incomplete.extend(applied.incomplete);
        Ok((applied.found, applied.unsettled))
    }

    /// Takes out what an `allow` directive waives, subjects left to review
    /// among it, and what lies outside the reported paths; the waived findings
    /// and the subjects left go to the run.
    fn suppress(
        &self,
        found: Vec<Diagnostic>,
        (scene, model): (&Scene, &dyn CodeModel),
        (ran, unsettled): (&BTreeSet<String>, &Unsettled),
        scopes: &Scopes,
        run: &mut Run,
    ) -> Result<Vec<Diagnostic>, Error> {
        let texts: BTreeMap<&Path, &str> = scene
            .inputs
            .iter()
            .map(|i| (i.file.path.as_path(), i.text.as_str()))
            .collect();
        let text = |path: &Path| texts.get(path).copied();
        let syntax = |language: &str| self.language(language).map(|p| &p.manifest().comments);
        let gate = directives::Gate {
            active: &self.active,
            selected: ran,
            unsettled,
            text: &text,
            rules: &self.rule_nodes,
            syntax: &syntax,
        };
        let applied = directives::apply(found, model, &gate);
        let (reviews, mut kept): (Vec<_>, Vec<_>) =
            applied.kept.into_iter().partition(|d| d.review.is_some());
        run.reviews = reviews;
        kept.extend(self.judge_after_suppression(scene, applied.directives, run)?);
        kept.retain(|d| scopes.contains(&d.file));
        run.reviews.retain(|d| scopes.contains(&d.file));
        in_order(&mut run.reviews);
        run.suppressed = applied
            .allowed
            .into_iter()
            .filter(|a| scopes.contains(&a.diagnostic.file))
            .collect();
        Ok(kept)
    }

    /// Gives the findings made after suppression their identity, and each
    /// finding and subject left to review the attributes and params it was
    /// judged with, and puts them in the run.
    fn describe(
        &self,
        (mut found, mut ordinal): (Vec<Diagnostic>, BTreeSet<Fingerprint>),
        (scene, model): (&Scene, &dyn CodeModel),
        run: &mut Run,
    ) -> Result<(), Error> {
        ordinal.extend(distinguish(&mut found, model, scene.stated.shared()));
        let attributes = FindingAttributes::new(
            (model, scene.graph),
            self.registry.attribute_source(),
            scene.inputs,
        );
        let described = || found.iter().chain(&run.reviews);
        run.attributes = described()
            .map(|d| {
                let mut attributes = attributes.of(d)?;
                if ordinal.contains(&d.fingerprint) {
                    attributes["ordinal"] = Value::Bool(true);
                }
                Ok((d.fingerprint.clone(), attributes))
            })
            .collect::<Result<_, Error>>()?;
        run.params = self.params_of(described(), scene.stated)?;
        run.diagnostics = found;
        Ok(())
    }

    /// The params the configuration resolves for each finding's rule at its
    /// file (project-scope rules at the project).
    fn params_of<'d>(
        &self,
        found: impl Iterator<Item = &'d Diagnostic>,
        stated: &Stated,
    ) -> Result<BTreeMap<Fingerprint, Params>, Error> {
        let mut params = BTreeMap::new();
        for d in found {
            let project_scope = self
                .registry
                .checker(&d.rule_id)
                .is_some_and(|r| r.manifest().scope == RunScope::Project);
            let (path, lang) = match stated.file(&d.file) {
                Some(file) if !project_scope => (file.path.as_path(), file.language.as_str()),
                _ => (Path::new(""), ""),
            };
            let rules = self.config.resolve(path, lang, &self.projects)?;
            let found = rules.get(&d.rule_id).map(|c| c.params.clone());
            params.insert(d.fingerprint.clone(), found.unwrap_or_default());
        }
        Ok(params)
    }
}

/// Sorts findings by file, position and rule.
fn in_order(found: &mut [Diagnostic]) {
    found.sort_by(|a, b| {
        (&a.file, a.span.start, &a.rule_id).cmp(&(&b.file, b.span.start, &b.rule_id))
    });
}

/// Orders the findings, says once those of a `shared` place and makes their
/// fingerprints unique, returning those that rest on an ordinal. A finding
/// that is unique already keeps its own.
fn distinguish(
    found: &mut Vec<Diagnostic>,
    model: &dyn CodeModel,
    shared: &[(PathBuf, Span)],
) -> BTreeSet<Fingerprint> {
    in_order(found);
    once(found, shared);
    Diagnostic::disambiguate(found, |d| model.discriminator(d))
}

/// Keeps the first of the findings that say the same of the same place of a
/// text that two regions or more stand on, each of which finds it: a finding,
/// a subject left to review and one a tool suppressed apart. Elsewhere two
/// findings alike are two findings.
fn once(found: &mut Vec<Diagnostic>, shared: &[(PathBuf, Span)]) {
    let mut said = BTreeSet::new();
    found.retain(|d| {
        let within = |(path, place): &(PathBuf, Span)| {
            *path == d.file && place.start <= d.span.start && d.span.end <= place.end
        };
        !shared.iter().any(within)
            || said.insert((
                d.rule_id.clone(),
                d.file.clone(),
                d.span,
                d.message.clone(),
                d.review.is_some(),
                d.suppression.is_some(),
            ))
    });
}

#[cfg(test)]
mod tests {
    use lighthouse_model::{Abstained, Severity};

    use super::*;

    #[test]
    fn once_keeps_what_says_something_else_and_what_no_two_regions_stand_on() {
        let said = |line: u32, message: &str, review: Option<Abstained>| {
            let fingerprint = Fingerprint::new("a/b", "s", message);
            let span = Span::at(line, 1);
            let mut found =
                Diagnostic::new("a/b", Severity::Warn, message, "f.yaml", span, fingerprint);
            found.review = review;
            found
        };
        let mut found = vec![
            said(1, "one", Some(Abstained::Undecided)),
            said(1, "one", None),
            said(1, "one", None),
            said(1, "another", None),
            said(9, "one", None),
            said(9, "one", None),
        ];

        once(&mut found, &[("f.yaml".into(), Span::at(1, 1))]);

        let kept: Vec<_> = found
            .iter()
            .map(|d| (d.span.start.line, d.message.as_str(), d.review.is_some()))
            .collect();
        let expected = [
            (1, "one", true),
            (1, "one", false),
            (1, "another", false),
            (9, "one", false),
            (9, "one", false),
        ];
        assert_eq!(kept, expected);
    }
}
