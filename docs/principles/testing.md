# Testing principles

This page gives the reasons behind the testing rules, in the order of the catalog. The requirements
and their checks are in [rules/testing.md](../rules/testing.md); the steps of a change, tests first,
are in [workflow.md](../workflow.md#test-first).

## Organization

A reader looking for a contract and a failure looking for its cause both need one place to go: a
second owner gives two answers and a missing one gives none. Past two levels, the function and its
cases, a case can no longer be read without the context above it. Within a function the
style says something too: a table of named inputs and outputs says that the behavior is the same
for every row, and separate scenarios say that each differs. A function that mixes the two leaves
the reader to guess which.

A test that hides the call or the result behind a helper hides the specification with it, because
what the target does is the thing the test is there to show. A failed precondition stops the case,
since what follows it would assert on a state the case never reached and bury the real failure under
noise.

Rules: [Organization](../rules/testing.md#organization).

## Public Boundary

A test that reaches the target through private symbols fails on a refactoring that broke nothing,
and then argues against the refactoring. A test through the public symbols fails only when the
contract changes, and shows a reader how the target is used.

Rules: [Public Boundary](../rules/testing.md#public-boundary).

## Evidence

A test that depends on another test, on state nobody controls or on a person reading its output
gives answers that vary without the code changing, and a slow, flaky or order-dependent suite stops
being run or believed. A test written after the code has never been seen to fail, so it proves less
than one written before it.

Coverage shows what ran, not what was checked, so it is never enough alone.
A public test proves exported behavior, errors and lifecycle. A parity test
proves that two paths which promise the same public behavior agree. A golden test proves exact
output, and only if its expectation was written independently of the code that produces it;
otherwise it records what the code does. An async test proves publication, shutdown and races,
which a sequential test cannot reach. A fuzz test proves a property at a trust boundary. An
integration test proves that the whole path works end to end.

Each contract is proved at the lowest layer that can show it, because a failure there is closest to
its cause and cheapest to find.

Rules: [Evidence](../rules/testing.md#evidence).
