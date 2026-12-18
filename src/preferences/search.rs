//! Full-text, Pinyin, fuzzy, and typo-tolerant Preferences search index covering every built-in
//! setting and all user-customized data (layouts, color presets, Treemap categories/extensions,
//! exclusions, shortcuts, and global hotkey).

mod catalog;

use super::{
    Page, PrefsContext, Settings, appearance::AppearanceTab, colors::ActiveSlot,
    spotlight::SettingTarget,
};
use crate::{
    commands::{self, workspace_name},
    i18n::Locale,
    updater::{AUTHOR, BUILD_DATE, CURRENT_VERSION, REPO_DISPLAY},
};
use fs_query::text_match::match_fields;
use std::ops::Range;

const MAX_HITS: usize = 50;

#[derive(Clone, Debug)]
pub(super) struct SearchEntry {
    pub page: Page,
    pub appearance_tab: Option<AppearanceTab>,
    pub open_color_slot: Option<ActiveSlot>,
    pub target: SettingTarget,
    pub title: String,
    pub subtitle: String,
    pub keywords: String,
}

#[derive(Clone, Debug)]
pub(super) struct SearchHit {
    pub entry: SearchEntry,
    pub score: u32,
    pub title_ranges: Vec<Range<usize>>,
    pub subtitle_ranges: Vec<Range<usize>>,
}

impl SearchEntry {
    pub(super) fn simple(
        page: Page,
        target: SettingTarget,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        keywords: impl Into<String>,
    ) -> Self {
        Self {
            page,
            appearance_tab: None,
            open_color_slot: None,
            target,
            title: title.into(),
            subtitle: subtitle.into(),
            keywords: keywords.into(),
        }
    }

    pub(super) fn with_tab(mut self, tab: AppearanceTab) -> Self {
        self.appearance_tab = Some(tab);
        self
    }

    pub(super) fn with_color_slot(mut self, slot: ActiveSlot) -> Self {
        self.appearance_tab = Some(AppearanceTab::Colors);
        self.open_color_slot = Some(slot);
        self
    }
}

/// Search every built-in preference and all user-custom content with plain forgiving matching
/// (exact, Pinyin, word-fuzzy, CJK subsequence, and 1-edit typo guessing — no query syntax).
#[must_use]
pub(super) fn search_preferences(
    state: &Settings,
    info: &PrefsContext<'_>,
    query: &str,
) -> Vec<SearchHit> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let entries = build_entries(state, info);
    let mut hits = Vec::new();
    for (order, entry) in entries.into_iter().enumerate() {
        let fields = [
            (entry.title.as_str(), 4_u16),
            (entry.subtitle.as_str(), 2_u16),
            (entry.keywords.as_str(), 1_u16),
        ];
        if let Some((score, ranges)) = match_fields(&fields, trimmed) {
            hits.push((
                order,
                SearchHit {
                    entry,
                    score,
                    title_ranges: ranges[0].clone(),
                    subtitle_ranges: ranges[1].clone(),
                },
            ));
        }
    }
    hits.sort_by(|a, b| b.1.score.cmp(&a.1.score).then_with(|| a.0.cmp(&b.0)));
    hits.truncate(MAX_HITS);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

fn build_entries(state: &Settings, info: &PrefsContext<'_>) -> Vec<SearchEntry> {
    let mut out = Vec::with_capacity(110);
    push_general_core(&mut out, state);
    push_general_navigation(&mut out, state);
    push_appearance(&mut out, state);
    catalog::push_colors(&mut out, state);
    push_layouts(&mut out, state);
    catalog::push_motion(&mut out, state);
    push_indexing(&mut out, state, info);
    push_shortcuts(&mut out, state, info);
    push_about(&mut out, state);
    let s = state.locale.strings();
    super::mcp::search_entries(&mut out, s);
    out
}

fn push_general_rows(
    out: &mut Vec<SearchEntry>,
    page_lbl: &str,
    items: &[(SettingTarget, &str, &str, String)],
) {
    for (target, title, sec, kw) in items {
        out.push(SearchEntry::simple(
            Page::General,
            *target,
            *title,
            format!("{page_lbl} · {sec}"),
            kw.clone(),
        ));
    }
}

