use crate::{
    commands::{Command, Group, Spec},
    i18n::Strings,
};
use anyhow::{Context, Result, ensure};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use muda::{Menu, MenuEvent, MenuId, MenuItem, Submenu, accelerator::Accelerator};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
};
use tray_icon::{TrayIcon, TrayIconBuilder};
use ui_kit::macos;

pub struct Native {
    menu: Menu,
    groups: Vec<(Group, Submenu)>,
    items: HashMap<Command, MenuItem>,
    order: Vec<(Group, Command)>,
    ids: Arc<Mutex<HashMap<MenuId, Command>>>,
    tray_ids: HashMap<MenuId, Command>,
    tray_items: HashMap<Command, MenuItem>,
    tray: TrayIcon,
    manager: GlobalHotKeyManager,
    registered: Option<HotKey>,
    suspended: bool,
    summoned_open: Arc<AtomicBool>,
    pub incoming: Receiver<Command>,
}

fn rounded_box_sdf(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let dx = (x - cx).abs() - hw + r;
    let dy = (y - cy).abs() - hh + r;
    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r
}

fn tray_icon() -> Result<tray_icon::Icon> {
    // Crisp 32x32 monochrome template silhouette echoing the Folira layered cards emblem.
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for py in 0..32 {
        for px in 0..32 {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            // Back card (tilted slightly up-left)
            let bx = (x - 13.5) * 0.94 + (y - 14.5) * 0.34;
            let by = -(x - 13.5) * 0.34 + (y - 14.5) * 0.94;
            let back = rounded_box_sdf(bx, by, 0., 0., 8.5, 9.2, 3.0);
            // Front card (shifted down-right, crisp outline with top-right page fold cutout)
            let fx = (x - 18.2) * 0.98 - (y - 17.6) * 0.16;
            let fy = (x - 18.2) * 0.16 + (y - 17.6) * 0.98;
            let front_fill = rounded_box_sdf(fx, fy, 0., 0., 8.2, 8.8, 2.8);
            let front_ring = front_fill.abs() - 1.35;
            let fold = rounded_box_sdf(fx - 4.6, fy + 5.2, 0., 0., 2.8, 2.8, 1.2);
            let back_visible = back.max(-(front_fill - 1.5));
            let d = front_ring.min(back_visible).min(fold);
            let alpha = ((0.6 - d).clamp(0., 1.) * 255.).round() as u8;
            rgba.extend([0, 0, 0, alpha]);
        }
    }
    Ok(tray_icon::Icon::from_rgba(rgba, 32, 32)?)
}

fn menu_accelerator(spec: &Spec) -> Option<Accelerator> {
    if spec.command.yields_to_text_input() {
        None
    } else {
        spec.binding.map(super::commands::Binding::accelerator)
    }
}

struct Populated {
    items: HashMap<Command, MenuItem>,
    order: Vec<(Group, Command)>,
    ids: HashMap<MenuId, Command>,
}

fn populate_groups(
    groups: &[(Group, Submenu)],
    s: &Strings,
    table: &[Spec],
    tray_ids: &HashMap<MenuId, Command>,
    suspended: bool,
) -> Result<Populated> {
    let mut items = HashMap::new();
    let mut order = Vec::with_capacity(table.len());
    let mut ids = tray_ids.clone();
    for (group, sub) in groups {
        sub.set_text(group.title(s));
        while sub.remove_at(0).is_some() {}
        for spec in table.iter().filter(|x| x.group == *group) {
            let accel = if suspended {
                None
            } else {
                menu_accelerator(spec)
            };
            let item = MenuItem::new(menu_label(spec), spec.enabled, accel);
            sub.append(&item)?;
            ids.insert(item.id().clone(), spec.command);
            items.insert(spec.command, item);
            order.push((*group, spec.command));
        }
    }
    Ok(Populated { items, order, ids })
}

