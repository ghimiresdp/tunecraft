//! Terminal UI. For now a read-only browser of every module and setting;
//! editing (with the sudo handoff described in ARCHITECTURE.md) comes next.

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap};
use ratatui::{DefaultTerminal, Frame};
use tunecraft_core::{
    ctx::Ctx,
    model::{SettingSpec, SettingState, Support, Value},
    modules::Registry,
    state::State,
};

struct ModuleView {
    title: &'static str,
    support: Support,
    /// Settings with their spec, or the error that stopped reading them.
    settings: Result<Vec<(SettingSpec, SettingState)>, String>,
}

#[derive(PartialEq, Eq)]
enum Focus {
    Modules,
    Settings,
}

struct App {
    modules: Vec<ModuleView>,
    focus: Focus,
    module_list: ListState,
    settings_table: TableState,
    system: String,
}

pub fn run(ctx: &Ctx, registry: &Registry) -> Result<()> {
    let state = State::load(ctx)?;
    let modules = registry
        .modules()
        .map(|module| ModuleView {
            title: module.title(),
            support: module.detect(ctx),
            settings: module
                .read(ctx, &state)
                .map(|states| {
                    states
                        .into_iter()
                        .filter_map(|s| {
                            let spec = module.specs().iter().find(|spec| spec.key == s.key)?;
                            Some((*spec, s))
                        })
                        .collect()
                })
                .map_err(|e| e.to_string()),
        })
        .collect();

    let platform = ctx.platform();
    let backend = ctx.backend().map(|b| b.name()).unwrap_or("read-only");
    let mut app = App {
        modules,
        focus: Focus::Modules,
        module_list: ListState::default().with_selected(Some(0)),
        settings_table: TableState::default().with_selected(Some(0)),
        system: format!(
            "{} · {} · backend: {backend}",
            platform.os.pretty_name, platform.init
        ),
    };

    let mut terminal = ratatui::init();
    let result = app.event_loop(&mut terminal);
    ratatui::restore();
    result
}

impl App {
    fn event_loop(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            terminal.draw(|frame| self.draw(frame))?;
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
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
                KeyCode::Down | KeyCode::Char('j') => self.step(1),
                KeyCode::Up | KeyCode::Char('k') => self.step(-1),
                _ => {}
            }
        }
    }

    fn module_index(&self) -> usize {
        self.module_list.selected().unwrap_or(0)
    }

    fn step(&mut self, delta: isize) {
        let (len, selected) = match self.focus {
            Focus::Modules => (self.modules.len(), self.module_list.selected()),
            Focus::Settings => (
                self.modules[self.module_index()]
                    .settings
                    .as_ref()
                    .map_or(0, Vec::len),
                self.settings_table.selected(),
            ),
        };
        if len == 0 {
            return;
        }
        let next = (selected.unwrap_or(0) as isize + delta).rem_euclid(len as isize) as usize;
        match self.focus {
            Focus::Modules => {
                self.module_list.select(Some(next));
                self.settings_table.select(Some(0));
            }
            Focus::Settings => self.settings_table.select(Some(next)),
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [main, details, footer] = Layout::vertical([
            Constraint::Min(8),
            Constraint::Length(8),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let [left, right] =
            Layout::horizontal([Constraint::Length(24), Constraint::Min(40)]).areas(main);
        let index = self.module_index();

        // Modules.
        let items: Vec<ListItem> = self
            .modules
            .iter()
            .map(|m| match m.support {
                Support::Supported => ListItem::new(m.title),
                _ => ListItem::new(format!("{} (n/a)", m.title)).dim(),
            })
            .collect();
        let list = List::new(items)
            .block(pane(" Modules ", self.focus == Focus::Modules))
            .highlight_symbol("▸ ")
            .highlight_style(Style::new().add_modifier(Modifier::BOLD));
        frame.render_stateful_widget(list, left, &mut self.module_list);

        // Settings of the selected module.
        let module = &self.modules[index];
        let block = pane(
            &format!(" {} · {} ", module.title, module.support),
            self.focus == Focus::Settings,
        );
        match &module.settings {
            Ok(rows) => {
                let header = Row::new(["Setting", "Current", "Saved", "Default", "Recommended"])
                    .style(Style::new().add_modifier(Modifier::BOLD));
                let body = rows.iter().map(|(spec, s)| {
                    let mark = if s.managed { "* " } else { "  " };
                    let row = Row::new(vec![
                        format!("{mark}{}", spec.title),
                        show(&s.current),
                        show(&s.persisted),
                        show(&s.default),
                        s.recommended
                            .as_ref()
                            .map(|r| r.value.to_string())
                            .unwrap_or_default(),
                    ]);
                    if s.conflicts.is_empty() {
                        row
                    } else {
                        row.yellow()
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
                .row_highlight_style(Style::new().reversed());
                frame.render_stateful_widget(table, right, &mut self.settings_table);
            }
            Err(err) => frame.render_widget(
                Paragraph::new(format!("Could not read settings: {err}"))
                    .red()
                    .block(block),
                right,
            ),
        }

        // Details of the selected setting.
        frame.render_widget(
            Paragraph::new(self.detail_lines())
                .wrap(Wrap { trim: true })
                .block(Block::bordered().title(" Details ")),
            details,
        );

        frame.render_widget(
            Line::from(format!(
                " ↑↓ move · Tab switch · q quit │ {} │ view only, use `tune set`",
                self.system
            ))
            .dim(),
            footer,
        );
    }

    fn detail_lines(&self) -> Vec<Line<'static>> {
        let Ok(rows) = &self.modules[self.module_index()].settings else {
            return Vec::new();
        };
        let Some((spec, s)) = self.settings_table.selected().and_then(|i| rows.get(i)) else {
            return Vec::new();
        };
        let mut lines = vec![
            Line::from(format!("{}  ({})", spec.title, spec.key)).bold(),
            Line::from(spec.help),
            Line::from(match &s.persisted_source {
                Some(src) => format!("Saved in {}", src.display()),
                None => "No config file sets it; the kernel default applies at boot.".into(),
            }),
        ];
        if let Some(r) = &s.recommended {
            lines.push(Line::from(format!("Recommended {}: {}", r.value, r.reason)).green());
        }
        for conflict in &s.conflicts {
            lines.push(Line::from(format!("Conflict: {conflict}")).yellow());
        }
        lines
    }
}

fn pane(title: &str, focused: bool) -> Block<'static> {
    let block = Block::bordered().title(title.to_owned());
    if focused {
        block.border_style(Style::new().cyan())
    } else {
        block
    }
}

fn show(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "-".into(), Value::to_string)
}
