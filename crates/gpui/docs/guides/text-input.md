# Accept text input

GPUI supports text input at two layers: ready-made editable text elements in
the `gpui_ce_elements` crate, and a low-level
[`EntityInputHandler`](gpui::EntityInputHandler) protocol in `gpui` for custom
editors.

## Ready-made fields in `gpui_ce_elements`

For standard single-line and multi-line inputs, use
`gpui_ce_elements::editable_text::text_input` and `text_area`. Both render an
`EditableTextElement` backed by an `EditableTextState` entity that manages text
storage, selection, undo history, IME composition, and focus.

Passing a weak state handle via `.state(...)` is optional: only create or
attach an `EditableTextState` when you need to pre-fill a value or read and
mutate the buffer from view code. Otherwise, a stable element ID is enough for
the window to retain the field's state across frames. Register the default
editing keybindings (`actions::default_bindings()` under
`actions::DEFAULT_INPUT_CONTEXT`) once at app startup so navigation, deletion,
clipboard, and undo/redo actions work out of the box.

See the `gpui_ce_elements::editable_text` module documentation for full usage
samples, styling options, state management, and action bindings, and the
[text input example](crate::_documentation::examples::text_input) for a
complete runnable form.

## Implement a custom `EntityInputHandler`

When building an editor that cannot use `gpui_ce_elements::editable_text`,
implement [`EntityInputHandler`](gpui::EntityInputHandler) on your view and
register an [`ElementInputHandler`](gpui::ElementInputHandler) with
[`Window::handle_input`](gpui::Window::handle_input) on every paint frame while
focused.

Every offset and range in [`EntityInputHandler`](gpui::EntityInputHandler) is
measured in **UTF-16 code units** to match macOS, Windows, and web IME APIs,
whereas Rust strings slice on **UTF-8 byte offsets**. Convert at the boundary
with [`utf16_to_utf8_offset`](gpui::utf16_to_utf8_offset) and
[`utf8_to_utf16_offset`](gpui::utf8_to_utf16_offset). Note two protocol rules:

* When `range` is `None` in `replace_text_in_range` or
  `replace_and_mark_text_in_range`, replace the current `marked` range if one
  exists, or the current `selection` otherwise.
* In `replace_and_mark_text_in_range`, `new_selected_range` is measured in
  UTF-16 code units *relative to `new_text`*, not from the start of the
  document — convert it against `new_text` and add the replacement's start byte.

```rust
use std::ops::Range;

use gpui::{
    Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Pixels, Point,
    UTF16Selection, Window, canvas, div, prelude::*, utf8_to_utf16_offset, utf16_to_utf8_offset,
};

struct RawField {
    focus_handle: FocusHandle,
    text: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
}

impl RawField {
    fn to_utf8_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        match range {
            Some(r) => utf16_to_utf8_offset(&self.text, r.start)..utf16_to_utf8_offset(&self.text, r.end),
            None => self.marked.clone().unwrap_or_else(|| self.selection.clone()),
        }
    }

    fn to_utf16_range(&self, range: &Range<usize>) -> Range<usize> {
        utf8_to_utf16_offset(&self.text, range.start)..utf8_to_utf16_offset(&self.text, range.end)
    }
}

impl EntityInputHandler for RawField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.to_utf8_range(Some(range_utf16));
        *adjusted_range = Some(self.to_utf16_range(&range));
        self.text.get(range).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16_range(&self.selection),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.to_utf16_range(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.to_utf8_range(range_utf16);
        let caret = range.start + text.len();
        self.text.replace_range(range, text);
        self.selection = caret..caret;
        self.marked = None;
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.to_utf8_range(range_utf16);
        let start = range.start;
        self.text.replace_range(range, new_text);
        self.marked = (!new_text.is_empty()).then_some(start..start + new_text.len());
        self.selection = match new_selected_range_utf16 {
            Some(sel) => {
                (start + utf16_to_utf8_offset(new_text, sel.start))
                    ..(start + utf16_to_utf8_offset(new_text, sel.end))
            }
            None => (start + new_text.len())..(start + new_text.len()),
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(utf8_to_utf16_offset(&self.text, self.selection.end))
    }
}

impl Render for RawField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let focus_handle = self.focus_handle.clone();
        div().track_focus(&self.focus_handle).size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    window.handle_input(&focus_handle, ElementInputHandler::new(bounds, view), cx);
                },
            )
            .size_full(),
        )
    }
}
```

In a full custom field, `bounds_for_range` and `character_index_for_point` query
your [`TextLayout`](gpui::TextLayout) so IME candidate windows anchor to the
caret and pointer clicks place the cursor accurately.

## See also

* [Handle keyboard shortcuts](crate::_documentation::guides::keyboard) — key
  contexts, bindings, and action propagation.
* [Manage focus](crate::_documentation::guides::focus) — `FocusHandle`s and
  `Tab` traversal across form fields.
* [Text input example](crate::_documentation::examples::text_input) — a runnable
  form combining `text_input` and `text_area`.
