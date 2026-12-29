use super::{FontStyle, HIGHLIGHTS, MAX_HIGHLIGHTS, Range, highlight_spans, layout_highlights};

#[test]
fn cached_highlights_keep_native_offsets_across_ranges_fonts_and_scripts() {
    for label in [
        "Sources/Renderer_042.rs",
        "文档/📂/cafe\u{301}.txt",
        "مستندات/תיקייה/ملف",
        "カタログ/한글/ABC",
    ] {
        let boundaries: Vec<_> = label.char_indices().map(|(i, _)| i).collect();
        let first = boundaries[0]..boundaries[2];
        let middle = boundaries[1]..boundaries[4];
        let tail = boundaries[4]..label.len();
        let ranges = [middle, first, tail];
        for (style, size, system) in [
            (FontStyle::Regular, 13., true),
            (FontStyle::Regular, 18., true),
            (FontStyle::Regular, 18., false),
            (FontStyle::Mono, 18., false),
        ] {
            // Laying out each range separately forces UTF-16 conversion from
            // the start, including when an earlier range ended on a surrogate pair.
            let expected: Vec<_> = ranges
                .iter()
                .flat_map(|r| {
                    layout_highlights(label, style, size, system, std::slice::from_ref(r))
                })
                .collect();
            for input in [&ranges[..], &ranges[..], &ranges[..2], &ranges[..]] {
                assert_eq!(
                    highlight_spans(label, style, size, system, input),
                    expected[..input.len()]
                );
            }
        }
    }
}

#[test]
fn highlight_ranges_clip_invalid_boundaries_without_poisoning_the_next_hit() {
    let label = "💾项目.txt";
    let spans =
        |ranges: &[Range<usize>]| highlight_spans(label, FontStyle::Regular, 13., true, ranges);
    let expected = spans(&[0..4, 4..label.len()]);
    assert_eq!(expected.len(), 2);
    for _ in 0..2 {
        assert_eq!(spans(&[0..4, 1..4, 4..5, 4..usize::MAX, 4..4]), expected);
    }
    assert_eq!(spans(&[]), [] as [(f32, f32); 0]);
}

#[test]
fn highlight_storage_is_bounded_and_evicts_incrementally() {
    HIGHLIGHTS.with_borrow_mut(|cache| *cache = super::Highlights::default());
    let render = |label: &str, ranges: &[Range<usize>]| {
        highlight_spans(label, FontStyle::Regular, 13., true, ranges)
    };
    assert_eq!(render(&"x".repeat(1025), &[0..1, 1..2]).len(), 2);
    let many: Vec<_> = (0..32).map(|n| n..n + 1).collect();
    assert_eq!(render(&"y".repeat(32), &many).len(), 32);
    HIGHLIGHTS.with_borrow(|cache| assert!(cache.entries.is_empty()));
    for n in 0..=MAX_HIGHLIGHTS {
        let text = format!("Folder {n}");
        assert_eq!(render(&text, &[0..1, 1..2]).len(), 2);
        assert_eq!(render(&text, &[0..2, 2..3]).len(), 2);
    }
    HIGHLIGHTS.with_borrow(|cache| {
        assert_eq!(cache.entries.len(), MAX_HIGHLIGHTS);
        assert_eq!(cache.order.len(), MAX_HIGHLIGHTS);
        assert!(!cache.entries.contains_key("Folder 0"));
        assert!(cache.entries.contains_key("Folder 1"));
    });
}

#[test]
fn prepared_search_hits_use_untruncated_coretext_offsets() {
    use crate::macos::text::glyphs;
    for text in [
        "renderer_123.rs",
        "源码/目录/表示/renderer.rs",
        "مسار/מסמך/renderer.rs",
        "cafe\u{301}/renderer.rs",
    ] {
        let name = text.find("renderer").unwrap();
        let ranges = [name..name + 8, 0..text.len()];
        for system in [true, false] {
            let expected = layout_highlights(text, FontStyle::Regular, 13., system, &ranges);
            let result =
                glyphs::shape_matched(text, FontStyle::Regular, 13., system, Some(48.), &ranges)
                    .unwrap();
            assert!(result.line.width < 49.);
            assert_eq!(result.spans, expected);
            super::remember(text, FontStyle::Regular, 13., system, &ranges, result.spans);
            assert_eq!(
                highlight_spans(text, FontStyle::Regular, 13., system, &ranges),
                expected
            );
        }
    }
}
