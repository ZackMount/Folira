#![forbid(unsafe_code)]
use fs_query::{
    parser::{Options, TypoMode},
    rank_text,
};

#[test]
fn history_uses_file_name_relevance_and_original_order_for_ties() {
    let entries = [
        "myreport",
        "Annual report",
        "report designer",
        "report",
        "report.pdf",
        "report A",
        "report B",
    ];
    let rank = |text: &str, limit| {
        rank_text(
            text,
            Options::default(),
            entries.iter().copied().enumerate(),
            limit,
        )
    };
    assert_eq!(rank("report", 8), [3, 4, 5, 6, 2, 1, 0]);
    assert_eq!(rank("report", 2), [3, 4]);
    assert_eq!(rank("annual rep", 8), [1]);
    assert_eq!(rank("rep annual", 8), [1]);
    assert_eq!(rank("", 3), [0, 1, 2]);
}
#[test]
fn saved_query_supports_literal_syntax_unicode_and_configured_matching() {
    let entries = [
        "项目报告",
        "ext:pdf",
        "Café",
        "report",
        "Visual Studio Code",
    ];
    let rank = |text: &str, opts| rank_text(text, opts, entries.iter().copied().enumerate(), 8);
    let plain = Options::default();
    assert_eq!(rank("ext:p", plain), [1]);
    assert_eq!(rank("CAFE\u{301}", plain), [2]);
    assert_eq!(
        rank(
            "REPO",
            Options {
                case: true,
                ..plain
            }
        ),
        []
    );
    assert_eq!(rank("xmbg", plain), []);
    let fuzzy = Options {
        fuzzy: true,
        ..plain
    };
    assert_eq!(rank("xmbg", fuzzy), [0]);
    assert_eq!(rank("vsc", fuzzy), [4]);
    assert_eq!(
        rank(
            "reprot",
            Options {
                typo: TypoMode::Edit1,
                ..plain
            }
        ),
        [3]
    );
}
