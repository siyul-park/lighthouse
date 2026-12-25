# lighthouse-cli

The `lighthouse` program: the command line, the MCP server, the hooks and the server that keeps a project loaded. It parses, calls [session](../lighthouse-session/README.md) and prints; it decides nothing.

- `surface/` holds each operation once. It returns a `Reply` and never prints.
- `surface::tools` lists the MCP tools, each with the command it is the twin of: same options, same JSON.
- `terminal/` alone writes to stdout and stderr. `mcp/` serves the tools, `serve/` the running server and its client.
- An option means the same in every command.
- [docs/cli.md](../../docs/cli.md) and [docs/mcp.md](../../docs/mcp.md) are generated from the definitions here.

Tests: `cargo test -p lighthouse-cli`; these tests also cover `lighthouse-session`.
