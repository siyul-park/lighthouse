# model-local

A model that learns from the judgments of a project and runs on the machine. How to use it is in [Models](../../docs/models.md#train-a-model-on-your-judgments).

- `train` embeds the labelled code with EmbeddingGemma 300M and fits three learners: the rate of failures, the 5 nearest neighbours, and a logistic regression. The simplest within one standard error of the best by Brier
  score is kept and calibrated.
- The code of one file is never in training and grading at once.
- With fewer than 10 labels in a class only the rate is fitted, and nothing is embedded.
- The same labels give the same model, byte for byte. Its file is named by its digest.
- A model answers only for the rule it learned.

Tests: `cargo test -p model-local`, with a fake embedder. The test that downloads the real one is ignored.
