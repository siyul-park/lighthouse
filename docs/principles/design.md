# Design principles

This page gives the reasons behind the design rules, in the order of the catalog. The requirements
and their checks are in [rules/design.md](../rules/design.md); the steps of a change are in
[workflow.md](../workflow.md).

## Principles

Every symbol is something a reader has to learn and a maintainer has to keep true, so it has to pay
for itself. A symbol that repeats the role of an existing one adds a second thing to learn and a
second place to fix, and the two drift apart: one behavior with two implementations becomes two
behaviors. The reason extracted code is generalized is given under [Dependency
Direction](#dependency-direction).

A boundary costs as well: a name, a contract and a place to look. It repays that cost only where
responsibility, invariant, ownership, lifecycle or abstraction level differs on its two sides;
anywhere else it separates what changes together. The opposite mistake is as expensive. Merging
unrelated roles to share a few lines ties their reasons to change together, so every edit to one has
to be checked against the other. Alike syntax is not alike meaning either: two pieces of code that
look the same but answer to different decisions will diverge, and an abstraction shared between them
fails the first time they do.

Size is never a reason to split: a split by size moves the complexity to the seams and adds a
boundary to maintain, and one long module with one responsibility is cheaper to read than three that
have to be read together.

Rules: [Principles](../rules/design.md#principles).

## Dependency Direction

Change travels against the arrows: when one piece of code depends on another, a change to the second
reaches the first. The code many others rely on therefore has to be the code that changes least, so
it must not know the specific, context-bound code above it. A lower layer that knows its caller's
policy, types or lifecycle cannot serve a second caller, and each new caller then has to bend the
layer or work around it. Shared code is generalized when it is extracted; moved down unchanged, it
carries its caller's policy with it to a place where more code depends on that policy. An interface
belongs to the code that consumes it: defined there, it names only what that consumer needs, and
defined earlier it is an abstraction nobody asked for.

Rules: [Dependency Direction](../rules/design.md#dependency-direction).

## Functions

A helper is a name and a boundary at once. It is worth them when the name states a behavior, a
policy or a level that a reader would otherwise rebuild from the body. Holding one level of
abstraction in each function lets a reader stop at the first level that answers the question instead
of descending into mechanics. For the same reason a single-use helper is not suspect in itself: when
it sits at the level of its siblings and its contract could be reused as it is, inlining it would
only mix levels. The one to remove is the wrapper that adds no name worth keeping. A helper lives
with the declarations it serves, in a file that already exists, so a reader looking for it finds it
beside what uses it. An exported function that exposes an unexported type cannot be used by outside
code without naming something it cannot name. The reasons for narrow inputs and concrete outputs are
given under [Types and APIs](#types-and-apis).

A long function can be one clear idea and a short one can hide three, so a metric shows where to
look and proves nothing. The rules built on size, complexity and coupling therefore have high
thresholds and ask for a review; none of them is an error. What can be decided mechanically is
checked mechanically, and the rest is a question for a reviewer.

Rules: [Functions](../rules/design.md#functions).

## Naming

A name is read far more often than it is written, so it pays to make it short and exact. The package
and the owner are already in view where a name is used, and repeating them adds length and no
information. One word for one concept across packages is what makes search and review work: when two
names mean one thing a reader assumes there are two. The form of a predicate or a verb tells a
reader, without opening the body, whether a call asks about state or performs an action. A name that
escapes a small scope has to be readable without the code that defined it, so a one-letter name is
kept for conventional receivers, indices and tiny scopes. A standard abbreviation is kept in its
conventional form because readers already know it, and a second spelling of a known term makes one
concept look like two. A plural name tells a reader that a value is a collection without inspecting
its type.

Rules: [Naming](../rules/design.md#naming).

## Types and APIs

A public symbol is a promise to every caller, so each one added is a promise to keep and fewer are
cheaper. A function accepts the narrowest input that expresses its contract and returns the most
concrete output, because callers can widen what they receive but cannot recover what an abstract
type hid, and a narrow input is one more callers can supply. Required values go in as arguments,
checked where they enter, so that an invalid object cannot be built by leaving something out or
escape to depend on every caller to validate it, while optional values stay optional, so a caller
writes only what differs from the default.

One owner for each piece of mutable state and each resource is what makes it checkable that the
resource is released exactly once; with two owners neither is responsible. An owner keeps private
state behind its contract so that one place preserves the invariants and callers do not learn how
the state is stored, and a type that both owns behavior and exposes unrelated data couples its
callers to how it is built. A borrowed value that outlives the boundary that makes its referent
valid points at state nobody owns, and a layout declaration that owns application state makes
rendering order and reuse change behavior. Generated and platform code sit behind the mechanism that
owns them because an edit elsewhere is lost at the next generation, and platform mechanics outside
their owner leak into code that should run anywhere.

Rules: [Types and APIs](../rules/design.md#types-and-apis).

## Concurrency

A goroutine or task with no path to stop is a leak nobody sees until the process grows or cannot
shut down. State shared between tasks is correct only if one strategy governs it, which a reviewer
can verify; with two, each is correct alone and the state is still raced. A request's context
belongs to that request: stored in a long-lived object it outlives the request and cancels, or keeps
alive, what it should not.

Rules: [Concurrency](../rules/design.md#concurrency).

## Errors

A caller decides what to do by the identity of a failure and not by its text, because the text
changes with wording and with the layer that wrote it. Each layer adds the context only it knows,
and translating one category into another at the one boundary that owns both keeps the categories
meaningful: a translation halfway up leaves callers unable to tell what failed. A panic takes the
decision away from the caller, who can neither handle the failure nor choose another way to go on.
An error is logged and passed across boundaries its author does not see, so private or sensitive
state put into it escapes with it.

Rules: [Errors](../rules/design.md#errors).

## File Order

A file is read from top to bottom, so it reads best when the contract comes before the mechanics and
a caller before its helpers: the reader can stop as soon as they have what they came for. A fixed
order also removes a choice from every edit and every review. It serves reading; it never justifies
a split of a file or a copy of a helper. Files are what a reader navigates by, so splitting an owner
from its closely related methods adds indirection unless the split marks a real boundary.

Rules: [File Order](../rules/design.md#file-order).

## Comments

A comment is not compiled or tested, so it goes stale without anyone noticing. That risk is worth
taking for what the code cannot say: an invariant and its consequence, an external constraint, an
alternative that was tried and rejected. It is not worth taking for what the code already says,
where a better name or type does the same work without the risk. History belongs to version control,
which keeps it correct.

Rules: [Comments](../rules/design.md#comments).
