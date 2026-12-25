# lang-typescript

TypeScript and JavaScript for Lighthouse: it loads the project with the TypeScript compiler and answers the [plugin protocol](../../docs/plugin-protocol.md). It runs on Node with a compiler of its own,
never that of the project, and executes nothing of the project. What users see of it is in [Languages](../../docs/languages.md#typescript-and-javascript).

- `src/sdk/` is the server loop and knows no language; `wire.ts` there is generated in each build and not checked in. `project.ts` makes one program for each `tsconfig.json`. The files named after a field of a
  fragment fill that field.
- `allowJs` is always on. A file that belongs to no project goes into a default program.
- Overloads and merged declarations are one symbol. `module.exports`, `exports.x` and `X.prototype.m` declare symbols.
- A call of an import is named by the module and the exported name, aliases undone (`vitest::it::each`).
- `api` of a unit is its declarations, without the bodies of functions that state their return type.
- The analysis runs in a thread with a stack of 64 MB. A file nested deeper than 4,000 levels is incomplete.

## Code in documents

A fence is a module beside its file that uses the package from outside: the name of the nearest `package.json` resolves to its entry. The first word of the info string gives the extension, `.ts` without one.

## Tests

`npm test` here. `crates/lighthouse-rpc/tests/conformance/typescript` holds the expected answers (`cargo test -p lighthouse-rpc`).
