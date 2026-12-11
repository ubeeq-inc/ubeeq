# Word edit presentation

`ubeeq-text-editing` computes greedy word-level edits between an original string
and a proposed replacement. `Span` serializes as `{ "kind": "added" | "removed"
| "unchanged", "text": "..." }`. The algorithm preserves original duplicate-word
ordering rather than choosing a different minimal edit sequence. Remaining-word
counts avoid allocating and scanning a fresh suffix on each iteration.

Word boundaries follow ECMAScript regular-expression whitespace, including
U+FEFF and excluding U+0085 and U+200B. Inputs and outputs are ordinary text;
callers own budgets, escaping, authorization and any actual document mutation.
The function creates presentation data and grants no write or financial authority.

This crate is initially consumed through explicit Git revisions (`publish =
false`). Its only runtime dependency is Serde. Companion consumers should compare
their original behavior and review their existing lockfiles before changing pins.

```sh
cargo +1.100.0 test --locked --manifest-path rust/packages/text-editing/Cargo.toml
cargo +1.100.0 clippy --locked --all-targets --manifest-path rust/packages/text-editing/Cargo.toml -- -D warnings
```
