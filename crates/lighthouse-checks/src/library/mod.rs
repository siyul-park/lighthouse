//! What the CEL expressions of the checks need besides the shared environment
//! (see `lighthouse_spec::environment`, with the libraries the plugins
//! register): the check that the functions they call exist, the variables of a
//! check, and what the code model says as a field of a node, built only for the
//! expressions that read it; see [`Needs`].

mod absent;
mod functions;
mod needs;
mod scope;
mod variables;
pub(crate) use absent::Absent;
pub(crate) use functions::{check_calls, libraries_called, with_macros};
pub(crate) use needs::{Needs, leading_equality};
pub(crate) use scope::{FileScope, NodeScope};
pub(crate) use variables::{Role, Variables, variables};
