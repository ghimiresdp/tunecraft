# Tunecraft

Tune your Linux system from one place: zram, sysctl, I/O, CPU and more.
Preview every change as a diff, apply it safely, revert in one step.

Tunecraft has a CLI for scripts and servers and a TUI for interactive use. A
GUI can come later on the same core.

For every setting it shows the **running** value, the value **saved** for the
next boot (and which file sets it), the **default**, and a **recommendation**
for this machine. It warns when another config file overrides it.

> **Status:** early development. The memory module (swappiness, cache
> pressure, dirty-page limits, swap read-ahead) works on systemd distros;
> other init systems are detected and shown read-only. See the roadmap in
> [ARCHITECTURE.md](ARCHITECTURE.md).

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

In the TUI, press Enter on a setting to open a dialog, type a new value, and
save with Enter or the Save button; Esc or Cancel closes it. Tab and the mouse
work too. Saving works like `tune set`: it applies now, is kept across reboots,
and takes a snapshot first. If you are not root, `sudo` asks for your password.

Every command takes `--json`. Diffs are coloured on a terminal; `--color
always|never` overrides that, and `NO_COLOR` turns it off. `--root <dir>` runs
against a copy of a system (for example a test fixture) instead of `/`; it needs
no root and only prints the commands it would run.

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
