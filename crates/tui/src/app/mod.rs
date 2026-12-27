//! The state of the TUI and its main loop. Keys and clicks are handled in
//! [`input`], drawing in [`view`].

mod input;
#[cfg(test)]
mod tests;
mod view;

use std::io;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::style::force_color_output;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{ListState, TableState};
use tunecraft_core::{
    about::About,
    ctx::Ctx,
    model::{SettingSpec, SettingState, Support, Value},
    modules::Registry,
    planner::Plan,
    state::State,
};

use crate::apply;
use crate::components::editor::Editor;
use crate::components::picker::{Outcome, Picker};
use crate::theme::{self, Theme};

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
        self.editor = Some(Editor::new(
            *spec,
            shown.map(Value::to_string).unwrap_or_default(),
        ));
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
}
