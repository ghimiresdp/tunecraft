//! Terminal UI: a browser of every module and setting, opened on an About
//! page. Enter opens a dialog to change the selected setting, which saves
//! through sudo when needed (see "TUI apply" in ARCHITECTURE.md).

mod apply;
mod components;
mod theme;

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::style::force_color_output;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui::{DefaultTerminal, Frame};
use tunecraft_core::{
    about::{About, Section},
    ctx::Ctx,
    model::{Kind, SettingSpec, SettingState, Support, Value},
    modules::Registry,
    planner::{self, Change, Plan},
    state::State,
};

use components::dialog::{Control, Controls};
use components::picker::{Outcome, Picker};
pub use theme::Theme;

/// Size of the edit dialog, borders included.
const DIALOG_WIDTH: u16 = 62;
const DIALOG_HEIGHT: u16 = 11;

/// Longest time between the two clicks of a double-click. Terminals report
/// only single clicks.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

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

/// The dialog that changes the selected setting.
struct Editor {
    spec: SettingSpec,
    input: String,
    /// Still the value the dialog opened with: typing replaces it, and Enter
    /// in the text box closes the dialog without saving.
    untouched: bool,
    /// Why the last attempt did not save.
    error: Option<String>,
    controls: Controls,
}

/// What the event loop has to do after a key press or click.
enum Action {
    Continue,
    Quit,
    Apply(Plan),
}

struct App {
    theme: Theme,
    /// The user's config file, where a picked theme is saved.
    config: Option<PathBuf>,
    about: About,
    modules: Vec<ModuleView>,
    focus: Focus,
    module_list: ListState,
    settings_table: TableState,
    /// Where the panes were drawn last, to map mouse positions to rows.
    modules_area: Rect,
    settings_area: Rect,
    theme_button: Rect,
    /// First line of the About page in view, when it is taller than its pane.
    about_scroll: u16,
    system: String,
    editor: Option<Editor>,
    picker: Option<Picker>,
    /// Time and settings row of the last click, to notice a double-click.
    last_click: Option<(Instant, usize)>,
    /// Result of the last edit, shown in the footer until the next key press.
    message: Option<Line<'static>>,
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
    fn new(ctx: &Ctx, registry: &Registry, theme: Theme) -> Result<Self> {
        let platform = ctx.platform();
        let backend = ctx.backend().map(|b| b.name()).unwrap_or("read-only");
        Ok(App {
            theme,
            config: None,
            about: About::gather(ctx),
            modules: load_modules(ctx, registry)?,
            focus: Focus::Modules,
            module_list: ListState::default().with_selected(Some(0)),
            settings_table: TableState::default().with_selected(Some(0)),
            modules_area: Rect::default(),
            settings_area: Rect::default(),
            theme_button: Rect::default(),
            about_scroll: 0,
            system: format!(
                "{} · {} · backend: {backend}",
                platform.os.pretty_name, platform.init
            ),
            editor: None,
            picker: None,
            last_click: None,
            message: None,
        })
    }

    fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        if theme.has_colors() {
            // crossterm drops colours itself when NO_COLOR is set, even if a
            // theme was asked for. Here that has already been decided.
            force_color_output(true);
        }
    }

    /// Read the system again after a change, keeping the selection.
    fn reload(&mut self, ctx: &Ctx, registry: &Registry) -> Result<()> {
        self.modules = load_modules(ctx, registry)?;
        self.about = About::gather(ctx);
        Ok(())
    }
}

