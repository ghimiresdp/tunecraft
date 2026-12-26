//! Colour themes: the built-in ones, and the user's choice and own colours
//! from `~/.config/tunecraft/config.toml`.
//!
//! The theme is a personal preference, not a system setting, so it is read
//! from the user's home and not through `Ctx`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Block;
use serde::Deserialize;

/// A colour for each role in the UI. `Color::Reset` means "no colour of its
/// own": the terminal's default, with the role shown by a text attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    background: Color,
    text: Color,
    /// Labels and hints.
    muted: Color,
    /// Border of a pane without the keys.
    border: Color,
    /// Border and selected row of the focused pane.
    accent: Color,
    on_accent: Color,
    /// Headings, and the mark of managed settings.
    secondary: Color,
    /// Selected row of the other pane, and buttons without the keys.
    inactive: Color,
    on_inactive: Color,
    success: Color,
    warning: Color,
    error: Color,
}

const fn hex(rgb: u32) -> Color {
    Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Tunecraft's own colours, and the default.
const TUNECRAFT: Theme = Theme {
    name: "tunecraft",
    background: hex(0x0f1419),
    text: hex(0xe8eef2),
    muted: hex(0x95a1ae),
    border: hex(0x34434f),
    accent: hex(0xce7446),
    on_accent: hex(0x0f1419),
    secondary: hex(0xe8855c),
    inactive: hex(0x2f465a),
    on_inactive: hex(0xf2f6f9),
    success: hex(0x5cb3ea),
    warning: hex(0xe8c04f),
    error: hex(0xec5f74),
};

/// Follows the terminal's own 16 colours.
const TERMINAL: Theme = Theme {
    name: "terminal",
    background: Color::Reset,
    text: Color::Reset,
    muted: Color::Reset,
    border: Color::Reset,
    accent: Color::Cyan,
    on_accent: Color::Black,
    secondary: Color::Reset,
    inactive: Color::DarkGray,
    on_inactive: Color::White,
    success: Color::Green,
    warning: Color::Yellow,
    error: Color::Red,
};

/// No colours at all, also used for `NO_COLOR`.
const MONO: Theme = Theme {
    name: "mono",
    background: Color::Reset,
    text: Color::Reset,
    muted: Color::Reset,
    border: Color::Reset,
    accent: Color::Reset,
    on_accent: Color::Reset,
    secondary: Color::Reset,
    inactive: Color::Reset,
    on_inactive: Color::Reset,
    success: Color::Reset,
    warning: Color::Reset,
    error: Color::Reset,
};

const BUILTIN: [Theme; Theme::COUNT] = [
    TUNECRAFT,
    Theme {
        name: "basalt",
        background: hex(0x14181d),
        text: hex(0xd5dce4),
        muted: hex(0x8b98a7),
        border: hex(0x3b4754),
        accent: hex(0x5fa8d3),
        on_accent: hex(0x14181d),
        secondary: hex(0xd9925f),
        inactive: hex(0x2c3a47),
        on_inactive: hex(0xd5dce4),
        success: hex(0x7fb069),
        warning: hex(0xe6aa4b),
        error: hex(0xe8716a),
    },
    Theme {
        name: "quartz",
        background: hex(0x2a1f29),
        text: hex(0xf3e6ec),
        muted: hex(0xbfa3b3),
        border: hex(0x5c4656),
        accent: hex(0xf2a1c0),
        on_accent: hex(0x2a1f29),
        secondary: hex(0xc9a7f5),
        inactive: hex(0x4d3a48),
        on_inactive: hex(0xf3e6ec),
        success: hex(0xa8d8b0),
        warning: hex(0xf3cf8e),
        error: hex(0xff7b8a),
    },
    Theme {
        name: "catppuccin-mocha",
        background: hex(0x1e1e2e),
        text: hex(0xcdd6f4),
        muted: hex(0xa6adc8),
        border: hex(0x585b70),
        accent: hex(0x94e2d5),
        on_accent: hex(0x1e1e2e),
        secondary: hex(0xfab387),
        inactive: hex(0x45475a),
        on_inactive: hex(0xcdd6f4),
        success: hex(0xa6e3a1),
        warning: hex(0xf9e2af),
        error: hex(0xf38ba8),
    },
    Theme {
        name: "gruvbox-dark",
        background: hex(0x282828),
        text: hex(0xebdbb2),
        muted: hex(0xa89984),
        border: hex(0x665c54),
        accent: hex(0xfe8019),
        on_accent: hex(0x282828),
        secondary: hex(0x8ec07c),
        inactive: hex(0x504945),
        on_inactive: hex(0xebdbb2),
        success: hex(0xb8bb26),
        warning: hex(0xfabd2f),
        error: hex(0xfb4934),
    },
    Theme {
        name: "nord",
        background: hex(0x2e3440),
        text: hex(0xeceff4),
        muted: hex(0x81a1c1),
        border: hex(0x4c566a),
        accent: hex(0x88c0d0),
        on_accent: hex(0x2e3440),
        secondary: hex(0xd08770),
        inactive: hex(0x434c5e),
        on_inactive: hex(0xeceff4),
        success: hex(0xa3be8c),
        warning: hex(0xebcb8b),
        error: hex(0xbf616a),
    },
    Theme {
        name: "high-contrast",
        background: hex(0x000000),
        text: hex(0xffffff),
        muted: hex(0xd0d0d0),
        border: hex(0xffffff),
        accent: hex(0xffff00),
        on_accent: hex(0x000000),
        secondary: hex(0x00ffff),
        inactive: hex(0x444444),
        on_inactive: hex(0xffffff),
        success: hex(0x00ff00),
        warning: hex(0xffaf00),
        error: hex(0xff8080),
    },
    TERMINAL,
    MONO,
];

/// The user's `config.toml`, as written.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    theme: Option<String>,
    /// Role to colour, on top of the theme.
    colors: BTreeMap<String, String>,
}

