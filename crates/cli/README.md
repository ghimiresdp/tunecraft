# Tunecraft

Tune your Linux system from one place: zram, sysctl, I/O, CPU and more.
Preview every change as a diff, apply it safely, revert in one step.

![The Tunecraft TUI: memory settings with their current, saved, default and recommended values](https://raw.githubusercontent.com/ghimiresdp/tunecraft/main/docs/images/main.png)

> **Status:** early development. The memory module (swappiness, cache
> pressure, dirty-page limits, swap read-ahead) works on systemd distros;
> other init systems are detected and shown read-only.

## Install

This crate installs one command, `tune`:

```sh
cargo install tunecraft
```

Prebuilt binaries and an install script that needs no Rust are described in the
[README on GitHub](https://github.com/ghimiresdp/tunecraft#installation).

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

## License

Licensed under the Apache License, Version 2.0.
