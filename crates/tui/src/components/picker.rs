//! The dialog that picks the theme, previewing each one on the whole screen.

use std::path::PathBuf;
use std::time::Instant;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::text::Line;
use ratatui::widgets::{Clear, List, ListState, Paragraph, Wrap};

use crate::DOUBLE_CLICK;
use crate::components::dialog::{Control, Controls};
use crate::theme::{self, Config, Theme};

const WIDTH: u16 = 46;
/// The themes, two hint lines, the buttons and the borders.
const HEIGHT: u16 = Theme::COUNT as u16 + 5;

pub struct Picker {
    /// The theme on screen: the preview, or the one from before the dialog.
    pub theme: Theme,
    before: Theme,
    config: Config,
    path: PathBuf,
    list: ListState,
    controls: Controls,
    last_click: Option<(Instant, usize)>,
    error: Option<String>,
}

pub enum Outcome {
    Open,
    /// Closed, with the theme to go on with and what to tell the user.
    Closed(Theme, Option<String>),
}

impl Picker {
    /// Fails if the config file cannot be read, as it could not be updated.
    pub fn open(current: Theme, path: Option<PathBuf>) -> Result<Self, String> {
        let path = path.ok_or("Cannot change the theme: no home folder to save it in")?;
        let config = Config::load(&path).map_err(|e| format!("Cannot change the theme: {e:#}"))?;
        let selected = Theme::names().iter().position(|n| *n == current.name);
        Ok(Self {
            theme: current,
            before: current,
            config,
            path,
            list: ListState::default().with_selected(selected),
            controls: Controls::new(),
            last_click: None,
            error: None,
        })
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Outcome {
        match (key.code, self.controls.focus) {
            (KeyCode::Esc, _) => return self.cancel(),
            (KeyCode::Down | KeyCode::Char('j'), Control::Input) => self.step(1),
            (KeyCode::Up | KeyCode::Char('k'), Control::Input) => self.step(-1),
            (KeyCode::Tab | KeyCode::Down, _) => self.controls.move_focus(1),
            (KeyCode::BackTab | KeyCode::Up, _) => self.controls.move_focus(-1),
            (KeyCode::Left | KeyCode::Right, Control::Save) => {
                self.controls.focus = Control::Cancel;
            }
            (KeyCode::Left | KeyCode::Right, Control::Cancel) => {
                self.controls.focus = Control::Save;
            }
            (KeyCode::Enter, Control::Input)
            | (KeyCode::Enter | KeyCode::Char(' '), Control::Save) => return self.save(),
            (KeyCode::Enter | KeyCode::Char(' '), Control::Cancel) => return self.cancel(),
            _ => {}
        }
        Outcome::Open
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Outcome {
        let pos = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollDown => self.step(1),
            MouseEventKind::ScrollUp => self.step(-1),
            MouseEventKind::Down(MouseButton::Left) => {
                let previous = self.last_click.take();
                let Some(control) = self.controls.at(pos) else {
                    return Outcome::Open;
                };
                self.controls.focus = control;
                match control {
                    Control::Save => return self.save(),
                    Control::Cancel => return self.cancel(),
                    Control::Input => {
                        let row = pos.y - self.controls.area(Control::Input).y;
                        let index = self.list.offset() + usize::from(row);
                        if index >= Theme::COUNT {
                            return Outcome::Open;
                        }
                        self.select(index);
                        let now = Instant::now();
                        if previous.is_some_and(|(at, row)| {
                            row == index && now.duration_since(at) <= DOUBLE_CLICK
                        }) {
                            return self.save();
                        }
                        self.last_click = Some((now, index));
                    }
                }
            }
            _ => {}
        }
        Outcome::Open
    }

    fn step(&mut self, delta: isize) {
        let now = self.list.selected().unwrap_or(0) as isize;
        self.select((now + delta).rem_euclid(Theme::COUNT as isize) as usize);
    }

    fn select(&mut self, index: usize) {
        self.list.select(Some(index));
        self.theme = self.config.theme(Theme::names()[index]);
        self.error = None;
    }

    fn save(&mut self) -> Outcome {
        self.select(self.list.selected().unwrap_or(0));
        match theme::save(&self.path, self.theme.name) {
            Ok(()) => Outcome::Closed(
                self.theme,
                Some(format!(
                    "Theme {} saved in {}.",
                    self.theme.name,
                    self.path.display()
                )),
            ),
            Err(err) => {
                self.error = Some(format!("Not saved: {err:#}"));
                Outcome::Open
            }
        }
    }

    fn cancel(&self) -> Outcome {
        Outcome::Closed(self.before, None)
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let theme = self.theme;
        let area = frame
            .area()
            .centered(Constraint::Length(WIDTH), Constraint::Length(HEIGHT));
        let block = theme.pane(" Theme ", true);
        let [list_area, hint, buttons] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(block.inner(area));

        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let list = List::new(Theme::names().map(|name| format!(" {name}")))
            .highlight_style(theme.selection(self.controls.focus == Control::Input));
        frame.render_stateful_widget(list, list_area, &mut self.list);
        let hint_line = match &self.error {
            Some(err) => Line::from(err.clone()).style(theme.error()),
            None => Line::from("Shown right away, kept when you save.").style(theme.muted()),
        };
        frame.render_widget(Paragraph::new(hint_line).wrap(Wrap { trim: true }), hint);
        self.controls
            .draw_buttons(frame, &theme, list_area, buttons);
    }

    #[cfg(test)]
    pub fn area(&self, control: Control) -> ratatui::layout::Rect {
        self.controls.area(control)
    }
}
