# Retained ECMAScript dates

This crate preserves the Node 22.23.5 / V8 12.4 `Date.parse` grammar in Rust,
including ISO and legacy forms, calendar normalization, fractional-second
behavior, JSON value coercion and TimeClip. It does not embed a JavaScript
runtime. No application, authentication or persistence authority is implied.

`parse` accepts a string and an explicit `LocalTime` implementation. `parse_json`
also preserves plain JSON ToString behavior: missing input represents undefined,
an invalid date is `None`, and a failed primitive conversion is `CoercionError`.
`Utc` is an explicit UTC host; it does not change the process environment.

On Unix, `SystemLocalTime` uses the process timezone and thread-safe host timezone
queries. Ambiguous times select the earlier instant and gaps advance through the
transition. Do not change `TZ` concurrently with a running host. Qualify hosts
against the same timezone database/rules as the retained runtime; callers on other
platforms can supply a `LocalTime` implementation without changing the parser.

The grammar is a Rust adaptation of the BSD-licensed V8 sources shipped with
[Node 22.23.5](https://github.com/nodejs/node/tree/v22.23.5/deps/v8/src/date).
The original notices and license are retained in `LICENSE` and `src/parser.rs`.

From the repository root:

```sh
cargo +1.100.0 test --locked --manifest-path rust/packages/ecmascript-date/Cargo.toml
node scripts/verify-ecmascript-date-rust-parity.mjs
```

The comparison invokes the actual retained Node executable and Rust binary in
separate processes for UTC, Winnipeg, New York, Lord Howe and Apia. It compares
full epoch milliseconds and coercion errors, including calendar bounds,
malformed inputs, Unicode, comments, long fractions and generated legacy forms.
The receipt records fixture, source and dependency-lock hashes. This component
proof does not qualify a complete configured application or downstream consumer.
