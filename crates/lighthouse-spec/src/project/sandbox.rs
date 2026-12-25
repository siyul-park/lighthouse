//! What a project says about the sandbox its programs run in. It is
//! environment: any layer may set it.

use lighthouse_process::{Policy, check_host, check_write};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Error;

/// The `sandbox` table of a project: every program Lighthouse runs for it
/// (command checks, fixers, formatters, `[spec.fix] verify`, agents and command
/// providers) runs under the OS sandbox. It reads everything but the secrets
/// of the user and the project, writes only its scratch place, and reaches no
/// network but the hosts listed here and in its provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxSpec {
    /// Whether programs run in the sandbox. Default: `true`. `false` runs
    /// programs with your full access, and every run says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) enabled: Option<bool>,
    /// The hosts that command checks and `[spec.fix] verify` commands may reach,
    /// through the proxy of the run: a name, or `*.suffix` for every host
    /// below it, either with `:port`. A provider lists its own. Default: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Vec<String>>,
    /// The places besides their own that command checks and `[spec.fix] verify`
    /// commands may write: paths below the project, or below the home
    /// directory with `~/` in front, such as `target` or `~/.cargo/registry`.
    /// Never a secret. Default: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) write: Option<Vec<String>>,
}

impl SandboxSpec {
    /// Whether the project says nothing about the sandbox.
    pub(crate) fn is_empty(&self) -> bool {
        self.enabled.is_none() && self.network.is_none() && self.write.is_none()
    }

    /// These keys with the keys `later` sets taking their place.
    pub(super) fn over(&mut self, later: &Self) {
        self.enabled = later.enabled.or(self.enabled);
        self.network = later.network.clone().or(self.network.take());
        self.write = later.write.clone().or(self.write.take());
    }

    /// Fails when a host or a place cannot mean what it says; `origin` is the
    /// file the table is from.
    pub(super) fn check(&self, origin: &str) -> Result<(), Error> {
        let refuse = |key: &str, entry: &str, why: String| {
            Error::Config(format!("{origin}: `{key}` entry `{entry}`: {why}"))
        };
        for host in self.network.iter().flatten() {
            check_host(host).map_err(|why| refuse("sandbox.network", host, why))?;
        }
        for place in self.write.iter().flatten() {
            check_write(place).map_err(|why| refuse("sandbox.write", place, why))?;
        }
        Ok(())
    }
}

impl From<SandboxSpec> for Policy {
    fn from(spec: SandboxSpec) -> Self {
        Self {
            enabled: spec.enabled.unwrap_or(true),
            network: spec.network.unwrap_or_default(),
            write: spec.write.unwrap_or_default(),
            plugin_env: Vec::new(),
        }
    }
}
