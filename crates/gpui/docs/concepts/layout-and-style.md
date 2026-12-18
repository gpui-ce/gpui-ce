# Layout and style

Styles define the appearance of an element and how it is sized and positioned
relative to other elements. Layout resolves those constraints across the element
tree into concrete screen bounds.

* [`Style`] holds the resolved defaults for an element. Text properties live in
  its [`TextStyle`], which descendants can inherit.
* [`StyleRefinement`] holds optional overrides. Its fields are `Option`s, so an
  unset field means "keep the inherited or default value".
* [`Styled`] is the trait that exposes the builder methods. Every styleable
  element implements it and stores a `StyleRefinement`; interactive elements
  hold that refinement inside their [`Interactivity`] struct alongside hover,
  focus, active, and event state.
* Rendering a view produces a tree of elements. GPUI merges each element's
  refinement over [`Style`]'s defaults, resolves sizes and positions across the
  tree with [Taffy](https://github.com/DioxusLabs/taffy), and passes the
  resulting bounds in logical pixels (screen-space coordinates) to prepaint and
  paint.

See the [`Styled`] trait documentation for individual method references. This
page explains the styling model and how layout, inheritance, and paint order
work together.

## Styles are method calls

Every type that implements [`Styled`] exposes builder methods named after
[Tailwind CSS](https://tailwindcss.com) utilities. GPUI does not run a CSS
engine: each method simply writes a field on the element's [`StyleRefinement`]:

```rust
# use gpui::{IntoElement, div, prelude::*, rgb};
# fn card() -> impl IntoElement {
div()
    .flex()
    .flex_col()
    .gap_2()
    .p_4()
    .rounded_lg()
    .bg(rgb(0xffffff))
    .shadow_md()
# }
```

As in most builder APIs, setting the same property twice keeps only the later
value. Additive methods are *rare* and say so in their documentation, say,
[`Styled::blur`] appends to the filter list, whereas a later
[`Styled::filter`] replaces the list wholesale.

This model extends to interaction states.
[`hover_style`](InteractiveElement::hover_style) and
[`active_style`](StatefulInteractiveElement::active_style) take a closure that
receives a fresh `StyleRefinement` and returns the overrides to apply while the
pointer hovers or presses the element:

```rust
# use gpui::{IntoElement, div, prelude::*, rgb};
# fn button() -> impl IntoElement {
div()
    .bg(rgb(0x2563eb))
    .hover_style(|style| style.bg(rgb(0x1d4ed8)))
    .child("Save")
# }
```

GPUI evaluates these closures once when building the element and merges the
stored refinement while the state is active.

Groups let descendants react to an ancestor's interaction state. Assign a name
to a container with [`group`](InteractiveElement::group), then style any
descendant with [`group_hover_style`](InteractiveElement::group_hover_style),
[`group_active_style`](StatefulInteractiveElement::group_active_style), or
[`group_drag_over_style`](InteractiveElement::group_drag_over_style) using that
exact name. Descendants do not need to call `group` themselves. Because groups
are scoped to the subtree under that ancestor rather than the whole window,
separate subtrees can reuse the same name without interfering, and a nested
element with the same name shadows the outer ancestor inside its own subtree.

## Inheritance and scope

Text properties cascade through the element hierarchy: setting color, font,
size, weight, line height, or [`rtl`](Styled::rtl) on a container applies to
every descendant that leaves that property unset. Box properties — such as
padding, margins, dimensions, backgrounds, and borders — apply only to the
element they are set on.

Each setter's documentation states its scope when the distinction is not
obvious. When you know a CSS property is inherited, look for the method on
[`TextStyle`] (or the matching `Styled` method) rather than on [`Style`]
directly.

## Lengths

Length types encode what a measurement scales with, and each style method's
parameter type restricts which units make sense there. They all convert into
[`Length`]:

| Constructor | Meaning |
| --- | --- |
| [`px`] | Logical pixels; GPUI multiplies them by the window's scale factor and snaps to the device pixel grid when painting. |
| [`rems`] | Multiples of the window's root font size, which starts at [`DEFAULT_REM_SIZE`] and changes with [`Window::set_rem_size`]. |
| [`relative`] | Fraction of the parent's size on that axis (`relative(0.5)` is `50%`). |
| [`auto`](crate::auto) | Deferred to the layout algorithm. |

Numbered spacing and sizing methods scale by [`DEFAULT_SPACING_UNIT`]
(`0.25rem` per unit): [`p_4`](Styled::p_4) is `1rem`,
[`gap_2`](Styled::gap_2) is `0.5rem`, and `0p5` steps such as
[`p_0p5`](Styled::p_0p5) are half a unit (`0.125rem`). At
[`DEFAULT_REM_SIZE`], each step converts directly to logical pixels; see
[`Styled#naming-scale`](Styled#naming-scale) for the full scale:

```rust
use gpui::{DEFAULT_REM_SIZE, DEFAULT_SPACING_UNIT, px, rems};

assert_eq!(rems(1.).to_pixels(DEFAULT_REM_SIZE), px(16.));
assert_eq!(DEFAULT_SPACING_UNIT.to_pixels(DEFAULT_REM_SIZE), px(4.));
```

In the same CSS fashion, [`rems`] is best reserved for typography, spacing, and
padding that you need to scale with a font size preference. Use [`px`] for
fixed chrome dimensions such as a `220px` sidebar or a `1px` border, and
[`relative`] when an element should take a proportion of its parent.
[`Window::set_rem_size`] updates the root scale for the whole window on the
next layout pass; custom elements (types that implement [`Element`]) can
temporarily override it during prepaint or paint with
[`Window::with_rem_size`].

## Flexbox and grid

A [`div`] defaults to [`Display::Block`], stacking children vertically in block
flow. Switch layout modes when arranging rows, columns, or two-dimensional
tracks:

* [`flex`](Styled::flex) arranges children in a row, or in a column with
  [`flex_col`](Styled::flex_col).
  * Cross-axis alignment: `items_*`, such as [`items_center`](Styled::items_center).
  * Main-axis distribution: `justify_*`, such as
    [`justify_between`](Styled::justify_between).
  * Spacing between siblings: `gap_*`, such as [`gap_2`](Styled::gap_2).
  * Wrapping: [`flex_wrap`](Styled::flex_wrap).
  * Per-child sizing: flex factors, `w_*`, `min_w_*`, and `max_w_*`.
* [`grid`](Styled::grid) arranges children in rows and columns configured with
  [`grid_cols`](Styled::grid_cols), [`grid_rows`](Styled::grid_rows), and
  [`col_span`](Styled::col_span).

The individual flex and grid setters document what they do, including the exact
factor each shorthand writes. Taffy implements the CSS Flexbox and Grid
specifications, so CSS reference documentation applies when debugging track
sizing or alignment, keeping in mind GPUI's defaults below.

### Choose the layout from the behavior you want

| Behavior | Use |
| --- | --- |
| Children flow inline, wrap as a group, and each child sizes to its content | block flow with [`inline`](Styled::inline) children, or `flex` with `flex_wrap` and `flex_none` children |
| Children share leftover space equally | `flex` with [`flex_1`](Styled::flex_1) on the flexible children |
| One pane stays fixed while the other fills the rest | `flex` with a fixed `w_*` and [`flex_shrink_0`](Styled::flex_shrink_0) pane plus a `flex_1` pane |
| Rows and columns align like a table | `grid` with `grid_cols` and [`col_span`](Styled::col_span) |

Two small patterns cover most layouts. A row with a fixed sidebar and a flexible
main pane:

```rust
# use gpui::{IntoElement, div, prelude::*, px};
# fn shell() -> impl IntoElement {
div()
    .size_full()
    .flex()
    .child(div().w(px(220.)).flex_shrink_0().child("Sidebar"))
    .child(div().flex_1().min_w_0().child("Content"))
# }
```

A grid table where the header spans every column:

```rust
# use gpui::{IntoElement, div, prelude::*, px};
# fn table() -> impl IntoElement {
div()
    .grid()
    .grid_cols(3)
    .gap_2()
    .child(div().col_span(3).child("Header"))
    .child("Left")
    .child("Middle")
    .child("Right")
# }
```

## Overflow and absolute positioning

Both axes default to `Overflow::Visible`, so children that overflow their
parent's bounds (that is, they are painted outside the box assigned to the
parent) remain visible. [`overflow_hidden`](Styled::overflow_hidden) clips at the
padding box. Scrolling needs its own container and is covered by the
[lists and scrolling guide](crate::_documentation::guides::lists_and_scrolling),
including how a bounded height and an [`ElementId`] keep the scroll offset across
frames.

[`absolute`](Styled::absolute) removes an element from flow and resolves `top`,
`left`, `right`, and `bottom` against its **direct parent's** box. Unlike CSS,
where default positioning is `static` and absolute offsets search upward for a
positioned ancestor, GPUI's default position is [`Position::Relative`], so every
parent already acts as the containing block.

### Why a flex row overflows its container

By default, a flex item's automatic minimum size is its `min-content` size —
the width of its widest unbreakable word or child. Because Taffy enforces that
floor, a `flex_1` child holding a long URL or an unwrapped `nowrap` line can
stay wider than the space it was given and overflow the row instead of
shrinking.

Lower that minimum floor whenever the content should shrink, wrap, or scroll:

```rust
# use gpui::{IntoElement, div, prelude::*, px};
# fn row() -> impl IntoElement {
div()
    .flex()
    .w(px(400.))
    // flex_shrink_0() keeps this pane at 200px instead of shrinking to share space.
    .child(div().w(px(200.)).flex_shrink_0().child("Fixed"))
    // Without min_w_0(), long content keeps this pane at its min-content width.
    .child(
        div()
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .child("A very long unbroken value that should wrap"),
    )
# }
```

[`min_w_0`](Styled::min_w_0) sets the floor to zero; `overflow_hidden` and
scroll overflow lower it as well. If a row still overflows, check for a child
whose minimum size is larger than the track: a fixed `w_*`, an unbreakable
string, or a nested flex container with the same problem.

## Overlays and paint order

Elements paint in tree order, with later siblings drawing over earlier ones. To
break out of local paint order and clip masks — for menus, tooltips, and
popovers — combine [`deferred`] and [`anchored`]:

* [`deferred`] lays out its child in place, then postpones prepaint and paint
  until ancestor trees finish drawing. Set [`Deferred::priority`] with a
  [`DeferredPriority`] to order it against other deferred elements; higher
  priorities paint on top. [`Deferred::priority_auto`] derives the priority from
  the deferred element that created this one.
* [`anchored`] places its children at a window or parent-relative coordinate and
  keeps them inside the viewport, flipping to the opposite corner on overflow by
  default or clamping to the edge with [`Anchored::snap_to_window`].

## Responsive layout

GPUI does not use CSS media queries. For window-level breakpoints, read
[`Window::viewport_size`] (the content area in logical pixels, excluding native
decorations) inside `render` and branch in Rust; resizing the window triggers a
fresh render automatically.

For components that adapt to the space their parent gives them rather than the
whole window, use [`container_query`]. It fills its parent by default, resolves
its own layout first, and then invokes your closure during prepaint with the
measured `Size<Pixels>`. Because the closure runs after the container's size is
fixed, the children it returns cannot resize the container itself.

```rust
# use gpui::{IntoElement, container_query, div, prelude::*, px};
# fn details() -> impl IntoElement {
container_query(|size, _window, _cx| {
    if size.width < px(320.) {
        div().flex_col().gap_2().child("Title").child("Body")
    } else {
        div().flex().gap_2().child("Title").child("Body")
    }
})
# }
```

The [`container_query`] documentation has a complete example; if you need the
measured size outside the closure, store it in your view and redraw as the
example does.

## Writing direction

[`rtl`](Styled::rtl) lays out a container and its descendants right to left for
scripts such as Arabic and Hebrew; [`ltr`](Styled::ltr) switches a nested
subtree back. Physical insets (`left`, `right`) keep their physical meaning in
both directions.
