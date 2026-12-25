# Install

Lighthouse is one executable and the plugins beside it. A release archive holds both, so unpacking it
is the whole installation. There are archives for Linux and macOS, each on x86-64 and arm64.

Every build so far is a prerelease of one commit, with the tag `v0.0.0-<first 12 digits of the commit>`.
Pick one from the [releases](https://github.com/siyul-park/lighthouse/releases) and pin it.

## Install script

```sh
curl -fsSLO https://github.com/siyul-park/lighthouse/releases/download/v0.0.0-0123456789ab/install.sh
sh install.sh --version v0.0.0-0123456789ab
```

It checks the sum of the archive, unpacks it to `~/.local/lib/lighthouse/<version>` and links
`~/.local/bin/lighthouse` to it; `--prefix` names another place than `~/.local`. Put the `bin`
directory on your `PATH`.

To verify where an archive was built:
`gh attestation verify <archive> --repo siyul-park/lighthouse`.

## GitHub Action

```yaml
- uses: actions/setup-node@v5       # only for lang-typescript
  with: { node-version: 24 }
- uses: siyul-park/lighthouse@v0.0.0-0123456789ab
  with: { version: 0.0.0-0123456789ab }
- run: lighthouse check
```

`version` is required: the tag without its `v`. The action keeps the archive in the runner's tool cache.

A check starts the programs the project names, its plugins among them, with the privileges of the
job, like a build script. Run it only on code you would build.

## From source

The [quick start](../README.md#quick-start) builds from source. The link it makes puts the plugins beside the
executable, where they are looked for. Without it, name each plugin by its directory:
`plugins = [{ id = "lang-go", path = "…/target/plugins/lang-go" }]`.

## What your project needs besides

An archive does not hold the toolchains of the languages. A check reports what is missing and
exits with 3.

| For | Install |
| --- | --- |
| `lang-go` | Go |
| `lang-typescript` | Node 24 or newer |
| `lang-python` | Python 3.11 or newer |
| rules that run a program, on Linux | bubblewrap (`bwrap`), for the [sandbox](programs.md#sandbox) |
| `core/formatted` | `goimports`, `rustfmt`, `prettier` or `ruff`, for the languages you check |
| `markdown/links`, `markdown/gfm` | `lychee`; `markdownlint-cli2` |
| `go/compiler-assertions` | `gcassert` |
