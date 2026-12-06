# Future work

## Whitespace at wrapped line starts

Extend GPUI's existing whitespace behavior once Parley implements the necessary support tracked in [issue #619](https://github.com/linebender/parley/issues/619).

## Out-of-flow boxes

[`InlineBoxKind::OutOfFlow`](https://docs.rs/parley/0.11.1/parley/enum.InlineBoxKind.html#variant.OutOfFlow) already exists in 0.11.1. It can provide an absolute inline child's static position without affecting text flow. Taffy must still handle sizing, insets, and final placement.
