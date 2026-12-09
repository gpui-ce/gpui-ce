# Future work

## Out-of-flow boxes

[`InlineBoxKind::OutOfFlow`](https://docs.rs/parley/0.11.1/parley/enum.InlineBoxKind.html#variant.OutOfFlow) already exists in 0.11.1. It can provide an absolute inline child's static position without affecting text flow. Taffy must still handle sizing, insets, and final placement.
