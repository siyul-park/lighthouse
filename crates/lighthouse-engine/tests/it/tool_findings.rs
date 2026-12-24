//! What a wrapped tool says besides its findings: its own suppressions, and
//! the notices a rule pushes.

use lighthouse_model::{
    Diagnostic, Fingerprint, Params, Position, RunScope, Severity, Span, Suppression,
    SuppressionKind, ucm::Applicability,
};
use lighthouse_plugin::{Checker, CheckerManifest, Context, Error as PluginError};

use crate::support::{Double, engine_of, project};

/// Reports one finding the tool suppressed itself and one it did not, and
/// says what it left out.
struct Wrapped(CheckerManifest);

impl Checker for Wrapped {
    fn manifest(&self) -> &CheckerManifest {
        &self.0
    }

    fn validate(&self, _: &Params) -> Result<(), PluginError> {
        Ok(())
    }

    fn check(&self, ctx: &Context, _: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let (file, _) = ctx.file.expect("a file rule");
        ctx.notices.push("tool: 2 result(s) were dropped");
        let at = Position { line: 1, col: 1 };
        let finding = |message: &str, n: usize| {
            Diagnostic::new(
                &self.0.id,
                Severity::Error,
                message,
                &file.path,
                Span { start: at, end: at },
                Fingerprint::new(&self.0.id, "f", message).occurrence(n),
            )
        };
        let mut waived = finding("waived by the tool", 0);
        waived.suppression = Some(Suppression::in_source("known"));
        Ok(vec![waived, finding("open", 1)])
    }
}

fn tool() -> Double {
    let wrapped = Wrapped(CheckerManifest {
        id: "tool/wrapped".to_owned(),
        uid: None,
        severity: Severity::Error,
        scope: RunScope::File,
        description: String::new(),
        docs: String::new(),
        capabilities: Vec::new(),
        applicability: Applicability::default(),
        digest: None,
        tools: Vec::new(),
    });
    Double::new("tool", vec![Box::new(wrapped)], Vec::new())
}

#[test]
fn a_finding_the_tool_suppressed_is_reported_suppressed_and_its_notices_reach_the_run() {
    let dir = project("fn a\n");
    let engine = engine_of(&dir, &[tool()], r#""tool/wrapped" = "error""#);

    let out = engine.check(&[], &[]).unwrap();

    let open: Vec<&str> = out.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(open, ["open"]);
    assert_eq!(out.suppressed.len(), 1);
    assert_eq!(out.suppressed[0].diagnostic.message, "waived by the tool");
    assert_eq!(
        out.suppressed[0].suppression.kind,
        SuppressionKind::InSource
    );
    assert_eq!(out.suppressed[0].suppression.justification, "known");
    assert!(out.notices.contains("tool: 2 result(s) were dropped"));
}
