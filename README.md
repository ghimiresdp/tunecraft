# Tunecraft

[![CI](https://github.com/ghimiresdp/tunecraft/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ghimiresdp/tunecraft/actions/workflows/ci.yml)
[![Release](https://github.com/ghimiresdp/tunecraft/actions/workflows/release.yml/badge.svg?event=push)](https://github.com/ghimiresdp/tunecraft/actions/workflows/release.yml)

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

What works today, on distros with systemd:

- **Memory:** swappiness, cache pressure, dirty-page limits, swap read-ahead.
- **zram:** size, compression and swap priority, through
  [zram-generator](https://github.com/systemd/zram-generator).
- **fstrim:** the weekly TRIM that keeps SSDs fast, on or off.

Other init systems are detected and shown read-only. The roadmap in
[ARCHITECTURE.md](ARCHITECTURE.md#roadmap) lists what comes next.

## Installation

This installs the latest release, or updates to it, on any x86_64 or arm64
Linux. It needs no Rust:

```sh
curl -fsSL https://github.com/ghimiresdp/tunecraft/releases/latest/download/install.sh | sh
```

[The script](scripts/install.sh) downloads a static binary, checks it against
the release's SHA-256 checksums and puts it in `/usr/local/bin`, where `sudo`
finds it too. `sudo` asks for your password if that folder needs root. Two
variables change what it does:

```sh
# a certain version, in another folder
curl -fsSL https://github.com/ghimiresdp/tunecraft/releases/latest/download/install.sh |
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

### Uninstall

```sh
sudo tune uninstall                    # remove Tunecraft, keep your settings
sudo tune uninstall --revert           # also put the old values back
```

Both show what they will do and ask first; `--dry-run` only shows it.

> [!WARNING]
>
> **Without `--revert`, your settings are not restored.** They stay active, also
> after a reboot. The snapshots are kept too, so you can still install Tunecraft
> again and use `--revert` later.

`--revert` undoes all changes at once, back to the values from before Tunecraft
first changed them. Then it deletes the snapshots, so this cannot be undone.

The theme you saved stays in `~/.config/tunecraft`. Version 0.2.0 and older have
no `tune uninstall` or `tune revert --all`; update first.

**If you installed with cargo**, `tune uninstall` only tells you to use cargo
instead. That does not restore your settings either, so put the old values back
first if you want them:

```sh
sudo "$(command -v tune)" revert --all
cargo uninstall tunecraft
```

If you already deleted `tune` and cannot install it again, delete the files it
wrote and reboot:

```sh
sudo rm -f /etc/sysctl.d/99-tunecraft.conf \
  /etc/tmpfiles.d/tunecraft.conf \
  /etc/systemd/zram-generator.conf.d/99-tunecraft.conf \
  /etc/tunecraft/state.toml
```

This does not cover fstrim, which has no file of its own. If you changed it, set
it back with `sudo systemctl enable --now fstrim.timer`, or `disable` instead of
`enable`.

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
sudo tune set zram.size=8G zram.algorithm=zstd
sudo tune set fstrim.enabled=on
tune snapshots
tune revert --dry-run                  # preview the undo as a diff
sudo tune revert                       # undo the last change
sudo tune revert --all                 # undo all changes
tune info                              # system, zram, version (alias: about)
sudo tune uninstall                    # see Uninstall above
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

### zram

zram is swap that is kept compressed in memory. Tunecraft sets up `/dev/zram0`
through systemd's zram-generator, the `zram-generator` package
(`systemd-zram-generator` on Debian and Ubuntu).

```sh
sudo tune set zram.size=8G             # or 512M; `off` removes the device
sudo tune set zram.algorithm=zstd      # lz4 and lzo-rle are faster
sudo tune set zram.priority=100        # higher than swap on a disk
```

The settings go to a file of their own,
`/etc/systemd/zram-generator.conf.d/99-tunecraft.conf`; a config you wrote
yourself is not changed. To apply them, Tunecraft restarts the device, which
first moves everything in it back into memory. If that would not fit, the
running device is left alone and the new settings apply at the next boot.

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

## Contributing

Tunecraft is a young project, and help is very welcome. If you find it useful,
please consider contributing; you do not need to write Rust to make a
difference:

- **Try it on your distro** and
  [report what breaks](https://github.com/ghimiresdp/tunecraft/issues/new/choose)
  or is confusing. Reports from distros other than Ubuntu help most.
- **Suggest a setting or module** you miss, or a better recommendation for an
  existing one, ideally with a link to the reasoning behind it.
- **Improve the docs**, even if it is only a typo.
- **Pick something from the [roadmap](ARCHITECTURE.md#roadmap)**, or fix a bug.
  For larger changes, please open an issue first, so we can agree on the
  approach before you spend time on it.

Thank you to everyone who reports, tests, reviews or sends a change.

### Notes for developers

```sh
git clone https://github.com/ghimiresdp/tunecraft.git
cd tunecraft
scripts/fake-root.sh             # fake root in ./tmp/fake; --host copies yours
cargo run -- --root tmp/fake     # the TUI on it; add `status` etc. for the CLI
```

- You need Linux and Rust 1.88+. With `--root`, `tune` works on a copy of a
  system: it needs no root and cannot change your machine.
- The code is three crates: `core` (settings, planning, applying), `tui` and
  `cli`. Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing `core`.
- Modules only read the system and return what they want changed. They never
  write files or run programs themselves, which keeps every change
  previewable, tested and reversible.
- To try a build on a real system, `scripts/vm-install.sh` installs it in a
  Multipass VM.
- Before opening a pull request, run what CI runs:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```

[CONTRIBUTING.md](CONTRIBUTING.md) has the details: prerequisites, testing in a
VM and how to send a change. Please report security problems privately, as
[SECURITY.md](SECURITY.md) describes.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
