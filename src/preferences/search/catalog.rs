//! Search catalog entries for Colors, Treemap categories/extensions, and Motion settings.

use super::SearchEntry;
use crate::{
    i18n::Locale,
    preferences::{
        Page, Settings, appearance::AppearanceTab, colors::ActiveSlot, spotlight::SettingTarget,
    },
};
use ui_kit::theme::{
    Accent, HexColor, ThemeColorSlot, TreemapCategory, parse_extensions, preview_extension_tokens,
};

pub(super) fn push_colors(out: &mut Vec<SearchEntry>, state: &Settings) {
    push_accent_colors(out, state);
    push_theme_color_slots(out, state);
    push_treemap_colors(out, state);
}

fn push_accent_colors(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::Appearance;
    let sub = format!("{} · {}", s.appearance, s.appearance_colors);

    out.push(
        SearchEntry::simple(
            p,
            SettingTarget::ColorsToolbar,
            format!("{} / {}", s.export_colors, s.import_colors),
            sub.clone(),
            format!(
                "{} {} {} color preset json 导出 导入 删除 配色",
                en.export_colors, en.import_colors, s.delete_color_preset
            ),
        )
        .with_tab(AppearanceTab::Colors),
    );

    let builtin_accents = [
        (
            Accent::Monochrome,
            s.monochrome,
            en.monochrome,
            "黑白 单色 极简 monochrome",
        ),
        (
            Accent::Aurora,
            s.aurora,
            en.aurora,
            "极光 aurora cyan green",
        ),
        (Accent::Mauve, s.mauve, en.mauve, "紫罗兰 紫色 mauve purple"),
        (
            Accent::Sunset,
            s.sunset,
            en.sunset,
            "日落 粉色 橙色 sunset pink orange",
        ),
        (Accent::Ocean, s.ocean, en.ocean, "海洋 蓝色 ocean blue"),
        (Accent::Ember, s.ember, en.ember, "余烬 红色 暖色 ember red"),
    ];
    for (accent, lbl, en_lbl, extra) in builtin_accents {
        out.push(
            SearchEntry::simple(
                p,
                SettingTarget::ColorsBuiltinAccent(accent),
                lbl,
                format!("{sub} · {}", s.accent),
                format!("{en_lbl} {} accent color theme {extra}", en.accent),
            )
            .with_tab(AppearanceTab::Colors),
        );
    }

    for (idx, preset) in state.custom_colors.iter().enumerate() {
        out.push(
            SearchEntry::simple(
                p,
                SettingTarget::ColorsCustomPreset(idx),
                preset.name.clone(),
                format!("{sub} · {}", s.custom_color_presets),
                format!("custom color preset theme 自定义 配色 {}", preset.name),
            )
            .with_tab(AppearanceTab::Colors),
        );
    }
}

fn push_theme_color_slots(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::Appearance;
    let sub = format!("{} · {}", s.appearance, s.appearance_colors);
    let theme_slots = [
        (
            ThemeColorSlot::AccentPrimary,
            s.color_accent_primary,
            en.color_accent_primary,
        ),
        (
            ThemeColorSlot::AccentSecondary,
            s.color_accent_secondary,
            en.color_accent_secondary,
        ),
        (
            ThemeColorSlot::Highlight,
            s.color_search_highlight,
            en.color_search_highlight,
        ),
        (
            ThemeColorSlot::WindowBg,
            s.color_window_bg,
            en.color_window_bg,
        ),
        (
            ThemeColorSlot::SurfaceBg,
            s.color_surface_bg,
            en.color_surface_bg,
        ),
        (ThemeColorSlot::Text, s.color_text, en.color_text),
    ];
    for (slot, lbl, en_lbl) in theme_slots {
        let hex_hint = slot
            .get(&state.colors.dark)
            .or_else(|| slot.get(&state.colors.light))
            .map(HexColor::to_hex)
            .unwrap_or_default();
        out.push(
            SearchEntry::simple(
                p,
                SettingTarget::ColorsThemeSlot(slot),
                lbl,
                format!("{sub} · {}", s.custom_theme_colors),
                format!("{en_lbl} {hex_hint} color highlight yellow 颜色 高亮 背景 文字"),
            )
            .with_color_slot(ActiveSlot::Theme(slot)),
        );
    }
}

