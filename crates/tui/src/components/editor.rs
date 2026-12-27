//! The dialog that changes the selected setting.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph, Wrap};
use tunecraft_core::{
    ctx::Ctx,
    model::{Kind, SettingSpec, SettingState},
    modules::Registry,
    planner::{self, Change, Plan},
    state::State,
};

use crate::components::dialog::{Control, Controls};
use crate::show;
use crate::theme::Theme;

/// Size of the dialog, borders included.
const WIDTH: u16 = 62;
pub const HEIGHT: u16 = 11;

pub struct Editor {
    pub spec: SettingSpec,
    pub input: String,
    /// Still the value the dialog opened with: typing replaces it, and Enter
    /// in the text box closes the dialog without saving.
    pub untouched: bool,
    /// Why the last attempt did not save.
    pub error: Option<String>,
    pub controls: Controls,
}

impl Editor {
    pub fn new(spec: SettingSpec, input: String) -> Self {
        Self {
            spec,
            input,
            untouched: true,
            error: None,
            controls: Controls::new(),
        }
    }

    pub fn plan(&self, ctx: &Ctx, registry: &Registry) -> Result<Plan, String> {
        let value = self.spec.kind.parse(&self.input)?;
        let change = Change {
            key: self.spec.key.to_owned(),
            value,
        };
        State::load(ctx)
            .and_then(|state| planner::plan(ctx, registry, &state, &[change]))
            .map_err(|e| e.to_string())
    }

    /// Show why it was not saved, ready to correct the value.
    pub fn fail(&mut self, error: String) {
        self.error = Some(error);
        self.controls.focus = Control::Input;
    }

    /// Draw the dialog centred on `over`, with the setting's `values` on top.
    pub fn draw(&mut self, frame: &mut Frame, theme: &Theme, over: Rect, values: &str) {
        let area = over.centered(Constraint::Length(WIDTH), Constraint::Length(HEIGHT));
        let block = theme.pane(&format!(" Change {} ", self.spec.title), true);
        let [values_area, _, input, hint, buttons] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(block.inner(area));
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        frame.render_widget(Line::from(values).style(theme.muted()), values_area);

        let input_block = theme.pane(" New value ", self.controls.focus == Control::Input);
        let text_area = input_block.inner(input);
        // Keep the end in view, with room for the cursor after it.
        let text = Line::from(self.input.as_str());
        let width = text.width() as u16;
        let hidden = (width + 1).saturating_sub(text_area.width);
        frame.render_widget(
            Paragraph::new(text).scroll((0, hidden)).block(input_block),
            input,
        );
        if self.controls.focus == Control::Input && !text_area.is_empty() {
            frame.set_cursor_position((text_area.x + width - hidden, text_area.y));
        }

        let hint_line = match &self.error {
            Some(err) => Line::from(err.clone()).style(theme.error()),
            None => {
                Line::from(format!("Enter {}.", accepted(&self.spec.kind))).style(theme.muted())
            }
        };
        frame.render_widget(Paragraph::new(hint_line).wrap(Wrap { trim: true }), hint);
        self.controls.draw_buttons(frame, theme, input, buttons);
    }
}

/// The values of the setting, shown on top of the dialog.
pub fn values(s: &SettingState) -> String {
    let mut values = vec![
        format!("Current {}", show(&s.current)),
        format!("Saved {}", show(&s.persisted)),
        format!("Default {}", show(&s.default)),
    ];
    if let Some(r) = &s.recommended {
        values.push(format!("Recommended {}", r.value));
    }
    values.join(" · ")
}

/// What can be typed for a setting, to follow "Enter".
fn accepted(kind: &Kind) -> String {
    match kind {
        Kind::Int { min, max } => format!("a whole number from {min} to {max}"),
        Kind::Bool => "on or off".into(),
        Kind::Choice { options } => format!("one of: {}", options.join(", ")),
        Kind::Size { .. } => "a size such as 8G or 512M, or off".into(),
    }
}
