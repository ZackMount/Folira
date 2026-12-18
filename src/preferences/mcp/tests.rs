use super::{Configuration, Draft, Permissions, PrefsNav, Settings};
use crate::{
    i18n::{Language, Locale},
    mcp::{Connection, DesktopAccess},
};
use ui_kit::tokens::{self, Look, Palette};

#[test]
fn grants_are_explicit_and_copy_never_saves_the_secret() -> anyhow::Result<()> {
    let mut draft = Draft::default();
    assert!(draft.form.permissions().is_none());
    let mut settings = Settings::default();
    assert!(!settings.mcp.enabled);
    draft.form.all = true;
    assert_eq!(draft.form.permissions(), Some(Permissions::default()));
    draft.form.rights.desktop.save = true;
    assert!(!draft.form.permissions().unwrap().desktop.save);
    draft.form.rights.desktop.library = true;
    let (grant, config) =
        Connection::issue(draft.form.permissions().unwrap(), Configuration::Json)?;
    let token = serde_json::from_str::<serde_json::Value>(&config)?["mcpServers"]["folira"]["env"]
        ["FOLIRA_MCP_TOKEN"]
        .clone();
    settings.mcp.connections.push(grant);
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("preferences.json");
    settings.save(&path)?;
    assert!(!std::fs::read_to_string(&path)?.contains(token.as_str().unwrap()));
    assert_eq!(Settings::load(&path)?.mcp, settings.mcp);
    Ok(())
}

#[test]
fn scoped_and_full_mcp_pages_fit_each_locale() -> anyhow::Result<()> {
    let ctx = egui::Context::default();
    let look = Look {
        reduce_motion: true,
        ..Default::default()
    };
    tokens::apply(&ctx, look, Palette::new(false, look.accent));
    for &locale in Locale::ALL {
        let mut settings = Settings {
            locale: Language::Fixed(locale),
            look,
            ..Settings::default()
        };
        settings.mcp.enabled = true;
        let mut draft = Draft {
            composing: true,
            form: super::Form {
                all: true,
                expanded: true,
                rights: Permissions {
                    folder: None,
                    content: true,
                    events: true,
                    desktop: DesktopAccess {
                        library: true,
                        show: true,
                        save: true,
                    },
                },
                ..super::Form::default()
            },
            ..Draft::default()
        };
        settings
            .mcp
            .connections
            .push(Connection::issue(draft.form.permissions().unwrap(), Configuration::Json)?.0);
        for width in [372., 520.] {
            for all in [true, false] {
                draft.form.all = all;
                let mut nav = PrefsNav::default();
                let mut edits = vec![];
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 900.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let area =
                                ui.scope(|ui| draft.show(ui, &settings, &mut nav, &mut edits));
                            assert!(
                                area.response.rect.width() <= width,
                                "MCP page overflow {} {:?}",
                                locale.code(),
                                area.response.rect
                            );
                            for r in nav.slot_rects() {
                                assert!(
                                    ui.clip_rect()
                                        .contains_rect(r.expand(tokens::FOCUS_RING_BLEED)),
                                    "MCP keyboard focus clipped for {} {r:?}",
                                    locale.code()
                                );
                            }
                        });
                    },
                );
                assert_ne!(out.shapes.len(), 0);
                assert_eq!(edits.len(), 0);
            }
        }
    }
    Ok(())
}

mod interactions;
