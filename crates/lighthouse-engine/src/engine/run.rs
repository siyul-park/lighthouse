//! One run of the engine: choose the rules, load the project, apply the rules,
//! suppress what the source waives and give every finding its identity.

use super::judging::Judgment;
use super::*;
use lighthouse_graph::Durability;
use lighthouse_model::ucm::{Held, Model, View};
use lighthouse_plugin::{PROJECT_STATE, THIS_RUN};
use lighthouse_protocol::hash::Hasher;
use std::time::{SystemTime, UNIX_EPOCH};

/// What a run that is not answered by the report of the graph goes on with:
/// the files read and what the model states of them.
type Loaded = (Vec<Input>, Stated);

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
        gaps: Vec<Incomplete>,
        only: &[String],
        (overlays, reuse): (&Overlays, bool),
    ) -> Result<Run, Error> {
        let selected = self.select_rules(only);
        let ran: BTreeSet<String> = selected.iter().map(|r| r.manifest().id.clone()).collect();
        let mut run = Run {
            incomplete: self.startup.iter().cloned().chain(gaps).collect(),
            ran: ran.iter().cloned().collect(),
            active: self.active.iter().cloned().collect(),
            ..Run::default()
        };
        run.keyed.clone_from(&run.incomplete);
        let cache = self.open_cache().and_then(|opened| {
            opened
                .map_err(|e| {
                    run.notices
                        .insert(format!("the result cache is not used: {e}"));
                })
                .ok()
        });
        let models = RunModels::new(self, &scopes, cache.as_ref());
        let reporting = (reuse && overlays.is_empty())
            .then(|| self.reporting(&selected, (&scopes, only), (&models, &run)))
            .flatten();
        let Some((inputs, stated)) =
            self.load(&selected, overlays, (reporting.as_ref(), &mut run))?
        else {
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
        if let Some(pulling) = self.registry.pulling() {
            pulling.inputs(graph, &selected, &workspace)?;
        }
        let analyses = self.analyze(graph, (&selected, &inputs), &mut run.timings)?;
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
        let unstated: BTreeSet<&str> = selected
            .iter()
            .filter(|rule| rule.reads_project())
            .map(|rule| rule.manifest().id.as_str())
            .collect();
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
        let plan = self.plan(&judgment, false)?;
        let reads = plan.nodes();
        let started = Instant::now();
        self.judging_inputs(graph, &plan, &judgment)?;
        run.timings.commands = started.elapsed();
        let unkept;
        {
            let scene = Scene {
                workspace: &workspace,
                rules: &selected,
                inputs: &inputs,
                stated: &stated,
                analyses: &analyses,
                directives: &directives,
                models: &models,
                graph,
            };
            let (found, unsettled) = self.collect(&scene, plan, &mut run)?;
            // Before the paths reported cut them: a finding outside them is as
            // much one that something unseen may have caused.
            unkept = found
                .iter()
                .chain(&run.reviews)
                .any(|d| unstated.contains(d.rule_id.as_str()));
            let started = Instant::now();
            let held = Held::default();
            let view = View::new(graph, &held)?;
            let found = self.suppress(
                found,
                (&scene, &view),
                (&ran, &unsettled),
                &scopes,
                &mut run,
            )?;
            self.identify(found, (&scene, &view), &mut run)?;
            if let Some(failed) = view.failure() {
                return Err(failed.into());
            }
            run.timings.fingerprints = started.elapsed();
        }
        run.notices.extend(models.unjudged(&selected));
        Self::conclude(&mut run, (&models, cache.as_ref()));
        run.incomplete.sort();
        run.incomplete.dedup();
        run.reported = scopes.0.clone();
        // A run with a gap its key does not decide is not the report of the
        // project: the next one tries again.
        // Nor is one of a run in which a program that does not say what it
        // reads found something: it is asked again.
        if let Some(reporting) = reporting
            .as_ref()
            .filter(|_| !run.has_unkeyed_gap() && !unkept)
        {
            self.remember(graph, reporting, reads, &run);
        }
        let started = Instant::now();
        let committed = graph.commit();
        run.timings.commit += started.elapsed();
        if let Err(e) = committed {
            run.notices.insert(format!("the graph was not saved: {e}"));
        }
        run.read = inputs
            .iter()
            .map(|input| (input.file.path.clone(), input.sha256.clone()))
            .collect();
        Ok(run)
    }

    /// Takes what the models say of the run, and closes the result cache.
    fn conclude(run: &mut Run, (models, cache): (&RunModels<'_>, Option<&Cache>)) {
        run.questions = models.subjects();
        run.probabilities = models.probabilities();
        run.usage = models.usage();
        run.notices.extend(models.finish());
        if let Some(cache) = cache
            && let Err(e) = cache.finish()
        {
            run.notices
                .insert(format!("the result cache was not saved: {e}"));
        }
    }

    /// Rejects a rule that is unknown or not enabled.
    pub(super) fn validate_only(&self, only: &[String]) -> Result<(), Error> {
        for id in only {
            if self.registry.rule(id).is_none() {
                return Err(Error::UnknownRule(id.clone()));
            }
            if !self.active.contains(id) {
                return Err(Error::RuleNotEnabled(id.clone()));
            }
        }
        Ok(())
    }

    /// The rules a run applies: those named, else every enforced active one.
    fn select_rules(&self, only: &[String]) -> Vec<&dyn Rule> {
        self.active
            .iter()
            .filter(|id| only.is_empty() || only.contains(id))
            .filter_map(|id| self.registry.rule(id))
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
        selected: &[&dyn Rule],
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
        let Some((inputs, project)) = self.build_project(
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
            return Ok(Some((inputs, project)));
        }
        let found = Documents::scan(&self.ws.root, &listing.files, overlays);
        run.notices.extend(found.notices);
        let attributes =
            self.document_attributes((selected, &inputs), &found.documents, &mut run.notices);
        let documents = lighthouse_plugin::Documents::new(found.documents, attributes);
        Ok(Some((inputs, project.with_documents(documents))))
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
        let (reviews, found) = applied.found.into_iter().partition(|d| d.review.is_some());
        run.reviews = reviews;
        Ok((found, applied.unsettled))
    }

    /// Takes out what an `allow` directive waives and what lies outside the
    /// reported paths; the waived findings go to the run.
    fn suppress(
        &self,
        found: Vec<Diagnostic>,
        (scene, model): (&Scene, &dyn Model),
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
        let mut kept = applied.kept;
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

    /// Orders the findings, gives each its identity and the attributes and options
    /// it was judged with, and puts them in the run.
    fn identify(
        &self,
        mut found: Vec<Diagnostic>,
        (scene, model): (&Scene, &dyn Model),
        run: &mut Run,
    ) -> Result<(), Error> {
        in_order(&mut found);
        let ordinal = Diagnostic::disambiguate(&mut found, |d| model.discriminator(d));
        let attributes = FindingAttributes::new(model, scene.analyses, scene.inputs);
        run.attributes = found
            .iter()
            .map(|d| {
                let mut attributes = attributes.of(d);
                if ordinal.contains(&d.fingerprint) {
                    attributes["ordinal"] = Value::Bool(true);
                }
                (d.fingerprint.clone(), attributes)
            })
            .collect();
        run.options = self.options_of(&found, scene.stated)?;
        run.diagnostics = found;
        Ok(())
    }

    /// The options the configuration resolves for each finding's rule at its
    /// file (project-scope rules at the project).
    fn options_of(
        &self,
        found: &[Diagnostic],
        stated: &Stated,
    ) -> Result<BTreeMap<Fingerprint, Options>, Error> {
        let mut options = BTreeMap::new();
        for d in found {
            let project_scope = self
                .registry
                .rule(&d.rule_id)
                .is_some_and(|r| r.manifest().scope == RunScope::Project);
            let (path, lang) = match stated.file(&d.file) {
                Some(file) if !project_scope => (file.path.as_path(), file.lang.as_str()),
                _ => (Path::new(""), ""),
            };
            let rules = self.config.resolve(path, lang, &self.projects)?;
            let found = rules.get(&d.rule_id).map(|c| c.params.clone());
            options.insert(d.fingerprint.clone(), found.unwrap_or_default());
        }
        Ok(options)
    }
}

/// Sorts findings by file, position and rule.
fn in_order(found: &mut [Diagnostic]) {
    found.sort_by(|a, b| {
        (&a.file, a.span.start, &a.rule_id).cmp(&(&b.file, b.span.start, &b.rule_id))
    });
}
