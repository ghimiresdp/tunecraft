//! Drawing the screen: header, panes, footer, and the open dialog.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, Paragraph, Row, Table, Wrap};
use tunecraft_core::{about::Section, model::Support};

use super::{App, Focus, Page};
use crate::components::editor;
use crate::show;
use crate::theme::Theme;

impl App {
    pub(super) fn draw(&mut self, frame: &mut Frame) {
        let theme = self.theme;
        frame.render_widget(Block::new().style(theme.base()), frame.area());
        let [header, page] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(frame.area());
        self.draw_header(frame, header);
        self.draw_page(frame, page);
        if let Some(picker) = &mut self.picker {
            picker.draw(frame);
        }
    }

    fn draw_header(&mut self, frame: &mut Frame, area: Rect) {
        let button = Line::from(format!("[ Theme: {} ]", self.theme.name))
            .style(self.theme.selection(false));
        let [title, button_area, _] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(button.width() as u16),
            Constraint::Length(1),
        ])
        .spacing(1)
        .areas(area);
        self.theme_button = button_area;
        let text = Line::from(vec![
            Span::styled(" Tunecraft", self.theme.heading()),
            Span::styled(format!("  {}", self.system), self.theme.muted()),
        ]);
        frame.render_widget(text, title);
        frame.render_widget(button, button_area);
    }

    fn draw_page(&mut self, frame: &mut Frame, area: Rect) {
        let theme = self.theme;
        // The About page has no Details pane, so it gets the full height.
        let details_height = match self.page() {
            Page::About => 0,
            Page::Module(_) => 8,
        };
        let [main, details, footer] = Layout::vertical([
            Constraint::Min(8),
            Constraint::Length(details_height),
            Constraint::Length(1),
        ])
        .areas(area);
        let [left, right] =
            Layout::horizontal([Constraint::Length(24), Constraint::Min(40)]).areas(main);
        self.modules_area = left;
        self.settings_area = right;

        // Modules.
        let items: Vec<ListItem> = std::iter::once(ListItem::new(" About"))
            .chain(self.modules.iter().map(|m| match m.support {
                Support::Supported => ListItem::new(format!(" {}", m.title)),
                _ => ListItem::new(format!(" {} (n/a)", m.title)).style(theme.muted()),
            }))
            .collect();
        let list = List::new(items)
            .block(theme.pane(" Modules ", self.focus == Focus::Modules))
            .highlight_style(theme.selection(self.focus == Focus::Modules));
        frame.render_stateful_widget(list, left, &mut self.module_list);

        let Page::Module(index) = self.page() else {
            self.draw_about(frame, right);
            self.draw_footer(frame, footer);
            return;
        };

        // Settings of the selected module.
        let module = &self.modules[index];
        let block = theme.pane(
            &format!(" {} · {} ", module.title, module.support),
            self.focus == Focus::Settings,
        );
        match &module.settings {
            Ok(rows) => {
                let header = Row::new(["Setting", "Current", "Saved", "Default", "Recommended"])
                    .style(theme.heading());
                let body = rows.iter().map(|(spec, s)| {
                    // The same marks as `tune status`.
                    let mark = match (s.managed, s.conflicts.is_empty()) {
                        (_, false) => "! ".into(),
                        (true, true) => Span::styled("* ", theme.mark()),
                        (false, true) => "  ".into(),
                    };
                    let row = Row::new(vec![
                        Line::from(vec![mark, spec.title.into()]),
                        show(&s.current).into(),
                        show(&s.persisted).into(),
                        show(&s.default).into(),
                        s.recommended
                            .as_ref()
                            .map(|r| r.value.to_string())
                            .unwrap_or_default()
                            .into(),
                    ]);
                    if s.conflicts.is_empty() {
                        row
                    } else {
                        row.style(theme.warning())
                    }
                });
                let table = Table::new(
                    body,
                    [
                        Constraint::Min(28),
                        Constraint::Length(8),
                        Constraint::Length(8),
                        Constraint::Length(8),
                        Constraint::Length(12),
                    ],
                )
                .header(header)
                .block(block)
                .row_highlight_style(
                    theme.selection(self.focus == Focus::Settings && self.editor.is_none()),
                );
                frame.render_stateful_widget(table, right, &mut self.settings_table);
            }
            Err(err) => frame.render_widget(
                Paragraph::new(format!("Could not read settings: {err}"))
                    .style(theme.error())
                    .block(block),
                right,
            ),
        }

        // Details of the selected setting.
        frame.render_widget(
            Paragraph::new(self.detail_lines())
                .wrap(Wrap { trim: true })
                .block(theme.pane(" Details ", false)),
            details,
        );
        self.draw_footer(frame, footer);

        // Over the tables when it fits, so Details stays readable.
        let over = if main.height >= editor::HEIGHT {
            main
        } else {
            frame.area()
        };
        self.draw_editor(frame, over);
    }

    fn draw_editor(&mut self, frame: &mut Frame, over: Rect) {
        let Some((_, s)) = self.selected_setting() else {
            return;
        };
        let values = editor::values(s);
        if let Some(editor) = &mut self.editor {
            editor.draw(frame, &self.theme, over, &values);
        }
    }

    fn draw_about(&mut self, frame: &mut Frame, area: Rect) {
        let theme = self.theme;
        let inner = Block::bordered().inner(area);

        let columns: Vec<Vec<Line>> = self
            .about
            .sections()
            .iter()
            .map(|s| section_lines(s, &theme))
            .collect();
        let widths: Vec<u16> = columns
            .iter()
            .map(|lines| lines.iter().map(Line::width).max().unwrap_or(0) as u16)
            .collect();
        const GAP: u16 = 4;
        let side_by_side =
            widths.iter().sum::<u16>() + GAP * (widths.len() as u16 - 1) <= inner.width;

        // Side by side when the pane is wide enough, so it fits short
        // terminals; stacked otherwise.
        let (areas, columns) = if side_by_side {
            let constraints = widths.iter().map(|w| Constraint::Length(w + GAP));
            (
                Layout::horizontal(constraints).split(inner).to_vec(),
                columns,
            )
        } else {
            let mut stacked = Vec::new();
            for (i, lines) in columns.into_iter().enumerate() {
                if i > 0 {
                    stacked.push(Line::default());
                }
                stacked.extend(lines);
            }
            (vec![inner], vec![stacked])
        };

        let paragraphs: Vec<(Paragraph, Rect)> = columns
            .into_iter()
            .zip(areas)
            .map(|(lines, area)| (Paragraph::new(lines).wrap(Wrap { trim: false }), area))
            .collect();
        // Counted after wrapping, so the last line can always be scrolled to.
        let tallest = paragraphs
            .iter()
            .map(|(p, area)| p.line_count(area.width))
            .max()
            .unwrap_or(0) as u16;
        self.about_scroll = self.about_scroll.min(tallest.saturating_sub(inner.height));

        let above = self.about_scroll;
        let below = tallest.saturating_sub(above + inner.height);
        let mut block = theme.pane(" About ", self.focus == Focus::Settings);
        if above > 0 || below > 0 {
            let mut parts = Vec::new();
            if above > 0 {
                parts.push(format!("↑ {above} above"));
            }
            if below > 0 {
                parts.push(format!("↓ {below} more"));
            }
            let how = if self.focus == Focus::Settings {
                "j/k or wheel"
            } else {
                "wheel, or Tab then j/k"
            };
            block = block.title_bottom(
                Line::from(format!(" {} ({how}) ", parts.join(" · ")))
                    .right_aligned()
                    .style(theme.warning()),
            );
        }
        frame.render_widget(block, area);

        for (paragraph, area) in paragraphs {
            frame.render_widget(paragraph.scroll((self.about_scroll, 0)), area);
        }
    }

    fn draw_footer(&self, frame: &mut Frame, footer: Rect) {
        let line = if self.picker.is_some() {
            Line::from(" ↑↓/click preview · Enter save · Esc cancel").style(self.theme.muted())
        } else if self.editor.is_some() {
            Line::from(" Enter save · Tab next field · Esc cancel").style(self.theme.muted())
        } else if let Some(message) = &self.message {
            let mut line = message.clone();
            line.spans.insert(0, " ".into());
            line
        } else {
            Line::from(" ↑↓/click select · Tab switch · Enter/double-click edit · t theme · q quit")
                .style(self.theme.muted())
        };
        frame.render_widget(line, footer);
    }

    fn detail_lines(&self) -> Vec<Line<'static>> {
        let Some((spec, s)) = self.selected_setting() else {
            return Vec::new();
        };
        let mut lines = vec![
            Line::from(format!("{}  ({})", spec.title, spec.key)).style(self.theme.heading()),
            Line::from(spec.help),
            Line::from(match (&s.persisted, &s.persisted_source) {
                (_, Some(src)) => format!("Saved in {}", src.display()),
                (Some(value), None) => format!("It is {value} at boot."),
                (None, None) => {
                    "No config file sets it; the kernel default applies at boot.".into()
                }
            }),
        ];
        if let Some(r) = &s.recommended {
            lines.push(
                Line::from(format!("Recommended {}: {}", r.value, r.reason))
                    .style(self.theme.success()),
            );
        }
        for conflict in &s.conflicts {
            lines.push(Line::from(format!("Conflict: {conflict}")).style(self.theme.warning()));
        }
        lines
    }
}

/// A bold title, then `label  value` lines with aligned values.
fn section_lines(section: &Section, theme: &Theme) -> Vec<Line<'static>> {
    let width = section
        .fields
        .iter()
        .map(|(label, _)| label.len())
        .max()
        .unwrap_or(0);
    std::iter::once(Line::from(section.title).style(theme.heading()))
        .chain(section.fields.iter().map(|(label, value)| {
            Line::from(vec![
                Span::styled(format!("  {label:<width$}  "), theme.muted()),
                value.clone().into(),
            ])
        }))
        .collect()
}
