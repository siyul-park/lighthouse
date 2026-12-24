//! The report of a run as the graph keeps it: what the run is besides the
//! files (its state), asked of `report(scope)` before any rule is, and stated
//! to it after the rules have run. A run that no input has moved since is the
//! report the graph holds; one that something moved runs as it always did.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use lighthouse_plugin::{Asked, Read, Said, quiet_report, set_run, state_report};
use lighthouse_protocol::hash::Hasher;
use serde::{Deserialize, Serialize};

use super::*;
use crate::{cache, tools};

/// What a run reports, as it is kept.
#[derive(Serialize, Deserialize)]
pub(super) struct Body {
    #[serde(with = "lighthouse_model::kept")]
    diagnostics: Vec<Diagnostic>,
    notices: BTreeSet<String>,
    incomplete: Vec<Incomplete>,
    reported: Vec<PathBuf>,
    ran: Vec<String>,
    unjudged: Vec<String>,
    attributes: Vec<(Fingerprint, Value)>,
    params: Vec<(Fingerprint, Params)>,
    active: Vec<String>,
    #[serde(with = "lighthouse_model::kept")]
    reviews: Vec<Diagnostic>,
    suppressed: Vec<Suppressed>,
    /// The findings nodes whose answer may not be kept, with what each said:
    /// the report is that of the project while each says the same.
    asked: Vec<(Read, Said)>,
}

impl Body {
    /// The nodes to ask again before the report is that of this run.
    pub(super) fn asked(&self) -> Asked {
        self.asked.iter().cloned().collect()
    }

    /// Puts the report in `run`.
    pub(super) fn report(self, run: &mut Run) {
        run.diagnostics = self.diagnostics;
        run.notices = self.notices;
        run.incomplete = self.incomplete;
        run.reported = self.reported;
        run.ran = self.ran;
        run.unjudged = self.unjudged;
        run.attributes = self.attributes.into_iter().collect::<BTreeMap<_, _>>();
        run.params = self.params.into_iter().collect::<BTreeMap<_, _>>();
        run.active = self.active;
        run.reviews = self.reviews;
        run.suppressed = self.suppressed;
    }
}

/// What a run is besides the files it reads, and the report it asks for.
pub(super) struct Reporting {
    /// The reported paths: the node of the report.
    scope: String,
    /// What the run is made of, apart from the files and the index.
    basis: String,
}

impl Engine {
    /// The report `selected` over `scopes` asks for, or `None` when what it
    /// reports is not a function of the graph: a rule asks a model.
    pub(super) fn reporting(
        &self,
        selected: &[&dyn Checker],
        (scopes, only): (&Scopes, &[String]),
        (models, run): (&dyn lighthouse_plugin::Models, &Run),
    ) -> Option<Reporting> {
        let asks = selected
            .iter()
            .any(|rule| rule.reviews() && models.asks(&rule.manifest().id));
        if asks || self.models.collect {
            return None;
        }
        let mut hasher = Hasher::new();
        hasher.update(cache::build_identity());
        hasher.update(format!(
            "{only:?}{:?}{:?}{:?}",
            run.incomplete, self.active, self.models
        ));
        hasher.update(&self.setup);
        let tools: BTreeSet<String> = selected
            .iter()
            .flat_map(|rule| rule.manifest().tools.iter().cloned())
            .collect();
        hasher.update(tools::state(
            &self.ws.root,
            &tools.into_iter().collect::<Vec<_>>(),
        ));
        for rule in selected {
            hasher.update(self.rule_setting(*rule));
        }
        Some(Reporting {
            scope: format!("{scopes:?}"),
            basis: hasher.hex(),
        })
    }

    /// Sets the state of the run and gives the report the graph has for it,
    /// when no input has moved since that report was verified.
    pub(super) fn recall(&self, reporting: &Reporting, tree: &str, run: &Run) -> Option<Body> {
        let mut guard = self.lock_graph();
        let graph = guard.as_mut()?;
        let state = reporting.state(tree, &run.timings.answers);
        set_run(graph, state).ok()?;
        let body = quiet_report(graph, &reporting.scope).ok()??;
        serde_json::from_str(&body).ok()
    }

    /// States what `run` reports to the graph, made of the findings `reads`.
    /// A report that cannot be stated is not kept, and the next run is asked.
    pub(super) fn remember(
        &self,
        graph: &Graph,
        reporting: &Reporting,
        (reads, asked): (Vec<Read>, Asked),
        run: &Run,
    ) {
        let body = Body {
            diagnostics: run.diagnostics.clone(),
            notices: run.notices.clone(),
            incomplete: run.incomplete.clone(),
            reported: run.reported.clone(),
            ran: run.ran.clone(),
            unjudged: run.unjudged.clone(),
            attributes: run.attributes.clone().into_iter().collect(),
            params: run.params.clone().into_iter().collect(),
            active: run.active.clone(),
            reviews: run.reviews.clone(),
            suppressed: run.suppressed.clone(),
            asked: asked.into_iter().collect(),
        };
        let Ok(text) = serde_json::to_string(&body) else {
            return;
        };
        let _ = state_report(graph, &reporting.scope, (reads, text));
    }
}

impl Reporting {
    /// The state of the run on a project of root hash `tree` whose providers
    /// answered as `index`.
    fn state(&self, tree: &str, index: &str) -> String {
        let mut hasher = Hasher::new();
        hasher.update(&self.basis);
        hasher.update(tree);
        hasher.update(index);
        hasher.hex()
    }
}
