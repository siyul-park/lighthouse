# lighthouse-report

Turns results into text: the report of a check, as text, JSON or SARIF, and the generated documents. It analyzes nothing and reads no file.

- `render` prints findings; `report` groups them by rule, for agents.
- What was not checked is stated in every format.
- `docs` renders the pages of the rules, the skill and the [templates](../../docs/templates.md) of a project. The templates of the first two are in `src/docs/templates`; the pages change only
  through them and `lighthouse docs generate --reference`.

Tests: `cargo test -p lighthouse-report`.
