# Refactoring principles

This page gives the reasons behind the structural review of a change. The steps are in
[workflow.md](../workflow.md#structural-review); the design the review aims at is in
[design.md](design.md).

## What simpler means

Simpler means fewer concepts to hold and a clearer answer to who is responsible for what. It does not
mean fewer lines. Code that got shorter because two responsibilities were folded into one, or
because a branch moved to the caller, has the same complexity in a worse place and a coupling that
was not there before. Complexity that has only moved has not been removed, which is why a change
that cannot say which concept it took away is not yet a simplification.

## What a simplification keeps

A simplification changes structure, so it has to keep whatever the structure was there to
guarantee. Behavior, outputs and failures are what callers depend on. Ownership, lifecycle,
concurrency and order are invisible in a signature, so a tidy-up breaks them quietly: a merge can
change who releases a resource, and an inlining can change the order in which things happen.
Required performance is kept too, since a structure that is clearer and too slow does not meet the
requirement. Public compatibility is kept unless the change is about it. Lighthouse is unreleased,
so for now it keeps none.

## When to extract

An extraction adds a name and a boundary at once, and repays both only when what it names is reused
or means something of its own. Until then it moves lines from one place to another. Complexity,
fan-in, fan-out, duplication and a one-call indirection tell a reviewer where to look, and each has
an innocent explanation, so none is evidence. The evidence is distinct ownership, reuse, an
invariant, a different level of abstraction, or behavior that can be tested on its own. Without one
of these the extraction waits. What can be checked is ruled in [Functions](../rules/design.md#functions)
and [Principles](../rules/design.md#principles).

## Why review to a fixed point

A structural change alters the questions already answered: moving an owner changes who depends on
whom, and merging two symbols changes what is now dead. So the review restarts from the top after
each such change and stops only when a whole pass finds nothing safe left in its scope; stopping
earlier leaves the next reader to find what the last change made visible. Starting from the
requirement and not from the diff keeps the diff from defining its own scope, because a diff shows
what changed and not what the change made unnecessary. Passing tests prove that behavior is intact,
not that the structure is finished, so they do not end the review.
