use std::path::Path;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::style::Color;

use super::*;
use crate::DOUBLE_CLICK;
use crate::components::dialog::Control;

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
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/ubuntu-zram");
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
    assert!(matches!(action, Action::Apply(plan) if plan.label() == "set memory.swappiness=150"));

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
