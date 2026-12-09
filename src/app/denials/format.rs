use crate::{
    browser::{date, grouped},
    i18n::Strings,
};
use fs_macos::denials::{DenialLedger, DenialReason, DenialSource, DeniedEntry, MissingPermission};
use std::path::Path;
use ui_kit::theme::Tone;

/// Maximum number of denied paths previewed in the Volumes hover tooltip before `...`.
pub const HOVER_PREVIEW_LIMIT: usize = 6;

#[must_use]
pub(crate) fn permission_label(perm: MissingPermission, s: &Strings) -> &'static str {
    match perm {
        MissingPermission::FullDiskAccess => s.denied_perm_fda,
        MissingPermission::FilesAndFolders => s.denied_perm_files_folders,
        MissingPermission::MediaLibrary => s.denied_perm_media,
        MissingPermission::RemovableVolumes => s.denied_perm_removable,
        MissingPermission::SystemProtected => s.denied_perm_sip,
        MissingPermission::AdministratorRoot => s.denied_perm_root,
        MissingPermission::OtherUserAccess => s.denied_perm_other_user,
        MissingPermission::OwnerReadPermission => s.denied_perm_owner,
    }
}

#[must_use]
pub(crate) fn permission_tone(perm: MissingPermission) -> Tone {
    if perm.is_grantable() {
        Tone::Warning
    } else {
        Tone::Neutral
    }
}

#[must_use]
pub(crate) fn reason_description(reason: DenialReason, s: &Strings) -> &'static str {
    match reason {
        DenialReason::TccFullDiskAccess => s.denied_why_tcc_fda,
        DenialReason::TccProtectedFolder => s.denied_why_tcc_folder,
        DenialReason::TccMediaLibrary => s.denied_why_tcc_media,
        DenialReason::TccRemovableVolume => s.denied_why_tcc_removable,
        DenialReason::SystemIntegrityOrDataVault => s.denied_why_sip,
        DenialReason::RootOrDaemonOnly => s.denied_why_root,
        DenialReason::OtherUserAccount => s.denied_why_other_user,
        DenialReason::RestrictedPermissions => s.denied_why_owner_perm,
        DenialReason::AccessDeniedOther => s.denied_why_other,
    }
}

#[must_use]
pub(crate) fn permission_requirement(perm: MissingPermission, s: &Strings) -> &'static str {
    match perm {
        MissingPermission::FullDiskAccess => s.denied_req_fda,
        MissingPermission::FilesAndFolders => s.denied_req_files_folders,
        MissingPermission::MediaLibrary => s.denied_req_media,
        MissingPermission::RemovableVolumes => s.denied_req_removable,
        MissingPermission::SystemProtected => s.denied_req_sip,
        MissingPermission::AdministratorRoot => s.denied_req_root,
        MissingPermission::OtherUserAccess => s.denied_req_other_user,
        MissingPermission::OwnerReadPermission => s.denied_req_owner,
    }
}

#[must_use]
pub(crate) fn source_label(source: DenialSource, s: &Strings) -> &'static str {
    match source {
        DenialSource::Scan => s.denied_src_scan,
        DenialSource::Journal => s.denied_src_journal,
        DenialSource::Repair => s.denied_src_repair,
    }
}

/// Abbreviate long paths from the middle so both root context and the leaf component stay legible.
#[must_use]
pub(crate) fn compact_path(path: &Path, max_chars: usize) -> String {
    let raw = path.display().to_string();
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() <= max_chars || max_chars < 10 {
        return raw;
    }
    let keep_head = (max_chars - 1) / 3;
    let keep_tail = max_chars - 1 - keep_head;
    let mut out = String::with_capacity(raw.len());
    for &ch in &chars[..keep_head] {
        out.push(ch);
    }
    out.push('…');
    for &ch in &chars[chars.len() - keep_tail..] {
        out.push(ch);
    }
    out
}

/// Build the structured hover tooltip card for the Volumes panel `Denied events` badge button.
#[must_use]
pub(crate) fn hover_card(
    ledger: &DenialLedger,
    s: &Strings,
) -> (String, Option<String>, Vec<(String, String)>) {
    let title = format!(
        "{} · {}",
        s.denied_events,
        grouped(ledger.total_events() as usize)
    );
    let summary = s
        .denied_summary_tpl
        .replace("{paths}", &grouped(ledger.unique_count()))
        .replace("{events}", &grouped(ledger.total_events() as usize));
    let subtitle = Some(format!("{summary} · {}", s.denied_click_details));

    let (preview, remaining) = ledger.preview(HOVER_PREVIEW_LIMIT);
    let mut rows = Vec::with_capacity(preview.len() + usize::from(remaining > 0));
    for entry in preview {
        rows.push((
            compact_path(&entry.path, 34),
            permission_label(entry.missing, s).to_owned(),
        ));
    }
    if remaining > 0 {
        rows.push((
            "...".to_owned(),
            s.denied_more_tpl.replace("{count}", &grouped(remaining)),
        ));
    }
    (title, subtitle, rows)
}

#[must_use]
pub(crate) fn format_technical_meta(entry: &DeniedEntry, s: &Strings) -> String {
    let mut parts = Vec::with_capacity(6);
    parts.push(source_label(entry.source, s).to_owned());
    if let Some(code) = entry.errno_code() {
        if let Some(raw) = entry.errno {
            parts.push(format!("{code} ({raw})"));
        } else {
            parts.push(code.to_owned());
        }
    }
    if let Some(uid) = entry.owner_uid {
        if let Some(mode) = entry.mode {
            parts.push(format!("uid {uid} · {mode:04o}"));
        } else {
            parts.push(format!("uid {uid}"));
        }
    } else if let Some(mode) = entry.mode {
        parts.push(format!("{mode:04o}"));
    }
    if entry.sip_restricted {
        parts.push(s.denied_sip_flag.to_owned());
    }
    parts.push(
        s.denied_occurrences_tpl
            .replace("{count}", &grouped(entry.occurrences as usize)),
    );
    if entry.last_seen_us > 0 {
        parts.push(date(entry.last_seen_us / 1_000_000));
    }
    parts.join(" · ")
}

#[must_use]
pub(crate) fn format_report(entries: &[&DeniedEntry], s: &Strings) -> String {
    let mut lines = Vec::with_capacity(entries.len());
    for entry in entries {
        let code = entry.errno_code().unwrap_or("DENIED");
        lines.push(format!(
            "{} | {} | {} | {} | {}",
            entry.path.display(),
            code,
            permission_label(entry.missing, s),
            reason_description(entry.reason, s),
            s.denied_occurrences_tpl
                .replace("{count}", &entry.occurrences.to_string()),
        ));
    }
    lines.join("\n")
}
