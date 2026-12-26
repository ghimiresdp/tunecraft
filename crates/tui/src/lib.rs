//! Terminal UI. For now a read-only browser of every module and setting,
//! opened on an About page; editing (with the sudo handoff described in
//! ARCHITECTURE.md) comes next.

use std::io;

use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton,
    MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap};
use ratatui::{DefaultTerminal, Frame};
use tunecraft_core::{
    about::{About, Section},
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Modules,
    Settings,
}

/// What the right-hand pane shows, picked in the Modules list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    About,
    Module(usize),
}

struct App {
    about: About,
    modules: Vec<ModuleView>,
    focus: Focus,
    module_list: ListState,
    settings_table: TableState,
    /// Where the panes were drawn last, to map mouse positions to rows.
    modules_area: Rect,
    settings_area: Rect,
    /// First line of the About page in view, when it is taller than its pane.
    about_scroll: u16,
    system: String,
}

fn load_modules(ctx: &Ctx, registry: &Registry) -> Result<Vec<ModuleView>> {
    let state = State::load(ctx)?;
    Ok(registry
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
        .collect())
}

impl App {
    fn new(ctx: &Ctx, registry: &Registry) -> Result<Self> {
        let platform = ctx.platform();
        let backend = ctx.backend().map(|b| b.name()).unwrap_or("read-only");
        Ok(App {
            about: About::gather(ctx),
            modules: load_modules(ctx, registry)?,
            focus: Focus::Modules,
            module_list: ListState::default().with_selected(Some(0)),
            settings_table: TableState::default().with_selected(Some(0)),
            modules_area: Rect::default(),
            settings_area: Rect::default(),
            about_scroll: 0,
            system: format!(
                "{} · {} · backend: {backend}",
                platform.os.pretty_name, platform.init
            ),
        })
    }
}

pub fn run(ctx: &Ctx, registry: &Registry) -> Result<()> {
    let mut app = App::new(ctx, registry)?;
    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the screen but not mouse capture; without
    // this, a panic would leave the shell printing escape codes on every move.
    let restore_screen = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        restore_screen(info);
    }));
    let result = execute!(io::stdout(), EnableMouseCapture)
        .map_err(anyhow::Error::from)
        .and_then(|()| app.event_loop(&mut terminal));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

impl App {
    fn event_loop(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            terminal.draw(|frame| self.draw(frame))?;
            let key = match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => key,
                Event::Mouse(mouse) => {
                    self.on_mouse(mouse);
                    continue;
                }
                _ => continue,
            };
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

    /// Row 0 of the Modules list is About; module rows follow.
    fn page(&self) -> Page {
        match self.module_list.selected().unwrap_or(0) {
            0 => Page::About,
            i => Page::Module(i - 1),
        }
    }

    fn len(&self, pane: Focus) -> usize {
        match (pane, self.page()) {
            (Focus::Modules, _) => self.modules.len() + 1,
            (Focus::Settings, Page::About) => 0,
            (Focus::Settings, Page::Module(i)) => {
                self.modules[i].settings.as_ref().map_or(0, Vec::len)
            }
        }
    }

    fn selected(&self, pane: Focus) -> usize {
        match pane {
            Focus::Modules => self.module_list.selected(),
            Focus::Settings => self.settings_table.selected(),
        }
        .unwrap_or(0)
    }

    fn select(&mut self, pane: Focus, index: usize) {
        match pane {
            Focus::Modules => {
                if self.module_list.selected() != Some(index) {
                    self.module_list.select(Some(index));
                    self.settings_table.select(Some(0));
                    self.about_scroll = 0;
                }
            }
            Focus::Settings => self.settings_table.select(Some(index)),
        }
    }

    /// Keyboard movement in the focused pane; wraps around at either end.
    fn step(&mut self, delta: isize) {
        if self.focus == Focus::Settings && self.page() == Page::About {
            return self.scroll_about(delta);
        }
        let len = self.len(self.focus);
        if len == 0 {
            return;
        }
        let next = (self.selected(self.focus) as isize + delta).rem_euclid(len as isize);
        self.select(self.focus, next as usize);
    }

    /// Wheel movement in the pane under the pointer; stops at either end, so
    /// a fast scroll does not cycle through the list.
    fn scroll(&mut self, pane: Focus, delta: isize) {
        if pane == Focus::Settings && self.page() == Page::About {
            return self.scroll_about(delta);
        }
        let len = self.len(pane);
        if len == 0 {
            return;
        }
        let next = self
            .selected(pane)
            .saturating_add_signed(delta)
            .min(len - 1);
        self.select(pane, next);
    }

    /// Clamped to the content when the page is drawn.
    fn scroll_about(&mut self, delta: isize) {
        self.about_scroll = self
            .about_scroll
            .saturating_add_signed(delta.clamp(-1, 1) as i16);
    }