fn push_general_core(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let lang_names: String = Locale::ALL
        .iter()
        .map(|l| format!("{} {}", l.native_name(), l.code()))
        .collect::<Vec<_>>()
        .join(" ");
    push_general_rows(
        out,
        s.general,
        &[
            (
                SettingTarget::GeneralLaunchAtLogin,
                s.launch_at_login,
                s.general_startup,
                format!(
                    "{} startup autostart boot login 开机 启动",
                    en.launch_at_login
                ),
            ),
            (
                SettingTarget::GeneralShowInDock,
                s.show_in_dock,
                s.general_startup,
                format!("{} dock icon 程序坞 图标", en.show_in_dock),
            ),
            (
                SettingTarget::GeneralHideDockOnClose,
                s.hide_dock_on_close,
                s.general_startup,
                format!("{} dock close hide tray 程序坞 隐藏", en.hide_dock_on_close),
            ),
            (
                SettingTarget::GeneralLanguage,
                s.language,
                s.general_language_updates,
                format!("{} {} locale i18n 语言 翻译", en.language, lang_names),
            ),
            (
                SettingTarget::GeneralAutoCheckUpdates,
                s.auto_check_updates,
                s.general_language_updates,
                format!(
                    "{} update release version 更新 自动检查",
                    en.auto_check_updates
                ),
            ),
        ],
    );
}

fn push_general_navigation(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    push_general_rows(
        out,
        s.general,
        &[
            (
                SettingTarget::GeneralSearchEnter,
                s.search_enter_action,
                s.general_navigation,
                format!(
                    "{} {} {} enter return open focus 回车 搜索 打开",
                    en.search_enter_action, s.search_enter_focus, s.search_enter_open
                ),
            ),
            (
                SettingTarget::GeneralMiddleClickFile,
                s.middle_click_file,
                s.general_navigation,
                format!(
                    "{} {} {} mouse middle click quicklook reveal 中键 鼠标",
                    en.middle_click_file, s.quick_look, s.reveal
                ),
            ),
            (
                SettingTarget::GeneralDragBehavior,
                s.drag_behavior,
                s.general_navigation,
                format!(
                    "{} {} {} marquee drag box select 拖拽 框选",
                    en.drag_behavior, s.drag_marquee_select, s.drag_files
                ),
            ),
            (
                SettingTarget::GeneralDragModifier,
                s.drag_modifier,
                s.general_navigation,
                format!(
                    "{} ctrl control option alt shift command 修饰键 拖拽",
                    en.drag_modifier
                ),
            ),
            (
                SettingTarget::GeneralDragTransfer,
                s.drag_transfer,
                s.general_navigation,
                format!(
                    "{} {} {} {} copy move alias 拖拽 复制 移动 替身",
                    en.drag_transfer,
                    s.drag_transfer_copy,
                    s.drag_transfer_move,
                    s.drag_transfer_reference
                ),
            ),
        ],
    );
    push_general_search(out, state);
}

fn push_general_search(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    push_general_rows(
        out,
        s.general,
        &[
            (
                SettingTarget::GeneralAutoSelectFirst,
                s.auto_select_first,
                s.general_navigation,
                format!(
                    "{} first result select search 自动选中 第一项",
                    en.auto_select_first
                ),
            ),
            (
                SettingTarget::GeneralRecordHistory,
                s.record_searches,
                s.general_navigation,
                format!(
                    "{} {} history recent queries 记录 搜索历史",
                    en.record_searches, en.recent_searches
                ),
            ),
            (
                SettingTarget::GeneralHideFoldersInSearch,
                s.hide_folders_in_search,
                s.general_navigation,
                format!(
                    "{} folder directory file everything 隐藏 文件夹 目录",
                    en.hide_folders_in_search
                ),
            ),
            (
                SettingTarget::GeneralPinyinFuzzy,
                s.pinyin_fuzzy_search,
                s.general_navigation,
                format!(
                    "{} pinyin fuzzy chinese acronym 拼音 模糊 中文",
                    en.pinyin_fuzzy_search
                ),
            ),
            (
                SettingTarget::GeneralTypoTolerance,
                s.typo_tolerance,
                s.general_navigation,
                format!(
                    "{} typo spell fuzzy edit tolerance 拼写 容错 纠错 错别字",
                    en.typo_tolerance
                ),
            ),
            (
                SettingTarget::GeneralShowCreatedColumn,
                s.col_show_created,
                s.general_navigation,
                format!(
                    "{} created date birthtime column search table 创建时间 创建日期 列",
                    en.col_show_created
                ),
            ),
            (
                SettingTarget::GeneralEventLogMaxMb,
                s.event_log_max_mb,
                s.general_navigation,
                format!(
                    "{} {} MB memory buffer ring event log 日志 内存 大小 上限 事件",
                    en.event_log_max_mb, state.general.event_log_max_mb
                ),
            ),
        ],
    );
}