pub fn run(ctx: &Ctx, registry: &Registry, theme: Theme) -> Result<()> {
    let mut app = App::new(ctx, registry, theme)?;
    app.config = theme::config_path();
    app.set_theme(theme);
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
        .and_then(|()| app.event_loop(&mut terminal, ctx, registry));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

impl App {
    fn event_loop(
        &mut self,
        terminal: &mut DefaultTerminal,
        ctx: &Ctx,
        registry: &Registry,
    ) -> Result<()> {
        loop {
            terminal.draw(|frame| self.draw(frame))?;
            let action = match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    self.on_key(key, ctx, registry)
                }
                Event::Mouse(mouse) => self.on_mouse(mouse, ctx, registry),
                _ => continue,
            };
            match action {
                Action::Continue => {}
                Action::Quit => return Ok(()),
                Action::Apply(plan) => {
                    let result = if apply::needs_sudo(ctx) {
                        apply::with_sudo(terminal, &plan)?
                    } else {
                        apply::in_process(ctx, &plan)
                    };
                    self.finish_edit(result);
                    self.reload(ctx, registry)?;
                }
            }
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &Ctx, registry: &Registry) -> Action {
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

    fn pick_theme(&mut self) {
        self.last_click = None;
        match Picker::open(self.theme, self.config.clone()) {
            Ok(picker) => self.picker = Some(picker),
            Err(why) => self.message = Some(Line::from(why).style(self.theme.error())),
        }
    }

    fn after_picker(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Open => {
                if let Some(picker) = &self.picker {
                    self.set_theme(picker.theme);
                }
            }
            Outcome::Closed(theme, message) => {
                self.picker = None;
                self.set_theme(theme);
                self.message = message.map(|m| Line::from(m).style(theme.success()));
            }
        }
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

    /// Check the value in the dialog and plan the change.
    fn save(&mut self, ctx: &Ctx, registry: &Registry) -> Action {
        let Some(editor) = &mut self.editor else {
            return Action::Continue;
        };
        match editor.plan(ctx, registry) {
            Ok(plan) if plan.is_empty() => {
                self.editor = None;
                self.message = Some(match plan.notes.first() {
                    Some(note) => note.clone().into(),
                    None => "Nothing to do: the system already matches.".into(),
                });
            }
            Ok(plan) => return Action::Apply(plan),
            Err(err) => editor.fail(err),
        }
        Action::Continue
    }

    /// The selected setting, unless the About page or an error is shown.
    fn selected_setting(&self) -> Option<&(SettingSpec, SettingState)> {
        let Page::Module(index) = self.page() else {
            return None;
        };
        let rows = self.modules[index].settings.as_ref().ok()?;
        rows.get(self.settings_table.selected()?)
    }

    fn start_edit(&mut self, ctx: &Ctx) {
        let (Page::Module(index), Some((spec, s))) = (self.page(), self.selected_setting()) else {
            return;
        };
        let support = &self.modules[index].support;
        let refusal = if *support != Support::Supported {
            Some(format!("Cannot edit: {support}"))
        } else {
            ctx.backend().err().map(|e| format!("Cannot edit: {e}"))
        };
        if let Some(why) = refusal {
            self.message = Some(Line::from(why).style(self.theme.error()));
            return;
        }
        let shown = s.current.as_ref().or(s.persisted.as_ref());
        self.editor = Some(Editor {
            spec: *spec,
            input: shown.map(Value::to_string).unwrap_or_default(),
            untouched: true,
            error: None,
            controls: Controls::new(),
        });
    }

    /// Close the dialog after a save; keep it open to retry after a failure.
    fn finish_edit(&mut self, result: Result<String, String>) {
        match result {
            Ok(done) => {
                self.editor = None;
                self.message = Some(Line::from(done).style(self.theme.success()));
            }
            Err(err) => {
                if let Some(editor) = &mut self.editor {
                    editor.fail(err);
                }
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

    fn on_mouse(&mut self, mouse: MouseEvent, ctx: &Ctx, registry: &Registry) -> Action {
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

    fn draw(&mut self, frame: &mut Frame) {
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
        let over = if main.height >= DIALOG_HEIGHT {
            main
        } else {
            frame.area()
        };
        self.draw_editor(frame, over);
    }

    fn draw_editor(&mut self, frame: &mut Frame, over: Rect) {
        let theme = self.theme;
        let Some((_, s)) = self.selected_setting() else {
            return;
        };
        let mut values = vec![
            format!("Current {}", show(&s.current)),
            format!("Saved {}", show(&s.persisted)),
            format!("Default {}", show(&s.default)),
        ];
        if let Some(r) = &s.recommended {
            values.push(format!("Recommended {}", r.value));
        }
        let Some(editor) = &mut self.editor else {
            return;
        };

        let area = over.centered(
            Constraint::Length(DIALOG_WIDTH),
            Constraint::Length(DIALOG_HEIGHT),
        );
        let block = theme.pane(&format!(" Change {} ", editor.spec.title), true);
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
        frame.render_widget(
            Line::from(values.join(" · ")).style(theme.muted()),
            values_area,
        );

        let input_block = theme.pane(" New value ", editor.controls.focus == Control::Input);
        let text_area = input_block.inner(input);
        // Keep the end in view, with room for the cursor after it.
        let text = Line::from(editor.input.as_str());
        let width = text.width() as u16;
        let hidden = (width + 1).saturating_sub(text_area.width);
        frame.render_widget(
            Paragraph::new(text).scroll((0, hidden)).block(input_block),
            input,
        );
        if editor.controls.focus == Control::Input && !text_area.is_empty() {
            frame.set_cursor_position((text_area.x + width - hidden, text_area.y));
        }

        let hint_line = match &editor.error {
            Some(err) => Line::from(err.clone()).style(theme.error()),
            None => {
                Line::from(format!("Enter {}.", accepted(&editor.spec.kind))).style(theme.muted())
            }
        };
        frame.render_widget(Paragraph::new(hint_line).wrap(Wrap { trim: true }), hint);
        editor.controls.draw_buttons(frame, &theme, input, buttons);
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

impl Editor {
    fn plan(&self, ctx: &Ctx, registry: &Registry) -> Result<Plan, String> {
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
    fn fail(&mut self, error: String) {
        self.error = Some(error);
        self.controls.focus = Control::Input;
    }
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

    fn terminal_theme() -> Theme {
        Theme::choose(Some("terminal"), false).unwrap()
    }

    fn app() -> App {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/ubuntu-zram");
        App::new(
            &Ctx::new(root).unwrap(),
            &Registry::builtin(),
            terminal_theme(),
        )
        .unwrap()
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

        app.step(1);
        assert_eq!(bar(&mut app, Color::Cyan), ["zram (n/a)"]);
        assert!(screen(&mut app, 110, 30).contains("needs package"));

        app.step(1);
        assert_eq!(bar(&mut app, Color::Cyan), ["fstrim"]);
        let fstrim = screen(&mut app, 110, 30);
        assert!(fstrim.contains("Periodic TRIM"), "{fstrim}");

        app.step(1); // Wraps back to About.
        assert_eq!(bar(&mut app, Color::Cyan), ["About"]);

        // With the keys in the other pane, the open module keeps a grey bar.
        app.focus = Focus::Settings;
        assert_eq!(bar(&mut app, Color::DarkGray), ["About"]);
        assert!(bar(&mut app, Color::Cyan).is_empty());
    }

    #[test]
    fn about_fits_a_short_wide_terminal() {
        let about = screen(&mut app(), 200, 18);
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

    #[test]
    fn edits_the_zram_size() {
        let dir = tempfile::TempDir::new().unwrap();
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/fedora-zram"),
            dir.path(),
        );
        let ctx = Ctx::new(dir.path()).unwrap();
        let registry = Registry::builtin();
        let mut app = App::new(&ctx, &registry, terminal_theme()).unwrap();
        app.step(2);
        app.focus = Focus::Settings;
        let page = screen(&mut app, 110, 30);
        assert!(page.contains("zram · supported"), "{page}");
        assert!(page.contains("lzo-rle"), "{page}");

        app.start_edit(&ctx);
        let dialog = screen(&mut app, 110, 30);
        assert!(dialog.contains("Change Size"), "{dialog}");
        assert!(dialog.contains("a size such as 8G"), "{dialog}");

        app.editor.as_mut().unwrap().input = "4096".into();
        assert!(matches!(app.save(&ctx, &registry), Action::Continue));
        let refused = screen(&mut app, 110, 30);
        assert!(refused.contains("needs a unit"), "{refused}");

        app.editor.as_mut().unwrap().input = "4g".into();
        let Action::Apply(plan) = app.save(&ctx, &registry) else {
            panic!("the size should be planned");
        };
        assert_eq!(plan.changes[0].value.to_string(), "4G");
    }

    #[test]
    fn edits_an_on_off_setting() {
        let (_dir, ctx, registry, mut app) = editable();
        app.focus = Focus::Modules;
        app.step(2);
        app.focus = Focus::Settings;
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        // Whether it runs is not known here, so the dialog starts with the
        // saved value.
        assert_eq!(app.editor.as_ref().unwrap().input, "on");
        let dialog = screen(&mut app, 110, 30);
        assert!(dialog.contains("Change Periodic TRIM"), "{dialog}");
        assert!(dialog.contains("Enter on or off."), "{dialog}");

        type_text(&mut app, &ctx, &registry, "off");
        let Action::Apply(plan) = app.on_key(KeyCode::Enter.into(), &ctx, &registry) else {
            panic!("Enter should save");
        };
        // This is what `sudo tune set` gets, so it must be valid input.
        app.finish_edit(apply::in_process(&ctx, &plan));
        let saved = screen(&mut app, 110, 30);
        assert!(saved.contains("Saved fstrim.enabled=off"), "{saved}");
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// A writable copy of the fixture, with Swappiness selected.
    fn editable() -> (tempfile::TempDir, Ctx, Registry, App) {
        let dir = tempfile::tempdir().unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/ubuntu-zram");
        copy_dir(&fixture, dir.path());
        let ctx = Ctx::new(dir.path()).unwrap();
        let registry = Registry::builtin();
        let mut app = App::new(&ctx, &registry, terminal_theme()).unwrap();
        app.step(1);
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        assert!(app.focus == Focus::Settings && app.editor.is_none());
        (dir, ctx, registry, app)
    }

    fn type_text(app: &mut App, ctx: &Ctx, registry: &Registry, text: &str) {
        for c in text.chars() {
            app.on_key(KeyCode::Char(c).into(), ctx, registry);
        }
    }

    #[test]
    fn enter_edits_and_saves_a_value() {
        let (_dir, ctx, registry, mut app) = editable();
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        type_text(&mut app, &ctx, &registry, "150");
        let editing = screen(&mut app, 110, 30);
        assert!(editing.contains("│150 "), "{editing}");
        assert!(editing.contains("from 0 to 200"), "{editing}");
        assert!(editing.contains("[ Save ]  [ Cancel ]"), "{editing}");

        let Action::Apply(plan) = app.on_key(KeyCode::Enter.into(), &ctx, &registry) else {
            panic!("Enter should save");
        };
        app.finish_edit(apply::in_process(&ctx, &plan));
        app.reload(&ctx, &registry).unwrap();

        assert!(app.editor.is_none());
        let (_, s) = app.selected_setting().unwrap();
        assert_eq!(s.current, Some(Value::Int(150)));
        assert_eq!(s.persisted, Some(Value::Int(150)));
        assert!(s.managed);
        let saved = screen(&mut app, 110, 30);
        assert!(saved.contains("Saved memory.swappiness=150"), "{saved}");
    }

    #[test]
    fn a_bad_value_keeps_the_dialog_open() {
        let (_dir, ctx, registry, mut app) = editable();
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        type_text(&mut app, &ctx, &registry, "201");
        let action = app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        assert!(matches!(action, Action::Continue));
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("201 is outside 0..=200"), "{text}");

        // Fixing the input clears the error.
        app.on_key(KeyCode::Backspace.into(), &ctx, &registry);
        assert_eq!(app.editor.as_ref().unwrap().input, "20");
        assert!(app.editor.as_ref().unwrap().error.is_none());
    }

    #[test]
    fn escape_and_an_untouched_enter_save_nothing() {
        let (_dir, ctx, registry, mut app) = editable();
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        type_text(&mut app, &ctx, &registry, "q1");
        assert_eq!(app.editor.as_ref().unwrap().input, "q1", "q must not quit");
        let action = app.on_key(KeyCode::Esc.into(), &ctx, &registry);
        assert!(matches!(action, Action::Continue) && app.editor.is_none());

        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        let action = app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        assert!(matches!(action, Action::Continue) && app.editor.is_none());
        assert!(!ctx.exists("/etc/tunecraft/state.toml"));
    }

    fn click(app: &mut App, ctx: &Ctx, registry: &Registry, control: Control) -> Action {
        screen(app, 80, 24); // Places the controls.
        let area = app.editor.as_ref().unwrap().controls.area(control);
        app.on_mouse(left_click(area.x + 1, area.y), ctx, registry)
    }

    fn left_click(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn dialog_buttons_work_with_the_mouse() {
        let (_dir, ctx, registry, mut app) = editable();
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        type_text(&mut app, &ctx, &registry, "150");
        let action = click(&mut app, &ctx, &registry, Control::Save);
        assert!(
            matches!(action, Action::Apply(plan) if plan.label() == "set memory.swappiness=150")
        );

        let action = click(&mut app, &ctx, &registry, Control::Cancel);
        assert!(matches!(action, Action::Continue) && app.editor.is_none());
    }

    #[test]
    fn dialog_buttons_work_with_the_keyboard() {
        let (_dir, ctx, registry, mut app) = editable();
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        type_text(&mut app, &ctx, &registry, "150");
        app.on_key(KeyCode::Tab.into(), &ctx, &registry);
        assert_eq!(app.editor.as_ref().unwrap().controls.focus, Control::Save);
        let action = app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        assert!(matches!(action, Action::Apply(_)));

        app.on_key(KeyCode::Right.into(), &ctx, &registry);
        assert_eq!(app.editor.as_ref().unwrap().controls.focus, Control::Cancel);
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        assert!(app.editor.is_none());
    }

    #[test]
    fn dialog_survives_a_tiny_terminal() {
        let (_dir, ctx, registry, mut app) = editable();
        app.on_key(KeyCode::Enter.into(), &ctx, &registry);
        for (width, height) in [(1, 1), (10, 4), (40, 10)] {
            screen(&mut app, width, height);
        }
    }

    #[test]
    fn double_click_opens_the_dialog() {
        let (_dir, ctx, registry, mut app) = editable();
        screen(&mut app, 110, 30);
        let area = app.settings_area;
        let click_row = |app: &mut App, row: u16| {
            let mouse = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: area.x + 2,
                row: area.y + 2 + row,
                modifiers: KeyModifiers::NONE,
            };
            app.on_mouse(mouse, &ctx, &registry);
        };

        // Different rows, then the same row too slowly: only selects.
        click_row(&mut app, 0);
        click_row(&mut app, 1);
        assert!(app.editor.is_none());
        let (at, row) = app.last_click.unwrap();
        app.last_click = Some((at.checked_sub(DOUBLE_CLICK * 2).unwrap(), row));
        click_row(&mut app, 1);
        assert!(app.editor.is_none());

        click_row(&mut app, 1);
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.spec.key, "memory.vfs_cache_pressure");
    }

    #[test]
    fn every_theme_shows_the_selection() {
        for name in Theme::names() {
            let mut app = app();
            app.theme = Theme::choose(Some(name), false).unwrap();
            let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let buffer = terminal.backend().buffer();
            // About is selected on row 2 and Memory is not on row 3.
            assert_ne!(buffer[(2, 2)].style(), buffer[(2, 3)].style(), "{name}");
            // The theme's background covers every pane, to the last corner.
            let corner = buffer[(109, 29)].bg;
            assert_eq!(buffer[(2, 3)].bg, corner, "{name}");
            assert_eq!(buffer[(60, 20)].bg, corner, "{name}");
        }
    }

    #[test]
    fn picking_a_theme_previews_and_saves_it() {
        let (dir, ctx, registry, mut app) = editable();
        let path = dir.path().join("home/config.toml");
        app.config = Some(path.clone());

        // The header button opens the picker on the current theme.
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("[ Theme: terminal ]"), "{text}");
        let button = app.theme_button;
        app.on_mouse(left_click(button.x, button.y), &ctx, &registry);

        // Moving previews; Esc goes back and saves nothing.
        app.on_key(KeyCode::Down.into(), &ctx, &registry);
        assert_eq!(app.theme.name, "mono");
        app.on_key(KeyCode::Esc.into(), &ctx, &registry);
        assert!(app.picker.is_none() && !path.exists());
        assert_eq!(app.theme.name, "terminal");

        // The t key, a click on the third theme, and the Save button.
        app.on_key(KeyCode::Char('t').into(), &ctx, &registry);
        screen(&mut app, 80, 24);
        let area = |app: &App, c| app.picker.as_ref().unwrap().area(c);
        let list = area(&app, Control::Input);
        app.on_mouse(left_click(list.x, list.y + 2), &ctx, &registry);
        assert_eq!(app.theme.name, "quartz");
        assert!(app.picker.is_some());
        let save = area(&app, Control::Save);
        app.on_mouse(left_click(save.x, save.y), &ctx, &registry);
        assert!(app.picker.is_none());
        assert_eq!(app.theme.name, "quartz");
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved, "theme = \"quartz\"\n");
    }

    #[test]
    fn a_broken_config_is_not_overwritten() {
        let (dir, ctx, registry, mut app) = editable();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "theme = ").unwrap();
        app.config = Some(path.clone());
        app.on_key(KeyCode::Char('t').into(), &ctx, &registry);
        assert!(app.picker.is_none() && app.message.is_some());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theme = ");
    }
}
