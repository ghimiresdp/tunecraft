//! What keys and mouse clicks do.

use std::time::Instant;

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Position;
use tunecraft_core::{ctx::Ctx, modules::Registry};

use super::{Action, App, Focus};
use crate::DOUBLE_CLICK;
use crate::components::dialog::Control;

impl App {
    pub(super) fn on_key(&mut self, key: KeyEvent, ctx: &Ctx, registry: &Registry) -> Action {
        self.message = None;
        if let Some(picker) = &mut self.picker {
            let outcome = picker.on_key(key);
            self.after_picker(outcome);
            return Action::Continue;
        }
        if self.editor.is_some() {
            return self.on_editor_key(key, ctx, registry);
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return Action::Quit,
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                self.focus = match self.focus {
                    Focus::Modules => Focus::Settings,
                    Focus::Settings => Focus::Modules,
                }
            }
            KeyCode::Char('t') => self.pick_theme(),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Enter => match self.focus {
                Focus::Modules => self.focus = Focus::Settings,
                Focus::Settings => self.start_edit(ctx),
            },
            _ => {}
        }
        Action::Continue
    }

    fn on_editor_key(&mut self, key: KeyEvent, ctx: &Ctx, registry: &Registry) -> Action {
        let Some(editor) = &mut self.editor else {
            return Action::Continue;
        };
        match (key.code, editor.controls.focus) {
            (KeyCode::Esc, _) => self.editor = None,
            (KeyCode::Tab | KeyCode::Down, _) => editor.controls.move_focus(1),
            (KeyCode::BackTab | KeyCode::Up, _) => editor.controls.move_focus(-1),
            (KeyCode::Left | KeyCode::Right, Control::Save) => {
                editor.controls.focus = Control::Cancel
            }
            (KeyCode::Left | KeyCode::Right, Control::Cancel) => {
                editor.controls.focus = Control::Save
            }
            (KeyCode::Enter, Control::Input) if editor.untouched => self.editor = None,
            (KeyCode::Enter, Control::Input)
            | (KeyCode::Enter | KeyCode::Char(' '), Control::Save) => {
                return self.save(ctx, registry);
            }
            (KeyCode::Enter | KeyCode::Char(' '), Control::Cancel) => self.editor = None,
            (KeyCode::Backspace, Control::Input) => {
                editor.input.pop();
                editor.untouched = false;
                editor.error = None;
            }
            (KeyCode::Char(c), Control::Input)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if editor.untouched {
                    editor.input.clear();
                }
                editor.input.push(c);
                editor.untouched = false;
                editor.error = None;
            }
            _ => {}
        }
        Action::Continue
    }

    pub(super) fn on_mouse(&mut self, mouse: MouseEvent, ctx: &Ctx, registry: &Registry) -> Action {
        let pos = Position::new(mouse.column, mouse.row);
        // Dialogs are modal: clicks outside their controls do nothing.
        if let Some(picker) = &mut self.picker {
            let outcome = picker.on_mouse(mouse);
            self.after_picker(outcome);
            return Action::Continue;
        }
        if let Some(editor) = &mut self.editor {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && let Some(control) = editor.controls.at(pos)
            {
                editor.controls.focus = control;
                match control {
                    Control::Input => {}
                    Control::Save => return self.save(ctx, registry),
                    Control::Cancel => self.editor = None,
                }
            }
            return Action::Continue;
        }
        if self.theme_button.contains(pos) {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.message = None;
                self.pick_theme();
            }
            return Action::Continue;
        }
        let pane = if self.modules_area.contains(pos) {
            Focus::Modules
        } else if self.settings_area.contains(pos) {
            Focus::Settings
        } else {
            return Action::Continue;
        };
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.focus = pane;
                let previous = self.last_click.take();
                if let Some(index) = self.row_at(pane, pos.y) {
                    self.select(pane, index);
                    if pane == Focus::Settings {
                        let now = Instant::now();
                        if previous.is_some_and(|(at, row)| {
                            row == index && now.duration_since(at) <= DOUBLE_CLICK
                        }) {
                            self.message = None;
                            self.start_edit(ctx);
                        } else {
                            self.last_click = Some((now, index));
                        }
                    }
                }
            }
            MouseEventKind::ScrollDown => self.scroll(pane, 1),
            MouseEventKind::ScrollUp => self.scroll(pane, -1),
            _ => {}
        }
        Action::Continue
    }

    /// The list or table row drawn at screen row `y`, if any.
    fn row_at(&self, pane: Focus, y: u16) -> Option<usize> {
        let (area, offset, first_row) = match pane {
            // Below the top border.
            Focus::Modules => (self.modules_area, self.module_list.offset(), 1),
            // Below the top border and the header row.
            Focus::Settings => (self.settings_area, self.settings_table.offset(), 2),
        };
        if y >= area.bottom().saturating_sub(1) {
            return None; // Bottom border.
        }
        let row = y.checked_sub(area.y + first_row)?;
        let index = offset + usize::from(row);
        (index < self.len(pane)).then_some(index)
    }
}
