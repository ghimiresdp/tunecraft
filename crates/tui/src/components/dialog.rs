//! What the dialogs share: a main control (text box or list) followed by Save
//! and Cancel buttons.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::text::Line;

use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// The text box or list.
    Input,
    Save,
    Cancel,
}

/// In Tab order.
const ORDER: [Control; 3] = [Control::Input, Control::Save, Control::Cancel];

pub struct Controls {
    /// The control that gets the keys.
    pub focus: Control,
    /// Where the controls were drawn last, for mouse clicks.
    areas: [Rect; 3],
}

impl Controls {
    pub fn new() -> Self {
        Self {
            focus: Control::Input,
            areas: [Rect::default(); 3],
        }
    }

    pub fn move_focus(&mut self, delta: isize) {
        let now = ORDER.iter().position(|c| *c == self.focus).unwrap_or(0);
        let next = (now as isize + delta).rem_euclid(ORDER.len() as isize);
        self.focus = ORDER[next as usize];
    }

    /// The control at a mouse position.
    pub fn at(&self, pos: Position) -> Option<Control> {
        let index = self.areas.iter().position(|area| area.contains(pos))?;
        Some(ORDER[index])
    }

    pub fn area(&self, control: Control) -> Rect {
        self.areas[control as usize]
    }

    /// Draw the buttons at the right of `row`, and remember where everything is.
    pub fn draw_buttons(&mut self, frame: &mut Frame, theme: &Theme, input: Rect, row: Rect) {
        let [_, save, _, cancel] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(2),
            Constraint::Length(10),
        ])
        .areas(row);
        self.areas = [input, save, cancel];
        for (label, control) in [("[ Save ]", Control::Save), ("[ Cancel ]", Control::Cancel)] {
            frame.render_widget(
                Line::from(label).style(theme.selection(self.focus == control)),
                self.area(control),
            );
        }
    }
}
