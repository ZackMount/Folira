use super::{Add, Field, Kind, Tool, choice, number, paged};

fn scope() -> Vec<Field> {
    vec![
        Field::new(
            "folder",
            Kind::Path,
            "Indexed folder to analyze. Defaults to all authorized locations.",
        ),
        choice(
            "metric",
            &["allocated", "logical"],
            "Rank by allocated disk space (default) or logical size.",
        ),
        number(
            "min_bytes",
            1,
            i64::MAX as u64,
            "Minimum size in the selected metric. Defaults to 1 byte.",
        ),
    ]
}

pub(super) fn add_tools(add: &mut Add<'_>) {
    let mut fields = scope();
    fields.push(number(
        "max_depth",
        1,
        64,
        "Maximum folder depth below the scope. Default 6. Use 1 for direct children.",
    ));
    add(
        Tool::Largest,
        "folira_largest_folders",
        "Rank large folders without overlapping ancestors and descendants. Splits containers dominated by subfolders, keeping projects and packages together. Use folder to drill down. Reports both ranked and remaining bytes.",
        paged(fields),
    );
    let mut fields = scope();
    fields.extend([
        choice("category",&["build","dependencies","environment","cache"],"Optional artifact category."),
        Field::new("toolchain",Kind::Text(64),"Optional toolchain from a previous result, e.g. cargo, node, python or cmake."),
        Field::new("profile",Kind::Text(128),"Optional exact output folder name, e.g. debug or release."),
        number("inactive_days",1,36500,"Require both the latest artifact change and the latest indexed project input to be this old. Excludes incomplete or unknown histories."),
        choice("group_by",&["folder","project","category"],"Return individual folders (default) or totals for each project or category."),
    ]);
    add(
        Tool::Development,
        "folira_development_artifacts",
        "Find likely build outputs, dependencies, environments and caches by indexed structural evidence. Returns disjoint sizes and modification times without reading file contents. Estimates do not imply a folder is safe to delete.",
        paged(fields),
    );
}
