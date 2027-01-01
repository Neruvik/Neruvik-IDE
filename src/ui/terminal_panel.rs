//! The header of the terminal: its two ways to run commands as tabs, and what can be done with
//! the screen.

use crate::button::{ActionButton, IconButton};
use crate::menu::{self, Item};
use crate::tabs::{Tab, TabStrip};
use crate::tool_windows::Panel;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Dock, Ui, fixes};

/// Below this width the button that asks the agent is an icon.
const NARROW: f32 = 460.0;

/// What the menu and the header of the terminal do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Does {
    Copy,
    Clear,
    New,
    Fix,
}

/// What the entries of the menu can be used for now.
#[derive(Clone, Copy)]
struct Can {
    /// The shell is in front, not the single commands.
    shell: bool,
    copy: bool,
    clear: bool,
}

/// The terminal's own entries, above those that arrange the panel.
fn entries(ui: &mut Ui, can: Can) -> Option<Does> {
    let copy = if can.shell {
        t!("dock.terminal.copy_screen")
    } else {
        t!("dock.terminal.copy_output")
    };
    let mut picked = None;
    let mut entry = |ui: &mut Ui, enabled: bool, item: Item, does: Does| {
        if ui.add_enabled(enabled, item).clicked() {
            picked = Some(does);
            ui.close();
        }
    };
    entry(
        ui,
        can.copy,
        Item::new(copy).icon(MenuIcon::Copy),
        Does::Copy,
    );
    let clear = Item::new(t!("dock.terminal.clear")).icon(MenuIcon::Trash);
    entry(ui, can.clear, clear, Does::Clear);
    if can.shell {
        let new = Item::new(t!("dock.terminal.new_shell")).icon(MenuIcon::Plus);
        entry(ui, true, new, Does::New);
    }
    menu::separator(ui);
    picked
}

impl App {
    /// From the right: hide, the menu, at the bottom maximize, and the agent for what the shell
    /// shows.
    pub(super) fn terminal_buttons(&mut self, ui: &mut Ui) {
        let narrow = ui.available_width() < NARROW;
        let shell = self.shell.interactive;
        let can = if shell {
            let there = self.shell.terminal.is_some();
            Can {
                shell,
                copy: there,
                clear: self
                    .shell
                    .terminal
                    .as_mut()
                    .is_some_and(crate::pty::Terminal::alive),
            }
        } else {
            let written = !self.execution.terminal.log().is_empty();
            Can {
                shell,
                copy: written,
                clear: written && !self.execution.terminal.is_active(),
            }
        };
        let panel = Panel::Dock(Dock::Terminal);
        let mut does = None;
        self.panel_buttons_with(ui, panel, &t!("dock.hide_tooltip"), |ui| {
            does = entries(ui, can);
        });
        self.maximize_at_bottom(ui, panel);
        if shell && can.copy {
            let idle = self.agent_job.is_none();
            let label = t!("dock.fix_with_agent");
            let response = if narrow {
                ui.add_enabled(idle, IconButton::new(MenuIcon::Agent, label))
            } else {
                let fix = ActionButton::quiet(label).icon(MenuIcon::Agent).toolbar();
                ui.add_enabled(idle, fix)
                    .on_hover_text(t!("dock.terminal.fix_tooltip"))
            };
            if response.clicked() {
                does = Some(Does::Fix);
            }
        }
        if let Some(does) = does {
            self.terminal_does(ui, does);
        }
    }

    fn terminal_does(&mut self, ui: &Ui, does: Does) {
        let screen = self
            .shell
            .terminal
            .as_ref()
            .map(crate::pty::Terminal::contents);
        match does {
            Does::Copy if self.shell.interactive => {
                ui.ctx().copy_text(screen.unwrap_or_default());
            }
            Does::Copy => ui.ctx().copy_text(self.execution.terminal.log().to_owned()),
            Does::Clear if self.shell.interactive => {
                if let Some(shell) = &mut self.shell.terminal {
                    shell.write(CLEAR);
                }
                self.shell.focus = true;
            }
            Does::Clear => self.execution.terminal.clear(),
            Does::New => {
                self.shell.terminal = None;
                self.shell.error = None;
                self.shell.focus = true;
            }
            Does::Fix => {
                if let Some(screen) = screen {
                    self.fix_error(&fixes::Source::Shell, &screen, ui.ctx());
                }
            }
        }
    }

    /// The interactive shell or single commands, as the tabs of the panel. Gives the selected one.
    pub(super) fn terminal_tabs(&mut self, ui: &mut Ui) -> egui::Id {
        let tabs = [
            Tab::new(true, t!("dock.terminal.shell")).hint(t!("dock.terminal.shell_tooltip")),
            Tab::new(false, t!("dock.terminal.commands"))
                .hint(t!("dock.terminal.commands_tooltip")),
        ];
        let strip =
            TabStrip::new(t!("dock.terminal.mode"), tabs).show(ui, &mut self.shell.interactive);
        // The arrows move between the tabs, and the shell would keep the next ones.
        let clicked = ui.input(|input| input.pointer.any_click());
        if strip.pressed && clicked {
            self.shell.focus = self.shell.interactive;
        }
        strip.selected
    }
}

/// What Ctrl+L sends: a shell clears its screen, and a program draws it again.
const CLEAR: &[u8] = b"\x0c";
