# Font bytes, metrics and retained outline contracts

This crate reads caller-supplied font bytes and produces glyph inventories,
metrics, greedy text fitting, and unhinted SVG path commands. It has no font
catalogue, layout, product styling, filesystem loader, network client or system
font fallback. Callers own asset licensing, checksum verification and policy.

`Font::new` borrows an immutable font buffer and takes explicit execution limits.
Defaults cap font bytes, input code points and emitted commands. Invalid contours,
cyclic composites and unsupported substitution forms return errors; no partial
outline is returned after a budget failure. Rust strings must contain valid
Unicode scalar values. JavaScript strings containing isolated UTF-16 surrogates
are outside this interface and require explicit treatment by the caller.

The compatibility target is the retained opentype.js 2.0.0 byte-font pipeline,
including its original TrueType contour start, repeated line commands, f64
composite arithmetic, cmap selection, default-script feature fallback, contextual
substitution quirks, Arabic sentence ordering and variation-selector handling.
`glyphs` uses the original direct glyph-query defaults. `path` and `advance_width`
use its distinct default rendering behavior, which disables Latin ligatures.
This is a compatibility mechanism, not a general replacement for a Unicode text
shaper. Arabic presentation and Thai feature application for other font catalogues
are not yet qualified. CFF outlines use the parser's outline path and are not
qualified for byte-identical retained command output.

`text::measure` retains UTF-16 length for letter spacing. `text::wrap` and `fit`
retain ECMAScript whitespace, greedy wrapping, half-point sizing and the original
minimum-size fallback. Fitting has an explicit finite work budget; callers must
handle that error rather than presenting partial output as successful.
`decimal::coordinate` spells finite SVG coordinates as
`String(Number(value.toFixed(digits)))` for zero through nine decimal places.

The generated test font covers actual parser input, quadratic contours,
composites, metrics, fitting, corrupt tables and resource limits. It contains no
third-party font asset. The `font-parity` binary is an offline fixture protocol
for consumers comparing their actual byte-font implementations. Font paths in
that tool are supplied by the local test harness, never by an HTTP request.

```sh
cargo +1.100.0 test --locked --manifest-path rust/packages/font-outlines/Cargo.toml
cargo +1.100.0 clippy --locked --all-targets --manifest-path rust/packages/font-outlines/Cargo.toml -- -D warnings
```

Algorithms adapted from opentype.js retain its MIT notice in `LICENSE.Opentype`.
The dependency and this crate each retain their own license. This additive crate
changes no existing package contract or consumer pin. Consumers must explicitly
pin and qualify it against their own fonts and configured application boundary
before replacing an existing renderer.

## Tracked glyph runs

Use `Font::tracked_width(text, size, tracking)` and
`Font::tracked_path(text, x, baseline, size, tracking)` together when a
caller lays out individual glyphs. Both use the direct `glyphs` query with
its ligature settings. Tracking is a signed distance in output units between
successive shaped glyphs, including spaces. A single glyph receives no
extra spacing. Zero tracking retains this shaping mode, so it can produce
different results from `path` and `advance_width`.

Width accumulates advances and kerning in font units before scaling. Paths
position each glyph using its scaled advance, tracking and pair kerning in
that order. The entire run shares the configured command budget. Non-finite
inputs, widths and generated positions are rejected. Existing APIs and
serialized command shapes are unchanged.

## Visible outline bounds

`bounds::path(&commands)` returns the minimum and maximum coordinates of
a laid-out glyph run. Call it on the output from `Font::path` or
`Font::tracked_path` before SVG rounding. It includes the interior extrema
of quadratic and cubic curves. Coordinates are in the run's output units.
An empty path gives a zero-sized box at the origin. Invalid coordinates
and overflowing curve calculations return an error.

These are geometric bounds. Callers still apply their own margins, stroke
widths and visual effects. Advance widths include spacing and serve a
separate layout purpose. The existing command format and font APIs are
unchanged. Consumers must pin a revision containing this module to use it.
