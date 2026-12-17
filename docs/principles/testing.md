# Testing principles

This page gives the reasons behind the testing rules, in the order of the catalog. The requirements
and their checks are in [rules/testing.md](../rules/testing.md); the steps of a change, tests first,
are in [workflow.md](../workflow.md#test-first).

## Organization

A reader looking for a contract and a failure looking for its cause both need one place to go: a
second owner gives two answers and a missing one gives none. Past two levels, the function and its
cases, a case can no longer be read without the context above it, and one behavior to a case lets
the name of a failing case say what was promised. Within a function the style says something too: a
table of named inputs and outputs says that the behavior is the same for every row, and separate
scenarios say that each differs. A function that mixes the two leaves the reader to guess which. A
table is the specification, so each row has to be understood without tracing how its data was
generated, and an assertion outside a case can fail without saying which scenario failed and can
depend on the order of the cases.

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
cannot be trusted to give the same answer twice, and a suite that is slow, flaky or order-dependent
stops being run or believed. A test written after the code has never been seen to fail, so it proves
less than one written before it. A polling predicate may run many times, so one with side effects
makes success depend on the scheduler and the number of polls, and polling past teardown can observe
a closed resource or leak a task and makes the result depend on timing.

Coverage shows what ran, not what was checked, so it is never enough alone. Each kind of test proves
something the others cannot, so a change needs the kinds its contract calls for. A public test
proves exported behavior, errors and lifecycle. A parity test proves that two paths which promise
the same public behavior agree. A golden test proves exact output, and only if its expectation was
written independently of the code that produces it; otherwise it records what the code does. An
async test proves publication, shutdown and races, which a sequential test cannot reach. A fuzz test
proves a property at a trust boundary. An integration test proves that the whole path works end to
end.

A test of implementation structure alone proves nothing a caller relies on and fails when the
structure changes. Each contract is proved at the lowest layer that can show it, because a failure
there is closest to its cause and cheapest to find. A generic test can prove behavior and still miss
the module, platform or lifecycle condition that defines an architecture-specific contract.

Rules: [Evidence](../rules/testing.md#evidence).