impl Native {
    pub fn new(ctx: &egui::Context, s: &Strings, table: &[Spec]) -> Result<Self> {
        let menu = Menu::new();
        let mut groups = vec![];
        for group in Group::ALL {
            let sub = Submenu::new(group.title(s), true);
            menu.append(&sub)?;
            groups.push((group, sub));
        }
        let tray_menu = Menu::new();
        let mut tray_items = HashMap::new();
        let mut tray_ids = HashMap::new();
        for command in [
            Command::Summon,
            Command::Deep,
            Command::Preferences,
            Command::Quit,
        ] {
            let label = table
                .iter()
                .find(|spec| spec.command == command)
                .map_or("", |spec| spec.label.as_str());
            let item = MenuItem::new(label, true, None);
            tray_menu.append(&item)?;
            tray_ids.insert(item.id().clone(), command);
            tray_items.insert(command, item);
        }
        let populated = populate_groups(&groups, s, table, &tray_ids, false)?;
        let ids = Arc::new(Mutex::new(populated.ids));
        let tray = TrayIconBuilder::new()
            .with_icon(tray_icon()?)
            .with_icon_as_template(true)
            .with_tooltip("Folira")
            .with_menu(Box::new(tray_menu))
            .build()?;
        let manager = GlobalHotKeyManager::new()?;
        let (tx, incoming) = mpsc::channel();
        let summoned_open = Arc::new(AtomicBool::new(false));
        let repaint = ctx.clone();
        let handler_ids = Arc::clone(&ids);
        let menu_summoned = Arc::clone(&summoned_open);
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let command = handler_ids
                .lock()
                .expect("menu ids")
                .get(event.id())
                .copied();
            if let Some(command) = command {
                if command == Command::Summon {
                    if macos::summon(crate::NAME) {
                        menu_summoned.store(true, Ordering::Release);
                    }
                } else {
                    if command == Command::Deep {
                        macos::summon_open(crate::NAME);
                    } else if !matches!(command, Command::Quit | Command::Hide) {
                        macos::reveal_if_hidden();
                    }
                    if tx.send(command).is_err() {
                        eprintln!("menu receiver closed");
                    }
                }
                repaint.request_repaint_of(egui::ViewportId::ROOT);
            }
        }));
        // Carbon delivers the hot key on the application event loop. Toggle the window
        // synchronously on the main thread for instant summon/dismiss with zero frame lag.
        let repaint = ctx.clone();
        let hotkey_summoned = Arc::clone(&summoned_open);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                if macos::summon(crate::NAME) {
                    hotkey_summoned.store(true, Ordering::Release);
                }
                repaint.request_repaint_of(egui::ViewportId::ROOT);
            }
        }));
        menu.init_for_nsapp();
        Ok(Self {
            menu,
            groups,
            items: populated.items,
            order: populated.order,
            ids,
            tray_ids,
            tray_items,
            tray,
            manager,
            registered: None,
            suspended: false,
            summoned_open,
            incoming,
        })
    }

    pub fn take_summoned(&self) -> bool {
        self.summoned_open.swap(false, Ordering::AcqRel)
    }

    pub fn sync(&mut self, s: &Strings, table: &[Spec]) -> Result<()> {
        let expected: Vec<_> = Group::ALL
            .iter()
            .flat_map(|g| {
                table
                    .iter()
                    .filter(move |spec| spec.group == *g)
                    .map(move |spec| (*g, spec.command))
            })
            .collect();
        if self.order == expected {
            for (group, sub) in &self.groups {
                sub.set_text(group.title(s));
            }
            for spec in table {
                if let Some(item) = self.items.get(&spec.command) {
                    item.set_text(menu_label(spec));
                    item.set_enabled(spec.enabled);
                    let accel = if self.suspended {
                        None
                    } else {
                        menu_accelerator(spec)
                    };
                    item.set_accelerator(accel)?;
                }
            }
        } else {
            let populated =
                populate_groups(&self.groups, s, table, &self.tray_ids, self.suspended)?;
            self.items = populated.items;
            self.order = populated.order;
            *self.ids.lock().expect("menu ids") = populated.ids;
        }
        for spec in table {
            if let Some(tray) = self.tray_items.get(&spec.command) {
                tray.set_text(&spec.label);
            }
        }
        Ok(())
    }

    pub fn indicate_capture(&self, active: bool) {
        self.tray.set_title(active.then_some("I/O"));
    }

    pub fn registered(&self) -> bool {
        self.registered.is_some()
    }

    /// Temporarily pause all macOS menu accelerators and Carbon global hotkeys while
    /// recording a new shortcut so keystrokes flow directly to the recorder UI.
    pub fn set_shortcuts_suspended(&mut self, suspend: bool, table: &[Spec]) -> Result<()> {
        if self.suspended == suspend {
            return Ok(());
        }
        self.suspended = suspend;
        if suspend {
            for item in self.items.values() {
                item.set_accelerator(None)?;
            }
            if let Some(key) = self.registered {
                self.manager
                    .unregister(key)
                    .context("Suspend global shortcut")?;
            }
        } else {
            for spec in table {
                if let Some(item) = self.items.get(&spec.command) {
                    item.set_accelerator(menu_accelerator(spec))?;
                }
            }
            if let Some(key) = self.registered
                && let Err(error) = self.manager.register(key)
            {
                self.registered = None;
                return Err(anyhow::Error::from(error).context("Resume global shortcut"));
            }
        }
        Ok(())
    }

    pub fn bind(&mut self, text: &str, table: &[Spec], s: &Strings) -> Result<()> {
        let key = shortcut(text, table, s)?;
        if self.registered == Some(key) {
            return Ok(());
        }
        if self.suspended {
            self.registered = Some(key);
            return Ok(());
        }
        self.manager
            .register(key)
            .with_context(|| format!("RegisterEventHotKey ({text})"))?;
        if let Some(old) = self.registered
            && let Err(error) = self.manager.unregister(old)
        {
            self.manager.unregister(key)?;
            return Err(error.into());
        }
        self.registered = Some(key);
        Ok(())
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        if !self.suspended
            && let Some(key) = self.registered
            && let Err(error) = self.manager.unregister(key)
        {
            eprintln!("UnregisterEventHotKey: {error}");
        }
        self.menu.remove_for_nsapp();
    }
}

