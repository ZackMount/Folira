//! Native macOS `NSMenu` key-equivalent synchronization.
//!
//! Keeps menu item shortcut glyphs natively right-aligned by `AppKit` while ensuring
//! text-editing and context-sensitive shortcuts (`⌘A`, `⌘C`, `Space`, `Enter`, `⌘⌫`, `⌘↑`)
//! are populated only while a menu is open (`menuNeedsUpdate:` / `menuWillOpen:`) and cleared
//! on `menuDidClose:` so `performKeyEquivalent:` never steals keys from text inputs or lists.

use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuDelegate, NSMenuItem};
use objc2_foundation::NSString;
use std::cell::{Cell, RefCell};

pub const MOD_CTRL: u8 = 1 << 0;
pub const MOD_ALT: u8 = 1 << 1;
pub const MOD_SHIFT: u8 = 1 << 2;
pub const MOD_CMD: u8 = 1 << 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuKeyHint {
    pub key: &'static str,
    pub mods: u8,
    pub display_only: bool,
}

thread_local! {
    static MENU_DELEGATE: RefCell<Option<Retained<MenuShortcutDelegate>>> = const { RefCell::new(None) };
    static MENU_HINTS: RefCell<Vec<Vec<Option<MenuKeyHint>>>> = const { RefCell::new(Vec::new()) };
    static SUSPENDED: Cell<bool> = const { Cell::new(false) };
    static OPEN_SUBMENU: Cell<usize> = const { Cell::new(0) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FoliraMenuShortcutDelegate"]
    struct MenuShortcutDelegate;

    unsafe impl NSObjectProtocol for MenuShortcutDelegate {}

    unsafe impl NSMenuDelegate for MenuShortcutDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            // AppKit invokes `menuNeedsUpdate:` during `performKeyEquivalent:` even while menus
            // are closed. Never arm `display_only` shortcuts here unless this submenu is actually
            // open on screen, otherwise `NSMenu` steals `⌘C`/`⌘X`/`⌘V`/`⌘A` from text inputs
            // across both the main window and auxiliary windows (e.g. Preferences).
            let addr = std::ptr::from_ref(menu) as usize;
            let is_open = OPEN_SUBMENU.with(Cell::get) == addr;
            apply_submenu_hints(menu, is_open);
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, menu: &NSMenu) {
            OPEN_SUBMENU.with(|slot| slot.set(std::ptr::from_ref(menu) as usize));
            apply_submenu_hints(menu, true);
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, menu: &NSMenu) {
            let addr = std::ptr::from_ref(menu) as usize;
            OPEN_SUBMENU.with(|slot| {
                if slot.get() == addr {
                    slot.set(0);
                }
            });
            apply_submenu_hints(menu, false);
        }
    }
);

impl MenuShortcutDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `MenuShortcutDelegate` has no ivars; standard `NSObject` `init` is valid on main thread.
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}

fn modifier_flags(mods: u8) -> NSEventModifierFlags {
    let mut flags = NSEventModifierFlags::empty();
    if mods & MOD_CTRL != 0 {
        flags.insert(NSEventModifierFlags::Control);
    }
    if mods & MOD_ALT != 0 {
        flags.insert(NSEventModifierFlags::Option);
    }
    if mods & MOD_SHIFT != 0 {
        flags.insert(NSEventModifierFlags::Shift);
    }
    if mods & MOD_CMD != 0 {
        flags.insert(NSEventModifierFlags::Command);
    }
    flags
}

fn effective_key_equivalent(
    hint: Option<MenuKeyHint>,
    show_display_only: bool,
    suspended: bool,
) -> Option<(&'static str, NSEventModifierFlags)> {
    let h = hint.filter(|_| !suspended)?;
    (!h.display_only || show_display_only).then(|| (h.key, modifier_flags(h.mods)))
}

fn apply_item_hint(
    item: &NSMenuItem,
    hint: Option<MenuKeyHint>,
    show_display_only: bool,
    suspended: bool,
) {
    if let Some((key, flags)) = effective_key_equivalent(hint, show_display_only, suspended) {
        item.setKeyEquivalent(&NSString::from_str(key));
        item.setKeyEquivalentModifierMask(flags);
    } else {
        item.setKeyEquivalent(&NSString::new());
        item.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
    }
}

fn apply_group_items(
    submenu: &NSMenu,
    items: &[Option<MenuKeyHint>],
    show_display_only: bool,
    suspended: bool,
) {
    let total = submenu.numberOfItems().max(0).cast_unsigned();
    for (idx, hint) in items.iter().take(total).enumerate() {
        let Some(item) = submenu.itemAtIndex(idx.cast_signed()) else {
            break;
        };
        apply_item_hint(&item, *hint, show_display_only, suspended);
    }
}

