use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use gpui::{
    FontFallbacks, InlineLayoutRequest, ParagraphDirection, PlatformTextSystem, TestTextSystem,
    TextAlign, TextLayoutOptions, TextLayoutRequest, TextRun, UnicodeBidi, WhiteSpace, font, px,
};
use gpui_ce_parley::ParleyTextSystem;
use gpui_fonts::{IBM_PLEX, LILEX, SOURCE_SERIF};
use std::borrow::Cow;

fn text_system() -> (ParleyTextSystem, TextRun) {
    let system = ParleyTextSystem::new(TestTextSystem).with_fallback_families([IBM_PLEX.family]);

    system
        .add_fonts(vec![
            Cow::Borrowed(IBM_PLEX.data),
            Cow::Borrowed(LILEX.data),
            Cow::Borrowed(SOURCE_SERIF.data),
        ])
        .unwrap();
    let mut descriptor = font(IBM_PLEX.family);
    descriptor.fallbacks = Some(FontFallbacks::from_fonts(vec![
        SOURCE_SERIF.family.to_string(),
        LILEX.family.to_string(),
    ]));
    (
        system,
        TextRun {
            len: 0,
            font: descriptor,
            letter_spacing: None,
            ..Default::default()
        },
    )
}

fn code_text() -> String {
    "fn layout(text: &str, width: Pixels) -> LineLayout { cache.get(text, width) } ".repeat(64)
}

fn bench_text_pipeline(criterion: &mut Criterion) {
    let (system, base_run) = text_system();
    let code = code_text();
    let multilingual =
        "office cafe\u{301} العربية אבג 日本語 ไทย 👩🏽‍💻 🇬🇧 one two three four".repeat(16);

    let mut group = criterion.benchmark_group("parley_text_pipeline");
    for (name, text, font_size, wrap_width) in [
        ("layout_code_warm", code.as_str(), 14.0, None),
        (
            "layout_multilingual_warm",
            multilingual.as_str(),
            16.0,
            None,
        ),
        (
            "wrap_multilingual_warm",
            multilingual.as_str(),
            16.0,
            Some(px(480.0)),
        ),
    ] {
        let runs = [TextRun {
            len: text.len(),
            ..base_run.clone()
        }];

        group.bench_function(name, |bencher| {
            bencher.iter(|| {
                system.layout_text(TextLayoutRequest {
                    text,
                    font_size: px(font_size),
                    runs: &runs,
                    options: TextLayoutOptions {
                        wrap_width,
                        text_align: TextAlign::Left,
                        ..Default::default()
                    },
                })
            });
        });
    }

    group.bench_function("layout_multilingual_cold", |bencher| {
        bencher.iter_batched(
            text_system,
            |(system, run)| {
                let runs = [TextRun {
                    len: multilingual.len(),
                    ..run
                }];

                system.layout_text(TextLayoutRequest {
                    text: &multilingual,
                    font_size: px(16.0),
                    runs: &runs,
                    options: TextLayoutOptions {
                        text_align: TextAlign::Left,
                        ..Default::default()
                    },
                })
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

fn bench_inline_whitespace(criterion: &mut Criterion) {
    let (system, base_run) = text_system();
    let text = "   café\t    العربية   beta  ".repeat(32);
    let runs = [TextRun {
        len: text.len(),
        ..base_run
    }];
    let mut group = criterion.benchmark_group("parley_inline_whitespace");

    for (case, white_space, unicode_bidi) in [
        ("preserve", WhiteSpace::PreWrap, UnicodeBidi::Normal),
        ("collapse", WhiteSpace::Normal, UnicodeBidi::Normal),
        (
            "collapse_with_bidi",
            WhiteSpace::Normal,
            UnicodeBidi::Isolate,
        ),
    ] {
        let request = InlineLayoutRequest {
            text: &text,
            runs: &runs,
            text_styles: &[],
            boxes: &[],
            base_font: &runs[0].font,
            font_size: px(16.),
            line_height: px(24.),
            white_space,
            options: TextLayoutOptions {
                wrap_width: Some(px(480.)),
                direction: ParagraphDirection::LeftToRight,
                unicode_bidi,
                ..Default::default()
            },
            bidi_scopes: &[],
            anchors: &[],
        };

        group.bench_function(format!("{case}_warm"), |bencher| {
            bencher.iter(|| system.layout_inline(request));
        });

        group.bench_function(format!("{case}_cold"), |bencher| {
            bencher.iter_batched(
                || text_system().0,
                |system| system.layout_inline(request),
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

criterion_group!(benches, bench_text_pipeline, bench_inline_whitespace);
criterion_main!(benches);
