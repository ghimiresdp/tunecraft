# Tunecraft

Tune your Linux system from one place: zram, sysctl, I/O, CPU and more.
Preview every change as a diff, apply it safely, revert in one step.

![The Tunecraft TUI: memory settings with their current, saved, default and recommended values](docs/images/main.png)

Tunecraft has a CLI for scripts and servers and a TUI for interactive use. A
GUI can come later on the same core.

For every setting it shows the **running** value, the value **saved** for the
next boot (and which file sets it), the **default**, and a **recommendation**
for this machine. It warns when another config file overrides it.

> [!WARNING]
>
> **Tunecraft is in active development, and some features may be broken or
> incomplete.** Commands, file formats and settings can still change between
> releases. Preview changes with `--dry-run`, and try it on a test machine or VM
> before using it on a system you depend on.

What works today: the memory module (swappiness, cache pressure, dirty-page
limits, swap read-ahead) on distros with systemd. Other init systems are
detected and shown read-only. The roadmap in
[ARCHITECTURE.md](ARCHITECTURE.md#roadmap) lists what comes next.

## Installation

This installs the latest release, or updates to it, on any x86_64 or arm64
Linux. It needs no Rust:

```sh
curl -fsSL https://raw.githubusercontent.com/ghimiresdp/tunecraft/main/scripts/install.sh | sh
```

[The script](scripts/install.sh) downloads a static binary, checks it against
the release's SHA-256 checksums and puts it in `/usr/local/bin`, where `sudo`
finds it too. `sudo` asks for your password if that folder needs root. Two
variables change what it does:

```sh
# a certain version, in another folder
curl -fsSL https://raw.githubusercontent.com/ghimiresdp/tunecraft/main/scripts/install.sh |
  TUNE_VERSION=v0.1.0 TUNE_INSTALL_DIR=~/.local/bin sh
```

You can also download the archive for your machine from the
[releases](https://github.com/ghimiresdp/tunecraft/releases) yourself, or build
the crate with Rust 1.88+:

```sh
cargo install tunecraft
```

`sudo` often does not search `~/.cargo/bin` or `~/.local/bin`. If `sudo tune`
is not found, use `sudo "$(command -v tune)"`; the TUI does this by itself.

To uninstall, run `sudo rm /usr/local/bin/tune`. That keeps the settings you
changed. If you want the old values back, first undo your changes with
`sudo tune revert <id>`; `tune snapshots` lists the ids.

## Usage

Tunecraft installs one command, `tune`. (Not to be confused with Red Hat's
`tuned` daemon and `tuned-adm`, which are unrelated.)

```sh
tune                                   # TUI
tune status                            # all settings
tune get memory.swappiness             # one setting, with help text
tune set memory.swappiness=180 --dry-run
sudo tune set memory.swappiness=180 memory.page_cluster=0
sudo tune apply                        # re-apply managed settings, fix drift
tune snapshots
tune revert --dry-run                  # preview the undo as a diff
sudo tune revert                       # undo the last change
tune info                              # system, zram, version (alias: about)
```

In the TUI, press Enter on a setting or double-click it to open a dialog, type a
new value, and save with Enter or the Save button; Esc or Cancel closes it.
Saving works like `tune set`: it applies now, is kept across reboots, and takes
a snapshot first. If you are not root, `sudo` asks for your password.

![The dialog that changes a setting, with Save and Cancel buttons](docs/images/edit-dialog.png)

Every command takes `--json`. Diffs and the TUI are coloured on a terminal;
`--color always|never` overrides that, and `NO_COLOR` turns it off. `--root <dir>` runs
against a copy of a system (for example a test fixture) instead of `/`; it needs
no root and only prints the commands it would run.

### Themes

The TUI has its own copper theme by default. To change it, press
`t` or click the theme button at the top right: moving through the list previews
each theme, and saving keeps it. `tune --theme <name>` uses one just once.

![The theme picker previewing the quartz theme](docs/images/theme-picker.png)

![Eight of the themes side by side](docs/images/themes.png)

| Theme              | Look                                           |
| ------------------ | ---------------------------------------------- |
| `tunecraft`        | Dark slate with copper and blue (the default)  |
| `basalt`           | Dark slate with steel blue                     |
| `quartz`           | Deep plum with rose                            |
| `catppuccin-mocha` | [Catppuccin](https://catppuccin.com) Mocha     |
| `gruvbox-dark`     | [Gruvbox](https://github.com/morhetz/gruvbox)  |
| `nord`             | [Nord](https://www.nordtheme.com)              |
| `high-contrast`    | Bright text and yellow on black                |
| `terminal`         | Your terminal's own colours                    |
| `mono`             | No colours; also used when `NO_COLOR` is set   |

The choice is saved in `~/.config/tunecraft/config.toml`, where you can also
change some of the colours:

```toml
theme = "basalt"

[colors]             # optional; colour names or #rrggbb
accent = "#e6aa4b"
background = "reset" # keep the terminal's background
```

The colours are `background`, `text`, `muted`, `border`, `accent`, `on_accent`,
`secondary`, `inactive`, `on_inactive`, `success`, `warning` and `error`.
`--theme` ignores this file. Terminals that do not set `COLORTERM=truecolor` get the nearest of
256 colours.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
scripts/fake-root.sh             # fake root in ./tmp/fake; --host copies yours
cargo run -- --root tmp/fake status
```

Requires Rust 1.88+. To try a build on a real system, `scripts/vm-install.sh`
installs it in a Multipass VM. See [CONTRIBUTING.md](CONTRIBUTING.md) for the
prerequisites, the VM workflow and how to send changes, and
[ARCHITECTURE.md](ARCHITECTURE.md) for the design.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