pub fn shortcut_hotkey(text: &str) -> Option<HotKey> {
    text.parse().ok()
}

fn shortcut(text: &str, table: &[Spec], s: &Strings) -> Result<HotKey> {
    use global_hotkey::hotkey::Code;
    let key: HotKey = text.parse()?;
    // Media shortcuts use an event tap instead of Carbon in global-hotkey.
    ensure!(
        !matches!(
            key.key,
            Code::MediaPlayPause
                | Code::MediaTrackNext
                | Code::MediaTrackPrevious
                | Code::MediaFastForward
                | Code::MediaRewind
        ),
        s.media_key
    );
    ensure!(!key.mods.is_empty(), s.modifier_required);
    ensure!(
        !table
            .iter()
            .filter_map(|s| s.binding)
            .any(|b| b.accelerator().matches(key.mods, key.key)),
        s.conflict
    );
    Ok(key)
}

fn menu_label(spec: &Spec) -> String {
    if spec.command.file() && spec.binding.is_some() {
        format!("{}    {}", spec.label, spec.hint(""))
    } else {
        spec.label.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    #[test]
    fn reject_bare_keys_and_local_collisions_before_carbon() {
        let s = crate::i18n::Locale::EN;
        let table =
            crate::commands::table(s, &crate::commands::defaults(), &BTreeMap::new(), false);
        let parse = |text: &str| super::shortcut(text, &table, s.strings());
        assert!(parse(crate::commands::DEFAULT_HOTKEY).is_ok());
        assert!(parse("Ctrl+Shift+F").is_ok());
        assert!(parse("Space").is_err());
        assert!(parse("Super+R").is_err());
        assert!(parse("invalid+").is_err());
    }
}
