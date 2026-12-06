use crate::text_system::bidi::SourceMap;
use gpui::{InlineTextStyle, WhiteSpace};
use parley::{TextWrapMode, TreeBuilder, WhiteSpaceCollapse};
use std::{iter::repeat_n, ops::Range};

pub(super) fn parley_whitespace(mode: WhiteSpace) -> (WhiteSpaceCollapse, TextWrapMode) {
    match mode {
        WhiteSpace::Normal => (WhiteSpaceCollapse::Collapse, TextWrapMode::Wrap),
        WhiteSpace::Nowrap => (WhiteSpaceCollapse::Collapse, TextWrapMode::NoWrap),
        WhiteSpace::Pre => (WhiteSpaceCollapse::Preserve, TextWrapMode::NoWrap),
        WhiteSpace::PreWrap => (WhiteSpaceCollapse::Preserve, TextWrapMode::Wrap),
        WhiteSpace::PreLine => (WhiteSpaceCollapse::PreserveBreaks, TextWrapMode::Wrap),
        WhiteSpace::BreakSpaces => (WhiteSpaceCollapse::BreakSpaces, TextWrapMode::Wrap),
    }
}

pub(super) fn needs_whitespace_mapping(
    root: WhiteSpace,
    styles: &[InlineTextStyle],
    text: &str,
) -> bool {
    let collapses = |mode| {
        matches!(
            mode,
            WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
        )
    };

    let collapses = collapses(root)
        || styles
            .iter()
            .filter_map(|style| style.white_space)
            .any(collapses);

    collapses && text.bytes().any(|byte| byte.is_ascii_whitespace())
}

pub(super) fn whitespace_at(
    root: WhiteSpace,
    styles: &[InlineTextStyle],
    idx: usize,
) -> WhiteSpace {
    styles
        .iter()
        .rfind(|style| style.range.contains(&idx))
        .and_then(|style| style.white_space)
        .unwrap_or(root)
}

/// Follows the builder's emitted text, including spaces it defers across style and box boundaries.
pub(super) struct TextMapping {
    map: SourceMap,
    pending: Option<PendingSpace>,
    wrapped_spaces: Vec<Range<usize>>,
}

struct PendingSpace {
    source: Range<usize>,
    wraps: bool,
    first_wraps: bool,
}

impl TextMapping {
    pub(super) fn new(source_len: usize) -> Self {
        Self {
            map: SourceMap {
                source_to_backend: vec![0; source_len + 1],
                backend_to_source: vec![0],
                box_ranges: Vec::new(),
            },
            pending: None,
            wrapped_spaces: Vec::new(),
        }
    }

    fn append(&mut self, source: Range<usize>, emitted: usize) {
        let backend_start = self.map.backend_to_source.len() - 1;

        if emitted == source.len() {
            self.map.backend_to_source.pop();
            self.map.backend_to_source.extend(source.start..=source.end);

            for (source_idx, backend_idx) in source.clone().zip(backend_start..) {
                self.map.source_to_backend[source_idx] = backend_idx;
            }
        } else {
            *self.map.backend_to_source.last_mut().unwrap() = if emitted == 0 {
                source.end
            } else {
                source.start
            };

            self.map
                .backend_to_source
                .extend(repeat_n(source.end, emitted));
            self.map.source_to_backend[source.start] = backend_start;
            self.map.source_to_backend[source.start + 1..source.end].fill(backend_start + emitted);
        }

        self.map.source_to_backend[source.end] = backend_start + emitted;
    }

    fn resolve_pending(&mut self, emitted: usize) {
        let Some(pending) = self.pending.take() else {
            return;
        };

        if emitted > 0 && pending.wraps && !pending.first_wraps {
            let start = self.map.backend_to_source.len() - 1;
            self.wrapped_spaces.push(start..start + emitted);
        }

        self.append(pending.source, emitted);
    }

    pub(super) fn push_text(
        &mut self,
        builder: &mut TreeBuilder<'_, usize>,
        text: &str,
        range: Range<usize>,
        wraps: bool,
    ) {
        for (offset, character) in text[range.clone()].char_indices() {
            let start = range.start + offset;
            let source = start..start + character.len_utf8();
            let before = builder.text().len();
            builder.push_text(&text[source.clone()]);
            let emitted = builder.text().len() - before;

            if emitted == 0 && builder.has_pending_whitespace() {
                let pending = self.pending.get_or_insert_with(|| PendingSpace {
                    source: source.clone(),
                    wraps,
                    first_wraps: wraps,
                });
                pending.source.end = source.end;
                pending.wraps |= wraps;

                continue;
            }

            let prefix = emitted.saturating_sub(source.len());

            self.resolve_pending(prefix);
            self.append(source, emitted - prefix);
        }
    }

    pub(super) fn push_box(&mut self, source: Range<usize>, before: usize, end: usize) {
        let start = end - '\u{fffc}'.len_utf8();

        self.resolve_pending(start - before);
        self.append(source, end - start);

        if let Some(previous) = self.map.box_ranges.last_mut()
            && previous.end == start
        {
            previous.end = end;
        } else {
            self.map.box_ranges.push(start..end);
        }
    }

    pub(super) fn finish(mut self) -> (SourceMap, Vec<Range<usize>>) {
        self.resolve_pending(0);

        (self.map, self.wrapped_spaces)
    }
}
