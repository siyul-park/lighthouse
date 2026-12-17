# Document templates

A project writes the documents of its rules with a template. Lighthouse renders it over the
rules of the packs it asks for, with what the project says of each: whether it checks the rule, and
the params it sets.

## Configuration

```toml
[[spec.docs]]
path = "docs/rules.md"
template = "docs/templates/rules.md.j2"
packs = ["design", "testing", "go"]
```

| Key        | Meaning                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------------- |
| `path`     | The file written, relative to the project root. It is generated code to the analysis.                   |
| `template` | The template, a file of the project relative to the root.                                               |
| `packs`    | The packs the template reads, in this order. Default: every pack with a checked rule, in catalog order. |

Both paths stay inside the root, links included, and `path` is not a project file or the template.
`docs` belongs to the project that is run: a project that [extends](architecture.md) another does not
take its documents.

```sh
lighthouse docs generate            # write the documents of [[spec.docs]]
lighthouse docs check               # exit 1 when one is stale or missing
lighthouse docs generate --reference
```

`check` renders again, so a changed template, `packs`, level or param makes its document stale. Every
document is rendered before the first is written, so an error writes nothing and exits 2, naming the
template, the line and the column. `--reference` also covers Lighthouse's own reference
(`docs/cli.md`, `docs/mcp.md`, `docs/rules/` and `skills/lighthouse/SKILL.md`) and removes the files
of `docs/rules/` that nothing generates. The skill of a project is written by `init --agent`.

## The template

The language is [MiniJinja](https://docs.rs/minijinja/3.1.0/minijinja/syntax/index.html), Jinja2's
syntax: `{% for %}`, `{% if %}`, `{{ value | filter }}`. A template reads one value, the context, whose
fields are in [schema/docs-context.schema.json](../schema/docs-context.schema.json): `packs`, each
with its `sections` and their `rules`, and `rules`, all of them in reading order. It has no files,
environment, clock or network, undefined names are errors, and a budget of work ends a loop that does
not end. Output is not escaped, and a line holding only a block tag leaves no blank line.

| Filter   | Does                                          |
| -------- | --------------------------------------------- |
| `squash` | text on one line                              |
| `cell`   | `squash`, safe inside a table cell            |
| `json`   | the value as JSON, as the pages print a param |

Text of a rule is data: `{{ x }}` in a requirement prints as it is.

## Example

[templates/rules.md.j2](templates/rules.md.j2) is a complete template, and the one that writes
[rules.md](rules.md) of this repository: the rules by section, with a link to the page of each, `*unchecked*`
where the project does not check it, and none for a rule it turned off. Copy it. Its snapshot test renders
the file, so it stays working. A project of its own adds the prose it needs around the loops, and
the numbers of its params from `rule.params[].value`.