/// The checked choices of the config file.
pub struct Config {
    base: Theme,
    colors: Vec<(String, Color)>,
}

impl Config {
    /// The defaults if there is no config file.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        };
        Self::parse(&text).with_context(|| path.display().to_string())
    }

    fn parse(text: &str) -> Result<Self> {
        let file: ConfigFile = toml::from_str(text)?;
        let base = file
            .theme
            .as_deref()
            .map_or(Ok(TUNECRAFT), Theme::builtin)?;
        let mut colors = Vec::new();
        for (role, value) in file.colors {
            let known = { TERMINAL }.roles().map(|(name, _)| name);
            if !known.contains(&role.as_str()) {
                bail!(
                    "unknown colour `{role}`; choose one of: {}",
                    known.join(", ")
                );
            }
            let color = Color::from_str(&value)
                .map_err(|_| anyhow!("`{role}`: `{value}` is not a colour name or #rrggbb"))?;
            colors.push((role, color));
        }
        Ok(Self { base, colors })
    }

    /// A built-in theme as it looks with this config's own colours.
    pub fn theme(&self, name: &str) -> Theme {
        let base = Theme::builtin(name).unwrap_or(self.base);
        self.apply(base).for_terminal()
    }

    fn apply(&self, mut theme: Theme) -> Theme {
        for (name, slot) in theme.roles() {
            if let Some((_, color)) = self.colors.iter().find(|(role, _)| role == name) {
                *slot = *color;
            }
        }
        theme
    }
}

/// Set the theme in the config file, keeping its comments and other settings.
pub fn save(path: &Path, name: &str) -> Result<()> {
    let update = || -> Result<()> {
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            text => text?,
        };
        let mut doc: toml_edit::DocumentMut = text.parse()?;
        let mut value = toml_edit::Value::from(name);
        if let Some(old) = doc.get("theme").and_then(|item| item.as_value()) {
            *value.decor_mut() = old.decor().clone(); // A comment on the line.
        }
        doc["theme"] = toml_edit::Item::Value(value);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // In place, so a file linked from a dotfiles folder stays a link.
        std::fs::write(path, doc.to_string())?;
        Ok(())
    };
    update().with_context(|| path.display().to_string())
}

impl Theme {
    pub const COUNT: usize = 9;

    /// Names accepted by `--theme` and the config file.
    pub fn names() -> [&'static str; Self::COUNT] {
        BUILTIN.map(|theme| theme.name)
    }

