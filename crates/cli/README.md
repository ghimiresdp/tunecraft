# Tunecraft

[![CI](https://github.com/ghimiresdp/tunecraft/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ghimiresdp/tunecraft/actions/workflows/ci.yml)
[![Release](https://github.com/ghimiresdp/tunecraft/actions/workflows/release.yml/badge.svg?event=push)](https://github.com/ghimiresdp/tunecraft/actions/workflows/release.yml)

Tune your Linux system from one place: zram, sysctl, I/O, CPU and more.
Preview every change as a diff, apply it safely, revert in one step.

![The Tunecraft TUI: memory settings with their current, saved, default and recommended values](https://raw.githubusercontent.com/ghimiresdp/tunecraft/main/docs/images/main.png)

> **Warning:** Tunecraft is in active development, and some features may be
> broken or incomplete. Preview changes with `--dry-run`, and try it on a test
> machine or VM before using it on a system you depend on.

What works today, on distros with systemd:

- **Memory:** swappiness, cache pressure, dirty-page limits, swap read-ahead.
- **zram:** size, compression and swap priority, through
  [zram-generator](https://github.com/systemd/zram-generator).
- **fstrim:** the weekly TRIM that keeps SSDs fast, on or off.

Other init systems are detected and shown read-only.

## Install

This crate installs one command, `tune`:

```sh
cargo install tunecraft
```

Prebuilt binaries and an install script that needs no Rust are described in the
[README on GitHub](https://github.com/ghimiresdp/tunecraft#installation).

## Uninstall

```sh
cargo uninstall tunecraft
```

**This does not restore the settings you changed.** To put the old values back,
run this **before** you uninstall. It shows the changes and asks first.

```sh
sudo "$(command -v tune)" revert --all
```

## Usage

```sh
tune                                   # TUI
tune status                            # all settings
tune get memory.swappiness             # one setting, with help text
tune set memory.swappiness=180 --dry-run
```

Changing a setting needs root. `sudo` often does not search `~/.cargo/bin`, so
give it the full path. The TUI does this by itself.

```sh
sudo "$(command -v tune)" set memory.swappiness=180
sudo "$(command -v tune)" revert       # undo the last change
```

See the [full documentation](https://github.com/ghimiresdp/tunecraft#readme) for
every command, the themes and how to contribute.

## Contributing

Bug reports, ideas and pull requests are very welcome. Please see
[Contributing](https://github.com/ghimiresdp/tunecraft#contributing) on GitHub.

## License

Licensed under the Apache License, Version 2.0.
