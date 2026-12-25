# model-http

Models behind HTTP: services that speak OpenAI's Chat Completions or TypeSafe's System One. How to configure them is in [Models](../../docs/models.md#providers).

- `openai` and `typesafe` have one function for each operation of the API and use its published bodies. `chat` turns a System One question into a chat and reads the probability from the `logprobs` of the answer.
- A response without `logprobs` is an error. A number the model writes is never taken for a probability.
- A provider that lists both protocols is asked by `typesafe`.
- Only 429, 503 and 529 are tried again, after `Retry-After`.
- A key is read from the environment when a request is made.

Tests: `cargo test -p model-http`, without a network.