    /// Pick the theme: an explicit name wins and ignores the config file,
    /// then `no_color`, then the config file, then Tunecraft's own colours.
    pub fn choose(name: Option<&str>, no_color: bool) -> Result<Self> {
        Ok(match (name, config_path()) {
            (Some(name), _) => Self::builtin(name)?.for_terminal(),
            (None, _) if no_color => MONO,
            (None, Some(path)) => {
                let config = Config::load(&path)?;
                config.theme(config.base.name)
            }
            (None, None) => TUNECRAFT.for_terminal(),
        })
    }

    /// The same theme in colours this terminal can show.
    fn for_terminal(self) -> Self {
        // Often unset over SSH, where the 256-colour palette is the safe choice.
        let truecolor = std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit");
        if truecolor { self } else { self.map(to_256) }
    }

    fn builtin(name: &str) -> Result<Self> {
        match BUILTIN.iter().find(|theme| theme.name == name) {
            Some(theme) => Ok(*theme),
            None => bail!(
                "unknown theme `{name}`; choose one of: {}",
                Self::names().join(", ")
            ),
        }
    }

    fn roles(&mut self) -> [(&'static str, &mut Color); 12] {
        [
            ("background", &mut self.background),
            ("text", &mut self.text),
            ("muted", &mut self.muted),
            ("border", &mut self.border),
            ("accent", &mut self.accent),
            ("on_accent", &mut self.on_accent),
            ("secondary", &mut self.secondary),
            ("inactive", &mut self.inactive),
            ("on_inactive", &mut self.on_inactive),
            ("success", &mut self.success),
            ("warning", &mut self.warning),
            ("error", &mut self.error),
        ]
    }

    fn map(mut self, f: impl Fn(Color) -> Color) -> Self {
        for (_, color) in self.roles() {
            *color = f(*color);
        }
        self
    }

    pub fn has_colors(&self) -> bool {
        { *self }
            .roles()
            .iter()
            .any(|(_, color)| **color != Color::Reset)
    }

    /// Plain text on the theme's background.
    pub fn base(&self) -> Style {
        Style::new().fg(self.text).bg(self.background)
    }

    pub fn muted(&self) -> Style {
        match self.muted {
            Color::Reset => Style::new().add_modifier(Modifier::DIM),
            color => Style::new().fg(color),
        }
    }

    /// Titles and column names; just bold in a theme without a secondary colour.
    pub fn heading(&self) -> Style {
        self.mark().add_modifier(Modifier::BOLD)
    }

    pub fn mark(&self) -> Style {
        Style::new().fg(self.secondary)
    }

    pub fn success(&self) -> Style {
        emphasis(self.success)
    }

    pub fn warning(&self) -> Style {
        emphasis(self.warning)
    }

    pub fn error(&self) -> Style {
        emphasis(self.error)
    }

    /// The selected row: an accent bar in the focused pane, a quieter one
    /// elsewhere, so the open module stays visible while the keys go to the
    /// other pane. Not muted text: that already means a module is not
    /// available here.
    pub fn selection(&self, focused: bool) -> Style {
        let (bg, fg, without_color) = if focused {
            (self.accent, self.on_accent, Modifier::REVERSED)
        } else {
            (self.inactive, self.on_inactive, Modifier::UNDERLINED)
        };
        let bar = match bg {
            Color::Reset => Style::new().add_modifier(without_color),
            _ => Style::new().fg(fg).bg(bg),
        };
        bar.add_modifier(Modifier::BOLD)
    }

    pub fn pane(&self, title: &str, focused: bool) -> Block<'static> {
        let border = if focused {
            emphasis(self.accent)
        } else {
            Style::new().fg(self.border)
        };
        // The title keeps the text colour when the border is a quiet one.
        let title_style = if focused {
            border
        } else {
            Style::new().fg(self.text)
        };
        Block::bordered()
            .title(title.to_owned())
            .title_style(title_style)
            .border_style(border)
            .style(self.base())
    }
}

fn emphasis(color: Color) -> Style {
    match color {
        Color::Reset => Style::new().add_modifier(Modifier::BOLD),
        color => Style::new().fg(color),
    }
}

/// `$XDG_CONFIG_HOME/tunecraft/config.toml`, by default under `~/.config`.
pub fn config_path() -> Option<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("XDG_CONFIG_HOME")
        .or_else(|| Some(absolute("HOME")?.join(".config")))
        .map(|dir| dir.join("tunecraft/config.toml"))
}