fn push_appearance(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let sub = format!("{} · {}", s.appearance, s.appearance_general);
    let rows: &[(SettingTarget, &str, String)] = &[
        (
            SettingTarget::AppearanceMode,
            s.mode,
            format!(
                "{} {} {} {} theme dark light system 主题 深色 浅色 暗黑 跟随系统",
                en.mode, s.system, s.dark, s.light
            ),
        ),
        (
            SettingTarget::AppearanceFileIcons,
            s.file_icon_style,
            format!(
                "{} {} {} icon app macos native vector symbol 图标 文件图标 应用图标 系统图标 重绘",
                en.file_icon_style, s.file_icons_system, s.file_icons_vector
            ),
        ),
        (
            SettingTarget::AppearanceSystemFont,
            s.fonts,
            format!(
                "{} font typography san francisco pingfang 字体 系统字体",
                en.fonts
            ),
        ),
        (
            SettingTarget::AppearanceSplitPathBar,
            s.split_path_bar,
            format!(
                "{} breadcrumb status bar path 路径栏 状态栏 分栏",
                en.split_path_bar
            ),
        ),
        (
            SettingTarget::AppearanceTextSize,
            s.size,
            format!("{} font size text pt 字号 字体大小 文字大小", en.size),
        ),
        (
            SettingTarget::AppearanceGap,
            s.gap,
            format!("{} tile gap spacing 间距 缝隙", en.gap),
        ),
        (
            SettingTarget::AppearanceMargin,
            s.margin,
            format!("{} outer margin padding 边距 外边距", en.margin),
        ),
        (
            SettingTarget::AppearanceRounding,
            s.radius,
            format!("{} corner radius round 圆角 弧度", en.radius),
        ),
        (
            SettingTarget::AppearanceBorder,
            s.border,
            format!("{} border stroke focus 边框 描边", en.border),
        ),
        (
            SettingTarget::AppearanceDim,
            s.dim,
            format!("{} dim inactive opacity 变暗 透明度 暗化", en.dim),
        ),
        (
            SettingTarget::AppearanceReset,
            s.reset_appearance,
            format!(
                "{} reset default restore appearance 重置 外观 默认",
                en.reset_appearance
            ),
        ),
    ];
    for (target, title, kw) in rows {
        out.push(
            SearchEntry::simple(Page::Appearance, *target, *title, sub.clone(), kw.clone())
                .with_tab(AppearanceTab::General),
        );
    }
}

fn push_layouts(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::Layouts;

    out.push(SearchEntry::simple(
        p,
        SettingTarget::LayoutsToolbar,
        s.new_workspace,
        s.layouts,
        format!(
            "{} {} {} {} workspace layout export import 新建 工作区 布局 导出 导入",
            en.new_workspace, s.export_layouts, s.import_append, s.import_replace
        ),
    ));
    for i in 0..state.tiles.len() {
        let name = workspace_name(&state.tiles, i, s);
        out.push(SearchEntry::simple(
            p,
            SettingTarget::LayoutsWorkspace(i),
            name,
            format!("{} · #{}", s.layouts, i + 1),
            format!("workspace layout tab {} 工作区 布局 分屏", i + 1),
        ));
    }
    out.push(SearchEntry::simple(
        p,
        SettingTarget::LayoutsRestore,
        s.reset,
        s.layouts,
        format!(
            "{} {} reset restore default layout 重置 恢复默认 布局",
            en.reset, s.restore_defaults_hint
        ),
    ));
}