fn push_treemap_colors(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    let p = Page::Appearance;

    let tm_cats = [
        (TreemapCategory::Video, s.tm_cat_video, en.tm_cat_video),
        (TreemapCategory::Audio, s.tm_cat_audio, en.tm_cat_audio),
        (TreemapCategory::Image, s.tm_cat_image, en.tm_cat_image),
        (
            TreemapCategory::Archive,
            s.tm_cat_archive,
            en.tm_cat_archive,
        ),
        (TreemapCategory::Code, s.tm_cat_code, en.tm_cat_code),
        (
            TreemapCategory::Document,
            s.tm_cat_document,
            en.tm_cat_document,
        ),
        (
            TreemapCategory::DiskImage,
            s.tm_cat_disk_image,
            en.tm_cat_disk_image,
        ),
        (
            TreemapCategory::VirtualDisk,
            s.tm_cat_virtual_disk,
            en.tm_cat_virtual_disk,
        ),
        (
            TreemapCategory::AiModel,
            s.tm_cat_ai_model,
            en.tm_cat_ai_model,
        ),
        (
            TreemapCategory::AppBinary,
            s.tm_cat_app_binary,
            en.tm_cat_app_binary,
        ),
        (
            TreemapCategory::GamePack,
            s.tm_cat_game_pack,
            en.tm_cat_game_pack,
        ),
        (TreemapCategory::Other, s.tm_cat_other, en.tm_cat_other),
    ];
    for (cat, lbl, en_lbl) in tm_cats {
        let exts = state.colors.treemap.effective_extensions_text(cat);
        let preview = state.colors.treemap.preview_for(cat);
        out.push(
            SearchEntry::simple(
                p,
                SettingTarget::ColorsTreemapCategory(cat),
                lbl,
                format!("Treemap · {preview}"),
                format!("{en_lbl} treemap category extension {exts} 空间树图 扩展名 后缀 分类"),
            )
            .with_color_slot(ActiveSlot::Treemap(cat)),
        );
    }

    for (idx, cat) in state.colors.treemap.custom_categories.iter().enumerate() {
        let parsed = parse_extensions(&cat.extensions);
        let preview = preview_extension_tokens(&parsed, "—");
        let name = if cat.name.trim().is_empty() {
            s.tm_custom_category_prefix.to_owned()
        } else {
            cat.name.clone()
        };
        out.push(
            SearchEntry::simple(
                p,
                SettingTarget::ColorsCustomTreemapCategory(idx),
                name,
                format!("Treemap · {preview}"),
                format!(
                    "treemap custom category {} 自定义 分类 扩展名",
                    cat.extensions
                ),
            )
            .with_color_slot(ActiveSlot::CustomTreemap(idx)),
        );
    }
}

pub(super) fn push_motion(out: &mut Vec<SearchEntry>, state: &Settings) {
    push_motion_core(out, state);
    push_motion_details(out, state);
}

