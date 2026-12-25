# fake-model

A model for tests that needs no network and always answers alike: code that names `maybe_bad` breaks the rule, code that names `maybe_good` does not, anything else is unsure. The tests of models rest on this.

| Started as | Is |
| --- | --- |
| `fake-model` | a plugin that classifies and trains |
| `fake-model command` | a program that reads one System One request; each run adds a mark to the file `calls` |
| `fake-model weak` | a program that always answers 0.5, as fenced text in a JSON envelope |
| `fake-model fail` | a program that fails |

It is a real plugin with a manifest, so that tests take the same way as with a real model. `lighthouse-test-support` builds it; `make plugins` does not.