fn push_indexing(out: &mut Vec<SearchEntry>, state: &Settings, info: &PrefsContext<'_>) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::Indexing;
    out.push(SearchEntry::simple(
        p,
        SettingTarget::IndexingAccess,
        s.access,
        format!("{} · {}", s.indexing, info.status),
        format!(
            "{} {} {} {} fda full disk access privacy permission 完全磁盘访问 权限 隐私 索引",
            en.access, s.probe, s.settings, s.fda_guide_title
        ),
    ));
    out.push(SearchEntry::simple(
        p,
        SettingTarget::IndexingExclusionsToggle,
        s.exclusions,
        s.indexing,
        format!(
            "{} {} {} exclude ignore directory folder 排除 忽略 目录 文件夹",
            en.exclusions, s.exclusions_choose_folder, s.exclusions_apply
        ),
    ));
    for line in state.exclusions.text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push(SearchEntry::simple(
            p,
            SettingTarget::IndexingExclusionsEditor,
            trimmed.to_owned(),
            format!("{} · {}", s.indexing, s.exclusions),
            format!("exclude ignore path directory 排除 目录 路径 {trimmed}"),
        ));
    }
}

fn push_shortcuts(out: &mut Vec<SearchEntry>, state: &Settings, info: &PrefsContext<'_>) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::Shortcuts;
    let global_hint = commands::format_global_hotkey(&state.hotkey);
    out.push(SearchEntry::simple(
        p,
        SettingTarget::ShortcutsGlobal,
        s.summon,
        format!("{} · {global_hint}", s.global),
        format!(
            "{} {} {} global hotkey summon shortcut 全局 快捷键 热键 呼出",
            en.summon, en.global, state.hotkey
        ),
    ));
    for spec in info.table {
        let Some(id) = spec.command.shortcut_id() else {
            continue;
        };
        let hint = spec.hint(&state.hotkey);
        let group_title = spec.group.title(s);
        let subtitle = if hint.is_empty() {
            format!("{} · {group_title}", s.shortcuts)
        } else {
            format!("{group_title} · {hint}")
        };
        out.push(SearchEntry::simple(
            p,
            SettingTarget::ShortcutsCommand(spec.command),
            spec.label.clone(),
            subtitle,
            format!("{id} {hint} shortcut keybind 快捷键 绑定"),
        ));
    }
}

fn push_about(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::About;
    out.push(SearchEntry::simple(
        p,
        SettingTarget::AboutInfo,
        format!("{} v{CURRENT_VERSION}", crate::NAME),
        format!("{} · {AUTHOR}", s.about),
        format!(
            "{} {} {} {BUILD_DATE} {REPO_DISPLAY} github version author 关于 版本 作者 仓库",
            en.about, s.about_version, s.about_author
        ),
    ));
    out.push(SearchEntry::simple(
        p,
        SettingTarget::AboutUpdates,
        s.check_updates,
        s.about,
        format!(
            "{} update download install release 检查更新 升级 下载",
            en.check_updates
        ),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{preferences::Settings, updater::UpdateStatus};
    use std::path::Path;

    #[test]
    fn preferences_search_finds_typo_and_created_column_settings() {
        let update = UpdateStatus::Idle;
        for code in ["en", "zh-CN"] {
            let locale = Locale::by_code(code).expect("locale");
            let state = Settings {
                locale: crate::i18n::Language::Fixed(locale),
                ..Settings::default()
            };
            let info = PrefsContext {
                status: "ok",
                table: &[],
                update: &update,
                registered: false,
                history_enabled: true,
                launch_at_login: false,
                home: Path::new("/tmp"),
                active_exclusions: &[],
            };
            let typo_hits = search_preferences(&state, &info, "typo");
            assert!(
                typo_hits
                    .iter()
                    .any(|h| h.entry.target == SettingTarget::GeneralTypoTolerance),
                "locale {code} missing GeneralTypoTolerance for 'typo'"
            );
            let typo_zh = search_preferences(&state, &info, "拼写容错");
            assert!(
                typo_zh
                    .iter()
                    .any(|h| h.entry.target == SettingTarget::GeneralTypoTolerance),
                "locale {code} missing GeneralTypoTolerance for '拼写容错'"
            );
            let created_hits = search_preferences(&state, &info, "birthtime");
            assert!(
                created_hits
                    .iter()
                    .any(|h| h.entry.target == SettingTarget::GeneralShowCreatedColumn),
                "locale {code} missing GeneralShowCreatedColumn for 'birthtime'"
            );
            let created_zh = search_preferences(&state, &info, "创建时间");
            assert!(
                created_zh
                    .iter()
                    .any(|h| h.entry.target == SettingTarget::GeneralShowCreatedColumn),
                "locale {code} missing GeneralShowCreatedColumn for '创建时间'"
            );
        }
    }
}
