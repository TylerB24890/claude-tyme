use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

use crate::app::APP_NAME;
use crate::input::routing::Shortcut;

/// Native key equivalents reach the menu before egui sees the key, so menu shortcuts are handled here.
pub struct AppMenu {
    _menu: Menu,
    toggle_tree: MenuItem,
    quit: MenuItem,
    events: Receiver<MenuEvent>,
}

impl AppMenu {
    pub fn install(ctx: &egui::Context) -> muda::Result<AppMenu> {
        let toggle_tree = MenuItem::new(
            "Toggle File Explorer",
            true,
            Some(Accelerator::new(Modifiers::META, Code::KeyE)),
        );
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
        let view_menu = Submenu::with_items("View", true, &[&toggle_tree])?;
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
            toggle_tree,
            quit,
            events,
        })
    }

    pub fn shortcuts(&self) -> Vec<Shortcut> {
        self.events
            .try_iter()
            .filter_map(|event| {
                if event.id == *self.toggle_tree.id() {
                    Some(Shortcut::ToggleTree)
                } else if event.id == *self.quit.id() {
                    Some(Shortcut::Quit)
                } else {
                    None
                }
            })
            .collect()
    }
}
