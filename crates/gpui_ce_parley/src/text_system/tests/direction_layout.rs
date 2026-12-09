use super::test_system;
use gpui::{
    AppContext, Bounds, Context, HeadlessAppContext, IntoElement, Pixels, Render, Window, div,
    prelude::*, px, size,
};

struct DirectionFlexView {
    direction: gpui::LayoutDirection,
    cached_child: gpui::Entity<CachedDirectionChild>,
    cached_arabic: gpui::Entity<CachedArabicChild>,
}

struct CachedDirectionChild;
struct CachedArabicChild {
    text: gpui::SharedString,
}

impl Render for CachedDirectionChild {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().flex().justify_start().size_full().child(
            div()
                .w(px(30.0))
                .h(px(20.0))
                .debug_selector(|| "cached-first".into()),
        )
    }
}

impl Render for CachedArabicChild {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.text.clone())
    }
}

impl Render for DirectionFlexView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let item = |selector: &'static str| {
            div()
                .w(px(30.0))
                .h(px(20.0))
                .debug_selector(move || selector.into())
        };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .direction(self.direction)
                    .flex()
                    .flex_row_reverse()
                    .justify_start()
                    .w(px(200.0))
                    .h(px(20.0))
                    .debug_selector(|| "logical-row".into())
                    .child(item("logical-first"))
                    .child(item("logical-second")),
            )
            .child(
                div()
                    .direction(self.direction)
                    .flex()
                    .flex_row_reverse()
                    .justify_flex_start()
                    .w(px(200.0))
                    .h(px(20.0))
                    .debug_selector(|| "flex-row".into())
                    .child(item("flex-first"))
                    .child(item("flex-second")),
            )
            .child(
                div()
                    .direction(self.direction)
                    .grid()
                    .grid_cols(2)
                    .w(px(200.0))
                    .h(px(20.0))
                    .debug_selector(|| "grid-row".into())
                    .child(item("grid-first"))
                    .child(item("grid-second")),
            )
            .child(
                div()
                    .direction(self.direction)
                    .w(px(200.0))
                    .h(px(20.0))
                    .debug_selector(|| "cached-row".into())
                    .child(
                        self.cached_child
                            .clone()
                            .cached(gpui::StyleRefinement::default().size_full()),
                    ),
            )
            .child(
                div()
                    .direction(self.direction)
                    .w(px(200.0))
                    .h(px(20.0))
                    .debug_selector(|| "deferred-row".into())
                    .child(gpui::deferred(
                        div().flex().justify_start().size_full().child(
                            div()
                                .w(px(30.0))
                                .h(px(20.0))
                                .debug_selector(|| "deferred-first".into()),
                        ),
                    )),
            )
            .child(
                div()
                    .direction(gpui::LayoutDirection::Auto)
                    .flex()
                    .justify_start()
                    .w(px(200.0))
                    .h(px(20.0))
                    .debug_selector(|| "auto-cached-row".into())
                    .child(
                        div()
                            .w(px(30.0))
                            .h(px(20.0))
                            .debug_selector(|| "auto-cached-item".into())
                            .child(
                                self.cached_arabic
                                    .clone()
                                    .cached(gpui::StyleRefinement::default().size_full()),
                            ),
                    ),
            )
    }
}

fn bounds(
    cx: &mut HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    selector: &str,
) -> Bounds<Pixels> {
    cx.debug_bounds(window, selector)
        .unwrap()
        .unwrap_or_else(|| panic!("missing {selector}"))
}

#[test]
fn direction_updates_logical_and_flex_relative_alignment() {
    let mut cx = HeadlessAppContext::new(test_system());
    let window = cx
        .open_window(size(px(320.0), px(160.0)), |_window, cx| {
            let cached_child = cx.new(|_| CachedDirectionChild);
            let cached_arabic = cx.new(|_| CachedArabicChild {
                text: "مرحبا".into(),
            });
            cx.new(|_| DirectionFlexView {
                direction: gpui::LayoutDirection::RightToLeft,
                cached_child,
                cached_arabic,
            })
        })
        .unwrap();
    cx.run_until_parked();

    let any_window = window.into();
    let logical_row = bounds(&mut cx, any_window, "logical-row");
    let logical_first = bounds(&mut cx, any_window, "logical-first");
    let flex_row = bounds(&mut cx, any_window, "flex-row");
    let flex_first = bounds(&mut cx, any_window, "flex-first");
    let grid_row = bounds(&mut cx, any_window, "grid-row");
    let grid_first = bounds(&mut cx, any_window, "grid-first");
    let cached_row = bounds(&mut cx, any_window, "cached-row");
    let cached_first = bounds(&mut cx, any_window, "cached-first");
    let auto_cached_row = bounds(&mut cx, any_window, "auto-cached-row");
    let auto_cached_item = bounds(&mut cx, any_window, "auto-cached-item");
    let deferred_row = bounds(&mut cx, any_window, "deferred-row");
    let deferred_first = bounds(&mut cx, any_window, "deferred-first");
    assert!(logical_first.origin.x > logical_row.center().x);
    assert!(flex_first.right() < flex_row.center().x);
    assert!(grid_first.origin.x > grid_row.center().x);
    assert!(cached_first.origin.x > cached_row.center().x);
    assert!(auto_cached_item.origin.x > auto_cached_row.center().x);
    assert!(deferred_first.origin.x > deferred_row.center().x);

    window
        .update(&mut cx, |view, _, cx| {
            view.direction = gpui::LayoutDirection::LeftToRight;
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();

    let logical_first = bounds(&mut cx, any_window, "logical-first");
    let flex_first = bounds(&mut cx, any_window, "flex-first");
    let grid_first = bounds(&mut cx, any_window, "grid-first");
    let cached_first = bounds(&mut cx, any_window, "cached-first");
    let auto_cached_item = bounds(&mut cx, any_window, "auto-cached-item");
    let deferred_first = bounds(&mut cx, any_window, "deferred-first");
    assert!(logical_first.right() < logical_row.center().x);
    assert!(flex_first.origin.x > flex_row.center().x);
    assert!(grid_first.right() < grid_row.center().x);
    assert!(cached_first.right() < cached_row.center().x);
    assert!(auto_cached_item.origin.x > auto_cached_row.center().x);
    assert!(deferred_first.right() < deferred_row.center().x);

    window
        .update(&mut cx, |view, _, cx| {
            view.cached_arabic.update(cx, |child, cx| {
                child.text = "English".into();
                cx.notify();
            });
        })
        .unwrap();
    cx.run_until_parked();

    let auto_cached_item = bounds(&mut cx, any_window, "auto-cached-item");
    assert!(auto_cached_item.right() < auto_cached_row.center().x);
}
