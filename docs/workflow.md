# Workflow

The steps of a change, from the first read to the report. The requirements the steps check are in
[rules](rules.md); the reasons behind them are in [principles](principles/design.md).

## Change

1. Read the code to change, its tests and the owner document named in the table of `AGENTS.md`.
2. State the contract of the change in one sentence.
3. Make the smallest change in the code that owns the contract.
4. Re-read each changed file.

## Test first

For each change of behavior ([why](principles/testing.md#evidence)):

1. State the contract and its invariants.
2. Write the narrowest test that falsifies the contract.
3. Run it and see it fail for the expected reason.
4. Implement the smallest change in the owner.
5. Run the focused checks, then the structural review and the repository gates that apply.

With no red phase available, show that the code runs; do not change production code to make a test
fail.

## Structural review

Apply it when a change alters package or type boundaries, ownership, lifecycle, control flow,
abstractions, a public contract or performance-sensitive structure. Do not apply it to formatting,
mechanical edits or renames. Do not widen the task to refactor code the change does not touch;
simplify the affected design until its scope reaches a fixed point
([why](principles/refactoring.md#why-review-to-a-fixed-point)).

1. **Scope.** Start from the requirement, not from the diff: list the affected files, entry points,
   owners and constraints, and state the changed responsibility in one sentence. Review within a
   file, across the files of a package, then across the packages of a module. At each level look at
   cohesion, ownership, dependency direction and whether each boundary is needed. In repository-wide
   work take lower-dependency packages before their consumers. A fixed point at one level is not one
   at the next.
2. **Top Down.** From the owning scope (a file, package or module), review in this order: its
   responsibility and dependency direction; its public contract and ownership boundary; behavior and
   control flow; state and lifecycle; implementation mechanics. Ask whether each responsibility is
   in its narrowest correct owner, the dependency direction is valid, ownership is explicit, and the
   change added a layer without a contract.
3. **Bottom Up.** Take every changed symbol and every nearby symbol whose ownership, visibility,
   call relationship or contract changed. For each one kept, ask why it exists now. Remove, inline,
   merge, narrow, make private, rename or replace it when a simpler existing structure gives the same
   contract. Look for dead fields, stale parameters, wrappers, aliases, shims, one-call
   indirections, duplicate state and duplicate ownership.
4. **Simplify.** Make five passes, in this order:
   1. Remove or merge dead symbols, duplicate state or helpers, and redundant owners.
   2. Narrow visibility, fields, operations, lifetime and ownership.
   3. Simplify control flow: branches, state transitions, temporaries, delegation.
   4. Simplify mechanics: redundant work, allocation, conversion, traversal, lookup. Behavior and
      required performance stay intact.
   5. Keep the contract tests, remove the structure-only ones, and make the docs describe the final
      state.

   Extract a symbol only on the evidence in
   [When to extract](principles/refactoring.md#when-to-extract).

5. **Restart.** After a structural change to ownership, control flow, interfaces, abstractions or
   package boundaries, go back to Top Down.

```text
Top Down → Bottom Up → Simplify
    ↑                     │
    └── structural change ┘
          │
          └── no change → Validate
```

Stop when a complete pass finds no further safe structural improvement within the scope. In
repository-wide work, review the file, package and module levels, and record the contract or
evidence that blocks each meaningful candidate.

## Validate

1. Confirm the contract the change started from.
2. Inspect the final diff as a reviewer and search for obsolete symbols and documents.
3. Run the smallest check that can falsify the change, then `make fast`. Run `make ci` before a
   merge.
4. Run the package, race, coverage and architecture checks that apply. A generated document that is
   stale is a failure of `make docs`, not of a test.
5. Measure when structure can change a measured cost.
6. Skip a check only when it does not apply, and report the reason.

## Change a rule

Edit the rule's YAML, run `lighthouse rule test <id>`, then `lighthouse docs generate --reference`. A change of
requirement, severity, scope or params starts a new [meaning version](architecture.md#meaning-version).

## Report

End with these seven headings:

- **Top Down**, **Bottom Up**, **Validation**: the findings of each, or PASS.
- **Simplification**: the safe improvements that remain, or FIXED POINT.
- **Changes**: the structural simplifications that matter.
- **Rejected**: each candidate that was considered, with the evidence that blocks it: an invariant,
  compatibility, ownership or a measured cost. Leave out the speculative and the trivial.
- **Risk**: unresolved concerns of correctness, compatibility, lifecycle, concurrency or performance.

Do not report completion while a known safe structural improvement or an unresolved finding remains.