fn push_motion_core(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    push_motion_rows(
        out,
        s.motion,
        en.motion,
        &[
            (
                SettingTarget::MotionReduce,
                s.reduce,
                s.motion_global,
                "reduce motion accessibility 减弱 动画 动效 无障碍",
            ),
            (
                SettingTarget::MotionLoopBorder,
                s.loop_border,
                s.motion_global,
                "loop border glow 边框 流光 动画",
            ),
            (
                SettingTarget::MotionSpeed,
                s.speed,
                s.motion_global,
                "motion speed multiplier duration 动效 速度 倍率",
            ),
            (
                SettingTarget::MotionSpringStiffness,
                s.motion_spring_stiffness,
                s.motion_global,
                "spring stiffness physics 弹簧 刚度 硬度",
            ),
            (
                SettingTarget::MotionSpringBounce,
                s.motion_spring_bounce,
                s.motion_global,
                "spring bounce damping 弹簧 回弹 阻尼",
            ),
            (
                SettingTarget::MotionFadeBlurEnabled,
                s.motion_fade_blur,
                s.motion_fade_blur_section,
                "fade blur gaussian optical metal 渐变 模糊 高斯 淡入淡出",
            ),
            (
                SettingTarget::MotionFadeBlurRadius,
                s.motion_fade_blur_radius,
                s.motion_fade_blur_section,
                "blur radius sigma 模糊 半径 强度",
            ),
            (
                SettingTarget::MotionFadeBlurCurve,
                s.motion_fade_blur_curve,
                s.motion_fade_blur_section,
                "blur curve exponent 模糊 曲线",
            ),
            (
                SettingTarget::MotionFadeBlurPreview,
                s.motion_preview,
                s.motion_fade_blur_section,
                "preview blur sample 预览 示例 卡片",
            ),
            (
                SettingTarget::MotionWindows,
                s.motion_window_transitions,
                s.motion_windows_overlays,
                "window open close transition 窗口 动画 过渡",
            ),
            (
                SettingTarget::MotionOverlays,
                s.motion_overlays,
                s.motion_windows_overlays,
                "modal popup menu tooltip overlay 弹窗 菜单 浮层",
            ),
        ],
    );
}

fn push_motion_details(out: &mut Vec<SearchEntry>, state: &Settings) {
    let s = state.locale.strings();
    let en = Locale::EN.strings();
    push_motion_rows(
        out,
        s.motion,
        en.motion,
        &[
            (
                SettingTarget::MotionEnterScale,
                s.enter_scale,
                s.motion_windows_overlays,
                "enter scale zoom 缩放 入场",
            ),
            (
                SettingTarget::MotionSlideDistance,
                s.motion_slide_distance,
                s.motion_windows_overlays,
                "slide distance travel 位移 滑动 距离",
            ),
            (
                SettingTarget::MotionTooltipDelay,
                s.motion_tooltip_delay,
                s.motion_windows_overlays,
                "tooltip hover delay dwell 提示 延迟 悬停",
            ),
            (
                SettingTarget::MotionPageTransitions,
                s.motion_page_transitions,
                s.motion_pages_workspace,
                "workspace page switch transition 工作区 页面 切换",
            ),
            (
                SettingTarget::MotionPageTravel,
                s.motion_page_travel,
                s.motion_pages_workspace,
                "page travel distance slide 切换 位移",
            ),
            (
                SettingTarget::MotionReveals,
                s.motion_reveals,
                s.motion_pages_workspace,
                "reveal collapse drawer height 展开 收起 折叠",
            ),
            (
                SettingTarget::MotionSelectionGlide,
                s.motion_selection_glide,
                s.motion_lists_interactions,
                "selection glide list pill row 列表 选中 滑动",
            ),
            (
                SettingTarget::MotionSmoothScroll,
                s.motion_smooth_scroll,
                s.motion_lists_interactions,
                "smooth scroll wheel spring 平滑 滚动",
            ),
            (
                SettingTarget::MotionHoverTransitions,
                s.motion_hover_transitions,
                s.motion_lists_interactions,
                "hover transition button 悬停 过渡",
            ),
            (
                SettingTarget::MotionTreemapEnabled,
                s.motion_treemap_motion,
                s.motion_treemap_section,
                "treemap zoom drill animation 树图 缩放 动画",
            ),
            (
                SettingTarget::MotionTreemapStagger,
                s.motion_treemap_stagger,
                s.motion_treemap_section,
                "treemap stagger wave delay 树图 错峰 波浪",
            ),
        ],
    );
}

fn push_motion_rows(
    out: &mut Vec<SearchEntry>,
    section_title: &str,
    en_section: &str,
    rows: &[(SettingTarget, &str, &str, &str)],
) {
    for &(target, title, sec, extra) in rows {
        out.push(SearchEntry::simple(
            Page::Motion,
            target,
            title,
            format!("{section_title} · {sec}"),
            format!("{en_section} {extra}"),
        ));
    }
}
