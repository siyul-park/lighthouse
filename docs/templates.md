# Document templates

A project can write its own document of the rules in force, such as a page of coding rules, from a template. This repository writes [rules.md](rules.md) that way.

```toml
[[spec.docs]]
path = "docs/rules.md"
template = "docs/rules.md.j2"
packs = ["design", "testing"]
```

Save this as `docs/rules.md.j2` to start from:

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

```sh
lighthouse docs generate    # write the documents
lighthouse docs check       # exit 1 when one is stale or missing
```

A document is stale as soon as the template, a level, a param or a rule changes, so `docs check` belongs in CI.

| Key | Meaning |
| --- | --- |
| `path` | the document, a `.md` in the project. What is there is replaced |
| `template` | the template, a `.j2` in the project, at most 64 KiB |
| `packs` | the packs the template sees, in this order. Without it, every pack with a rule in force |

## Write a template

The language is [MiniJinja](https://docs.rs/minijinja/3.1.0/minijinja/syntax/index.html), which has the syntax of Jinja2. A template sees `packs`, each with its `sections` and their `rules`, and `rules`, all of them in
order; the [schema](../schema/docs-context.schema.json) has every field. `rule.state` is the level the project gives a rule, and `rule.params[].value` what it sets.

Beside the [filters of MiniJinja](https://docs.rs/minijinja/3.1.0/minijinja/filters/index.html) there are four:

| Filter | Gives |
| --- | --- |
| `squash` | the text on one line |
| `cell` | the same, safe in a table |
| `code` | a code span, safe in a table |
| `json` | the value as JSON |

- An unknown name is an error, which names the line and the column. Nothing is written then.
- A line that holds only a block tag leaves no blank line. The line end after a block tag is dropped.
- A template reads no files, no environment and no clock.

A larger example is [rules.md.j2](templates/rules.md.j2). Its links are those of this repository: in a copy, use `rule.help_url` and `section.why_url` for them.
