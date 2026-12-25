# lighthouse-process

Runs a program: in a process group, with a time limit, a cap on its output and a sandbox. Every program Lighthouse starts for a check, a fix or a model goes through it. It does not know what it runs.

- `run` and `run_lines` take an `Invocation` and give what the program printed and how it ended.
- `Sandbox` isolates it with Seatbelt or namespaces ([Sandbox](../../docs/programs.md#sandbox)). Where that is not possible, the program does not run.
- `copy_project` makes the copies in which fixes and examples run.

Tests: `cargo test -p lighthouse-process`.
