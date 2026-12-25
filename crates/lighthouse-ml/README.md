# lighthouse-ml

Learns from judgments: collects the labels of a rule, writes the dataset, has a model trained on it and grades checks and models. It is handed the subjects; it knows no project, no catalog and no store.

- `labels` gives each subject one label; the strongest source wins: a person, a reviewed table, an agent, a model.
- `train` writes the dataset and asks for the training; `eval` and `metrics` grade; `rebuild` makes a lost model again.
- Only judgments under the present meaning of the rule count, and a model never learns from its own.
- The same labels give the same file, named by its digest.
- Recall is a bound: most labels come from code that was flagged.

Tests: `cargo test -p lighthouse-ml`. How it is used: [Models](../../docs/models.md#train-a-model-on-your-judgments).