    fn on_mouse(&mut self, mouse: MouseEvent) {
        let pos = Position::new(mouse.column, mouse.row);
        let pane = if self.modules_area.contains(pos) {
            Focus::Modules
        } else if self.settings_area.contains(pos) {
            Focus::Settings
        } else {
            return;
        };
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.focus = pane;
                if let Some(index) = self.row_at(pane, pos.y) {
                    self.select(pane, index);
                }
            }
            MouseEventKind::ScrollDown => self.scroll(pane, 1),
            MouseEventKind::ScrollUp => self.scroll(pane, -1),
            _ => {}
        }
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

    fn draw(&mut self, frame: &mut Frame) {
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
        .areas(frame.area());
        let [left, right] =
            Layout::horizontal([Constraint::Length(24), Constraint::Min(40)]).areas(main);
        self.modules_area = left;
        self.settings_area = right;

        // Modules.
        let items: Vec<ListItem> = std::iter::once(ListItem::new(" About"))
            .chain(self.modules.iter().map(|m| match m.support {
                Support::Supported => ListItem::new(format!(" {}", m.title)),
                _ => ListItem::new(format!(" {} (n/a)", m.title)).dim(),
            }))
            .collect();
        let list = List::new(items)
            .block(pane(" Modules ", self.focus == Focus::Modules))
            .highlight_style(selection(self.focus == Focus::Modules));
        frame.render_stateful_widget(list, left, &mut self.module_list);

        let Page::Module(index) = self.page() else {
            self.draw_about(frame, right);
            self.draw_footer(frame, footer);
            return;
        };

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
                .row_highlight_style(selection(self.focus == Focus::Settings));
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
        self.draw_footer(frame, footer);
    }

    fn draw_about(&mut self, frame: &mut Frame, area: Rect) {
        let inner = Block::bordered().inner(area);

        let columns: Vec<Vec<Line>> = self.about.sections().iter().map(section_lines).collect();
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
        let mut block = pane(" About ", self.focus == Focus::Settings);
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
                    .yellow(),
            );
        }
        frame.render_widget(block, area);

        for (paragraph, area) in paragraphs {
            frame.render_widget(paragraph.scroll((self.about_scroll, 0)), area);
        }
    }

    fn draw_footer(&self, frame: &mut Frame, footer: Rect) {
        frame.render_widget(
            Line::from(format!(
                " ↑↓/click select · Tab switch · q quit │ {} │ view only, use `tune set`",
                self.system
            ))
            .dim(),
            footer,
        );
    }

    fn detail_lines(&self) -> Vec<Line<'static>> {
        let Page::Module(index) = self.page() else {
            return Vec::new();
        };
        let Ok(rows) = &self.modules[index].settings else {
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

/// A bold title, then `label  value` lines with aligned values.
fn section_lines(section: &Section) -> Vec<Line<'static>> {
    let width = section
        .fields
        .iter()
        .map(|(label, _)| label.len())
        .max()
        .unwrap_or(0);
    std::iter::once(Line::from(section.title).bold())
        .chain(section.fields.iter().map(|(label, value)| {
            Line::from(vec![
                format!("  {label:<width$}  ").dim(),
                value.clone().into(),
            ])
        }))
        .collect()
}

/// The selected row: a cyan bar in the focused pane, a grey one elsewhere,
/// so the open module stays visible while the keys go to the other pane.
/// Not dim text: dim already means a module is not available here.
fn selection(focused: bool) -> Style {
    let bar = if focused {
        Style::new().black().on_cyan()
    } else {
        Style::new().white().on_dark_gray()
    };
    bar.add_modifier(Modifier::BOLD)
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    use super::*;

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Text of the rows drawn with a bar of `color` in the Modules pane.
    fn bar(app: &mut App, color: Color) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .filter_map(|y| {
                let row: String = (0..24)
                    .map(|x| &buffer[(x, y)])
                    .filter(|cell| cell.bg == color)
                    .map(|cell| cell.symbol())
                    .collect();
                (!row.is_empty()).then(|| row.trim().to_owned())
            })
            .collect()
    }

    fn app() -> App {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/ubuntu-zram");
        App::new(&Ctx::new(root).unwrap(), &Registry::builtin()).unwrap()
    }

    #[test]
    fn opens_on_about_then_shows_modules() {
        let mut app = app();
        let about = screen(&mut app, 110, 30);
        assert_eq!(bar(&mut app, Color::Cyan), ["About"]);
        assert!(about.contains("zram provider"), "{about}");
        assert!(about.contains("Version"), "{about}");

        app.step(1);
        let memory = screen(&mut app, 110, 30);
        assert_eq!(bar(&mut app, Color::Cyan), ["Memory"]);
        assert!(memory.contains("Swappiness"), "{memory}");

        app.step(1); // Wraps back to About.
        assert_eq!(bar(&mut app, Color::Cyan), ["About"]);

        // With the keys in the other pane, the open module keeps a grey bar.
        app.focus = Focus::Settings;
        assert_eq!(bar(&mut app, Color::DarkGray), ["About"]);
        assert!(bar(&mut app, Color::Cyan).is_empty());
    }

    #[test]
    fn about_fits_a_short_wide_terminal() {
        let about = screen(&mut app(), 200, 17);
        assert!(about.contains("zram provider"), "{about}");
        assert!(about.contains("Snapshots"), "{about}");
        assert!(!about.contains("more ("), "nothing is hidden: {about}");
    }

    #[test]
    fn about_scrolls_when_it_does_not_fit() {
        let mut app = app();
        let top = screen(&mut app, 80, 10);
        assert!(!top.contains("zram provider"), "{top}");
        assert!(top.contains("more (wheel, or Tab then j/k)"), "{top}");

        app.focus = Focus::Settings;
        for _ in 0..50 {
            app.step(1);
        }
        let bottom = screen(&mut app, 80, 10);
        // The wrapped --root path is the tallest field; its end must be reachable.
        assert!(bottom.contains("Snapshots"), "{bottom}");
        assert!(bottom.contains("above (j/k or wheel)"), "{bottom}");
        assert!(!bottom.contains("more"), "{bottom}");
    }
}
