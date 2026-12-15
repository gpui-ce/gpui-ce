use crate::{App, IntoElement, RenderOnce, StyleRefinement, Styled, ViewElement, Window};
use itertools::Either;

impl<L: Styled, R: Styled> Styled for Either<L, R> {
    fn style(&mut self) -> &mut StyleRefinement {
        match self {
            Either::Left(v) => v.style(),
            Either::Right(v) => v.style(),
        }
    }
}

impl<L: 'static + IntoElement, R: 'static + IntoElement> IntoElement for Either<L, R> {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl<L: 'static + IntoElement, R: 'static + IntoElement> RenderOnce for Either<L, R> {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        match self {
            itertools::Either::Left(e) => e.into_any_element(),
            itertools::Either::Right(e) => e.into_any_element(),
        }
    }
}
