# lang-markdown

Markdown for Lighthouse: it parses documents with `comrak` (GitHub Flavored Markdown) and gives the host their [syntax tree](../../docs/plugin-protocol.md#syntax-trees), from which
[injections](../../docs/configuration.md#code-inside-documents) select code. It reports comments and no symbols, and brings the pack `markdown`.

## The tree

Each node has `kind`, comrak's name for it, and `children`. Blocks nest, so a selector uses `..` to reach one at any depth: `$..?(@.kind == "code_block")`. Other fields:

| Kind | Fields |
| --- | --- |
| `code_block` | `lang`, `attributes`, `info`, `text`, `fenced`, `fence`, `closed` |
| `heading` | `level`, `setext` |
| `list`, `item` | `ordered`, `start`, `delimiter`, `bullet`, `tight` |
| `link`, `image` | `url`, `title` |
| `text`, `code`, `html_inline`, `html_block`, `frontmatter` | `text` |
| `table`; `table_row` | `alignments`; `header` |
| `footnote_definition`, `footnote_reference` | `name` |
| `taskitem` | `checked` |

`info` is what stands behind the fence. Its words are split at spaces and commas, as rustdoc and mdBook do: the first is `lang`, the others are `attributes`.

The text of a code block is mapped to the document line by line, without the indentation of lists and quotes. Where that is not possible, as with a tab the parser expands, a finding is placed at the whole block. A
document nested deeper than 256 blocks is incomplete.

## Tests

`cargo test -p lang-markdown`.
