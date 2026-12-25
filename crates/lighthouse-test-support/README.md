# lighthouse-test-support

What the tests of several crates share: the bundled rules and plugins put together as the program does it, builders for documents and projects, and the plugins of this repository, built from source. Only tests use it.

- `composition`, `bundled` and `registry` give the bundled parts.
- `project`, `listing` and `catalog` write the documents of a test project.
- `lang_go`, `lang_rust`, `lang_typescript`, `lang_python`, `model_http`, `model_local` and `fake_model` build a plugin, once in each test process, and need its toolchain.

Tests: none of its own.
