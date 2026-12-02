use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};

use crate::actions::label;
use crate::app::APP_NAME;
use crate::input::routing::Shortcut;

/// Native key equivalents reach the menu before egui sees the key, so menu shortcuts are handled here.
pub struct AppMenu {
    _menu: Menu,
    new_worktree_tab: MenuItem,
    ids: MenuIds,
    events: Receiver<MenuEvent>,
}

struct MenuIds {
    new_tab: MenuId,
    new_worktree_tab: MenuId,
    toggle_tree: MenuId,
    toggle_changes: MenuId,
    toggle_servers: MenuId,
    quit: MenuId,
}

impl MenuIds {
    fn shortcut(&self, id: &MenuId) -> Option<Shortcut> {
        if *id == self.new_tab {
            Some(Shortcut::NewTab)
        } else if *id == self.new_worktree_tab {
            Some(Shortcut::NewWorktreeTab)
        } else if *id == self.toggle_tree {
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
        let new_tab = MenuItem::new(
            label(Shortcut::NewTab),
            true,
            Some(Accelerator::new(Modifiers::META, Code::KeyT)),
        );
        let new_worktree_tab = MenuItem::new(label(Shortcut::NewWorktreeTab), false, None);
        let toggle_tree = MenuItem::new(
            label(Shortcut::ToggleTree),
            true,
            Some(Accelerator::new(Modifiers::META, Code::KeyE)),
        );
        let toggle_changes = MenuItem::new(
            label(Shortcut::ToggleChanges),
            true,
            Some(Accelerator::new(
                Modifiers::META | Modifiers::SHIFT,
                Code::KeyE,
            )),
        );
        let toggle_servers = MenuItem::new(label(Shortcut::ToggleServers), true, None);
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
        let file_menu = Submenu::with_items("File", true, &[&new_tab, &new_worktree_tab])?;
        let view_menu = Submenu::with_items(
            "View",
            true,
            &[&toggle_tree, &toggle_changes, &toggle_servers],
        )?;
        let window_menu = Submenu::with_items(
            "Window",
            true,
            &[
                &PredefinedMenuItem::minimize(None),
                &PredefinedMenuItem::zoom(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::bring_all_to_front(None),
            ],
        )?;
        let menu = Menu::with_items(&[&app_menu, &file_menu, &view_menu, &window_menu])?;
        menu.init_for_nsapp();
        window_menu.set_as_windows_menu_for_nsapp();

        let (sender, events) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event| {
            let _ = sender.send(event);
            ctx.request_repaint();
        }));
        Ok(AppMenu {
            _menu: menu,
            ids: MenuIds {
                new_tab: new_tab.id().clone(),
                new_worktree_tab: new_worktree_tab.id().clone(),
                toggle_tree: toggle_tree.id().clone(),
                toggle_changes: toggle_changes.id().clone(),
                toggle_servers: toggle_servers.id().clone(),
                quit: quit.id().clone(),
            },
            new_worktree_tab,
            events,
        })
    }

    /// A worktree needs a repository, so the item follows the active tab.
    pub fn set_in_repo(&self, in_repo: bool) {
        if self.new_worktree_tab.is_enabled() != in_repo {
            self.new_worktree_tab.set_enabled(in_repo);
        }
    }

    pub fn shortcuts(&self) -> Vec<Shortcut> {
        self.events
            .try_iter()
            .filter_map(|event| self.ids.shortcut(&event.id))
            .collect()
    }
}
