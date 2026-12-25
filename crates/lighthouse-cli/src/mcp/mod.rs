//! The MCP frontend: `lighthouse mcp` serves the commands of
//! `crate::surface` to a coding agent over stdio, as tools with JSON
//! schemas, and the catalog as resources. Every judgment recorded here is
//! attributed to a `SoftwareAgent`.

mod definitions;
mod resources;
mod server;

use std::{error::Error, path::PathBuf};

use rmcp::{ServiceExt, transport::stdio};
use server::Lighthouse;

/// Serves MCP on stdin and stdout until the client disconnects. The project is
/// the one found upward from `dir`, kept loaded between calls and loaded again
/// when its config, rules or plugins change.
pub fn serve(dir: PathBuf) -> Result<(), Box<dyn Error + Send + Sync>> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(lighthouse_graph::WORKER_STACK)
        .build()?;
    runtime.block_on(async {
        let running = Lighthouse::new(dir).serve(stdio()).await?;
        running.waiting().await?;
        Ok(())
    })
}