/// The nearest colour of the 256-colour palette: its 6×6×6 cube or grey ramp.
fn to_256(color: Color) -> Color {
    let Color::Rgb(r, g, b) = color else {
        return color;
    };
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let distance = |(x, y, z): (u8, u8, u8)| {
        let square = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
        square(r, x) + square(g, y) + square(b, z)
    };
    let cube = (0..216u8).map(|i| {
        let level = |n: u8| LEVELS[usize::from(n % 6)];
        (16 + i, (level(i / 36), level(i / 6), level(i)))
    });
    let grey = (0..24u8).map(|i| {
        let v = 8 + 10 * i;
        (232 + i, (v, v, v))
    });
    cube.chain(grey)
        .min_by_key(|(_, rgb)| distance(*rgb))
        .map_or(color, |(index, _)| Color::Indexed(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG contrast ratio, from 1 to 21.
    fn contrast(a: Color, b: Color) -> f64 {
        let luminance = |color| {
            let Color::Rgb(r, g, b) = color else {
                panic!("{color} is not RGB");
            };
            let [r, g, b] = [r, g, b].map(|c| {
                let c = f64::from(c) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn themes_are_readable() {
        for t in BUILTIN {
            let name = t.name;
            if t.background == Color::Reset {
                continue; // The terminal's own colours.
            }
            for (what, fg, bg, least) in [
                ("text", t.text, t.background, 4.5),
                ("muted", t.muted, t.background, 4.5),
                ("selection", t.on_accent, t.accent, 4.5),
                ("inactive selection", t.on_inactive, t.inactive, 4.5),
                // Lower, to keep the published colours of known themes.
                ("secondary", t.secondary, t.background, 3.0),
                ("success", t.success, t.background, 3.0),
                ("warning", t.warning, t.background, 3.0),
                ("error", t.error, t.background, 3.0),
            ] {
                let ratio = contrast(fg, bg);
                assert!(ratio >= least, "{name}: {what} has contrast {ratio:.1}");
            }
        }
    }

    #[test]
    fn config_picks_a_theme_and_overrides_colours() {
        let parse = |text| Config::parse(text).map(|c| c.apply(c.base));
        let theme =
            parse("theme = \"nord\"\n[colors]\naccent = \"#ff0000\"\nerror = \"red\"").unwrap();
        let nord = Theme::builtin("nord").unwrap();
        assert_eq!(theme.accent, Color::Rgb(255, 0, 0));
        assert_eq!(theme.error, Color::Red);
        assert_eq!(theme.text, nord.text);
        assert_eq!(parse("").unwrap(), TUNECRAFT);
        let missing = Path::new("/nonexistent/config.toml");
        assert_eq!(Config::load(missing).unwrap().base, TUNECRAFT);
    }

    #[test]
    fn config_mistakes_are_explained() {
        for (text, expected) in [
            ("theme = \"nrod\"", "unknown theme `nrod`"),
            ("[colors]\nacent = \"red\"", "unknown colour `acent`"),
            ("[colors]\naccent = \"rde\"", "`rde` is not a colour"),
            ("them = \"nord\"", "unknown field `them`"),
        ] {
            let err = format!("{:#}", Config::parse(text).err().unwrap());
            assert!(err.contains(expected), "{err}");
        }
    }

    #[test]
    fn rgb_falls_back_to_the_nearest_indexed_colour() {
        assert_eq!(to_256(hex(0xffffff)), Color::Indexed(231));
        assert_eq!(to_256(hex(0x5fafd7)), Color::Indexed(74));
        assert_eq!(to_256(hex(0x121212)), Color::Indexed(233));
        assert_eq!(to_256(Color::Cyan), Color::Cyan);
    }

    #[test]
    fn saving_keeps_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tunecraft/config.toml");
        save(&path, "nord").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "theme = \"nord\"\n"
        );

        let text = "# mine\ntheme = \"nord\" # cold\n\n[colors]\naccent = \"red\" # warm\n";
        std::fs::write(&path, text).unwrap();
        save(&path, "quartz").unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved, text.replace("nord", "quartz"));

        // A file with only colours gets the theme before them.
        std::fs::write(&path, "[colors]\naccent = \"red\"\n").unwrap();
        save(&path, "basalt").unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.base.name, "basalt");
        assert_eq!(config.theme("basalt").accent, Color::Red);
    }
}