fn apply_submenu_hints(menu: &NSMenu, show_display_only: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(main_menu) = NSApplication::sharedApplication(mtm).mainMenu() else {
        return;
    };
    let target = std::ptr::from_ref(menu);
    let count = main_menu.numberOfItems().max(0).cast_unsigned();
    let mut group_idx = None;
    for idx in 0..count {
        if let Some(top) = main_menu.itemAtIndex(idx.cast_signed())
            && let Some(sub) = top.submenu()
            && std::ptr::from_ref(&*sub) == target
        {
            group_idx = Some(idx);
            break;
        }
    }
    let Some(group_idx) = group_idx else {
        return;
    };
    let suspended = SUSPENDED.with(Cell::get);
    MENU_HINTS.with(|hints| {
        if let Some(items) = hints.borrow().get(group_idx) {
            apply_group_items(menu, items, show_display_only, suspended);
        }
    });
}

/// Apply native `AppKit` menu shortcuts across every top-level submenu of `NSApp.mainMenu`,
/// attaching our open/close delegate so `display_only` hints appear cleanly right-aligned when
/// opened without intercepting keystrokes while menus are closed.
pub fn sync_menu_shortcuts(groups: Vec<Vec<Option<MenuKeyHint>>>, suspended: bool) {
    MENU_HINTS.with(|slot| *slot.borrow_mut() = groups);
    SUSPENDED.with(|slot| slot.set(suspended));
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(main_menu) = NSApplication::sharedApplication(mtm).mainMenu() else {
        return;
    };
    let delegate = MENU_DELEGATE.with(|slot| {
        slot.borrow_mut()
            .get_or_insert_with(|| MenuShortcutDelegate::new(mtm))
            .clone()
    });
    let open_addr = OPEN_SUBMENU.with(Cell::get);
    let top_count = main_menu.numberOfItems().max(0).cast_unsigned();
    MENU_HINTS.with(|hints| {
        for (group_idx, items) in hints.borrow().iter().take(top_count).enumerate() {
            let Some(top) = main_menu.itemAtIndex(group_idx.cast_signed()) else {
                break;
            };
            let Some(submenu) = top.submenu() else {
                continue;
            };
            submenu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            let is_open = (std::ptr::from_ref(&*submenu) as usize) == open_addr;
            apply_group_items(&submenu, items, is_open, suspended);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{MOD_ALT, MOD_CMD, MOD_CTRL, MOD_SHIFT, modifier_flags};
    use objc2_app_kit::NSEventModifierFlags;

    #[test]
    fn modifier_bitmask_maps_to_expected_appkit_flags() {
        assert_eq!(modifier_flags(0), NSEventModifierFlags::empty());
        assert_eq!(
            modifier_flags(MOD_CMD | MOD_ALT),
            NSEventModifierFlags::Command | NSEventModifierFlags::Option
        );
        assert_eq!(
            modifier_flags(MOD_CTRL | MOD_SHIFT | MOD_CMD),
            NSEventModifierFlags::Control
                | NSEventModifierFlags::Shift
                | NSEventModifierFlags::Command
        );
    }

    #[test]
    fn display_only_shortcuts_stay_disarmed_when_menu_is_closed() {
        let copy_hint = Some(super::MenuKeyHint {
            key: "c",
            mods: MOD_CMD,
            display_only: true,
        });
        let prefs_hint = Some(super::MenuKeyHint {
            key: ",",
            mods: MOD_CMD,
            display_only: false,
        });
        // Closed menu (including `performKeyEquivalent:` validation): display_only stays empty.
        assert_eq!(
            super::effective_key_equivalent(copy_hint, false, false),
            None
        );
        assert_eq!(
            super::effective_key_equivalent(prefs_hint, false, false),
            Some((",", NSEventModifierFlags::Command))
        );
        // Visually open menu (`menuWillOpen:`): display_only glyphs appear cleanly right-aligned.
        assert_eq!(
            super::effective_key_equivalent(copy_hint, true, false),
            Some(("c", NSEventModifierFlags::Command))
        );
        // Recording mode suspends every accelerator even while open.
        assert_eq!(super::effective_key_equivalent(copy_hint, true, true), None);
        assert_eq!(
            super::effective_key_equivalent(prefs_hint, true, true),
            None
        );
    }
}
