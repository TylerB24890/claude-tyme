use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};

use crate::app::APP_NAME;
use crate::input::routing::Shortcut;

/// Native key equivalents reach the menu before egui sees the key, so menu shortcuts are handled here.
pub struct AppMenu {
    _menu: Menu,
    ids: MenuIds,
    events: Receiver<MenuEvent>,
}

struct MenuIds {
    toggle_tree: MenuId,
    toggle_changes: MenuId,
    toggle_servers: MenuId,
    quit: MenuId,
}

impl MenuIds {
    fn shortcut(&self, id: &MenuId) -> Option<Shortcut> {
        if *id == self.toggle_tree {
            Some(Shortcut::ToggleTree)
        } else if *id == self.toggle_changes {
            Some(Shortcut::ToggleChanges)
        } else if *id == self.toggle_servers {
            Some(Shortcut::ToggleServers)
        } else if *id == self.quit {
            Some(Shortcut::Quit)
        } else {
            None
        }
    }
}

impl AppMenu {
    pub fn install(ctx: &egui::Context) -> muda::Result<AppMenu> {
        let toggle_tree = MenuItem::new(
            "Toggle File Explorer",
            true,
            Some(Accelerator::new(Modifiers::META, Code::KeyE)),
        );
        let toggle_changes = MenuItem::new(
            "Toggle Changed Files",
            true,
            Some(Accelerator::new(
                Modifiers::META | Modifiers::SHIFT,
                Code::KeyE,
            )),
        );
        let toggle_servers = MenuItem::new("Language Servers", true, None);
        let quit = MenuItem::new(
            format!("Quit {APP_NAME}"),
            true,
            Some(Accelerator::new(Modifiers::META, Code::KeyQ)),
        );
        let app_menu = Submenu::with_items(
            APP_NAME,
            true,
            &[
                &PredefinedMenuItem::about(None, None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &quit,
            ],
        )?;
        let view_menu = Submenu::with_items(
            "View",
            true,
            &[&toggle_tree, &toggle_changes, &toggle_servers],
        )?;
        let menu = Menu::with_items(&[&app_menu, &view_menu])?;
        menu.init_for_nsapp();

        let (sender, events) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event| {
            let _ = sender.send(event);
            ctx.request_repaint();
        }));
        Ok(AppMenu {
            _menu: menu,
            ids: MenuIds {
                toggle_tree: toggle_tree.id().clone(),
                toggle_changes: toggle_changes.id().clone(),
                toggle_servers: toggle_servers.id().clone(),
                quit: quit.id().clone(),
            },
            events,
        })
    }

    pub fn shortcuts(&self) -> Vec<Shortcut> {
        self.events
            .try_iter()
            .filter_map(|event| self.ids.shortcut(&event.id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_clicks_map_to_their_shortcuts() {
        let ids = MenuIds {
            toggle_tree: MenuId::new("tree"),
            toggle_changes: MenuId::new("changes"),
            toggle_servers: MenuId::new("servers"),
            quit: MenuId::new("quit"),
        };
        assert_eq!(
            ids.shortcut(&MenuId::new("servers")),
            Some(Shortcut::ToggleServers)
        );
        assert_eq!(
            ids.shortcut(&MenuId::new("tree")),
            Some(Shortcut::ToggleTree)
        );
        assert_eq!(
            ids.shortcut(&MenuId::new("changes")),
            Some(Shortcut::ToggleChanges)
        );
        assert_eq!(ids.shortcut(&MenuId::new("quit")), Some(Shortcut::Quit));
        assert_eq!(ids.shortcut(&MenuId::new("about")), None);
    }
}
