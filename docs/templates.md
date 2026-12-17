# Document templates

A project writes the documents of its rules with a template. Lighthouse renders it over the
rules of the packs it asks for, with what the project says of each: whether it checks the rule, and
the params it sets.

## Configuration

```toml
[[spec.docs]]
path = "docs/rules.md"
template = "docs/rules.md.j2"
packs = ["design", "testing"]
```

| Key        | Meaning                                                                                                                                                                                            |
| ---------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `path`     | The document written, relative to the project root, ending in `.md`. An existing file there is replaced. It is generated code to the analysis.                                                     |
| `template` | The template, a file of the project relative to the root, ending in `.j2`, at most 64 KiB.                                                                                                         |
| `packs`    | The packs the template reads, in this order. Default: every pack with a checked rule, in catalog order. A pack that a plugin ships, such as `go`, is there only when the project lists the plugin. |

Both paths stay inside the root, links included; a `path` that is a link, or is the file of another
entry, is refused. `docs` belongs to the project that is run: a project that extends another does not
take its documents.

```sh
lighthouse docs generate            # write the documents of [[spec.docs]]
lighthouse docs check               # exit 1 when one is stale or missing
lighthouse docs generate --reference
```

`check` renders again, so a changed template, `packs`, level or param makes its document stale. Every
document is rendered before the first is written, so an error writes nothing and exits 2, naming the
template, the line and the column. `--reference` also covers Lighthouse's own reference
(`docs/cli.md`, `docs/mcp.md`, `docs/rules/` and `skills/lighthouse/SKILL.md`): it writes only over
files that carry Lighthouse's mark, removes only the pages of `docs/rules/` that carry it and nothing
produces, and refuses to run when a file there is not Lighthouse's. The skill of a project is written
by `init --agent`.

## A template to start from

Save this as `docs/rules.md.j2`:

```jinja
# Rules

{% for pack in packs %}
## {{ pack.title }}

{% for section in pack.sections %}
### {{ section.title }}

{% for rule in section.rules if rule.state != "off" %}
- {{ rule.requirement | squash }} ({{ "[" ~ rule.id ~ "](" ~ rule.help_url ~ ")" if rule.help_url else rule.id }})
{% endfor %}

{% endfor %}
{% endfor %}
```

## The template

The language is [MiniJinja](https://docs.rs/minijinja/3.1.0/minijinja/syntax/index.html), Jinja2's
syntax: `{% for %}`, `{% if %}`, `{{ value | filter }}`. A template reads one value, the context, whose
fields are in [schema/docs-context.schema.json](../schema/docs-context.schema.json): `packs`, each
with its `sections` and their `rules`, and `rules`, all of them in reading order. It has no files,
environment, clock or network, undefined names are errors, and a budget of work ends a loop that does
not end. Output is not escaped, a line holding only a block tag leaves no blank line, and the
newline after a block tag is dropped, so a block tag at the end of a line joins the next line to it.

The filters are those MiniJinja
[builds in](https://docs.rs/minijinja/3.1.0/minijinja/filters/index.html), not the ones of its
`minijinja-contrib` crate (`truncate` is one), and four of Lighthouse's:

| Filter   | Does                                              |
| -------- | ------------------------------------------------- |
| `squash` | text on one line                                  |
| `cell`   | `squash`, safe inside a table cell                |
| `json`   | the value as JSON, as the pages print a param     |
| `code`   | the text as a code span, safe inside a table cell |

Text of a rule is data: `{{ x }}` in a requirement prints as it is.

## Example

[templates/rules.md.j2](templates/rules.md.j2) is a complete template, and the one that writes
[rules.md](rules.md) of this repository: the rules by pack and section, with a link to the page of
each, `*unchecked*` where the project does not check it, and none for a rule it turned off. Its snapshot
test renders the file, so it stays working.

To copy it, change two expressions, because its links are relative to this repository: the link of a
rule, `rules/` ~ `rule.id` ~ `.md`, becomes `rule.help_url`, and the link of a section,
`section.why_url | replace(...)`, becomes `section.why_url`. A project of its own adds the prose it
needs around the loops, and the numbers of its params from `rule.params[].value`.
