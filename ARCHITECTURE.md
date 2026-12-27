# Architecture

## Crates

| Crate                            | Role                                                                            |
| -------------------------------- | ------------------------------------------------------------------------------- |
| `crates/core` (`tunecraft-core`) | Model, modules, init-system backends, planner, executor, snapshots. No UI code. |
| `crates/cli` (`tunecraft`)       | Installs the `tune` binary. Subcommands with clap; no subcommand opens the TUI. |
| `crates/tui` (`tunecraft-tui`)   | ratatui interface, used by the binary.                                          |
| _later_ `crates/helper`          | Root D-Bus service with polkit, so a GUI never runs as root.                    |

## Flow

```mermaid
flowchart TD
    read["Module::read"] --> setting["SettingState<br/>current / saved / default /<br/>recommended / conflicts"]

    changes(["changes"]) --> state

    subgraph plan ["planner::plan"]
        state["State<br/>wanted values"]
        intent["Intent<br/>Sysctl, Sysfs, Service, Zram<br/>(init-neutral)"]
        op["Op<br/>WriteFile, RemoveFile,<br/>WriteKernelParam,<br/>SetService, SetZram"]
        result["Plan"]
        state -->|"Module::intents"| intent
        intent -->|"Backend::lower"| op
        op -->|"drop no-op ops"| result
    end

    result --> validate

    subgraph apply ["executor::apply"]
        validate --> snapshot --> run["run ops"]
        run -.->|"on error"| rollback["roll back"]
    end
```

Rules that keep this extensible:

- **Modules never touch the system.** They read through `Ctx` and the backend,
  and return `Intent`s. Tests run them against fixture folders.
- **The state file is the source of truth.** `/etc/tunecraft/state.toml` holds
  every managed value; the files Tunecraft owns are rendered from it in full, so
  `apply` is idempotent and a state file can be copied to other machines.
- **Ops are data.** A plan can be printed, serialized (`--json`), validated
  against an allowlist of paths and services, and snapshotted before it runs.
  The future root helper will accept the same ops and run the same validation.
- **Frontends only call core.** CLI, TUI and a future GUI share every rule.

## Init systems

For now, Tunecraft's features target systemd, which nearly all mainstream
distros use. We are open to supporting other init systems (OpenRC, runit, s6,
dinit) if enough people want Tunecraft on non-systemd systems.

To keep that possible, modules never call init tools or write init-specific
files. They ask for an outcome ("vm.swappiness = 180, kept across reboots";
"fstrim enabled"), and `platform::Backend` decides how to do it. Today the only
backend is systemd; adding another one should not require changing modules.
The steps are in the docs of `crates/core/src/platform/mod.rs`.

On a system without a backend, Tunecraft still reads every setting but refuses
to change any of them (`Error::NoBackend`).

## Services

A module names a service by its role (`Service::Fstrim`), and the backend knows
its real name. `Backend::service` works out from the unit files whether it is
installed, masked and started at boot. Whether it runs _now_ is not in any file
for a timer, so the backend asks `systemctl is-active`, the only program that
Tunecraft runs to read something. In a fake root that is unknown.

`Op::SetService` says both whether the service starts at boot and whether it
runs now, so a revert can also bring back one that was enabled but stopped.

- The executor checks the service afterwards and rolls back if it is not as
  planned. systemd skips a unit whose conditions are not met, for example in a
  container, and does not call that an error.
- A service that was masked or removed after Tunecraft started managing it is
  left out of the plan, with a note, so `tune apply` still does the rest.

## zram

The zram module works through zram-generator, which creates `/dev/zram0` at boot
from a main config file and drop-ins. Tunecraft writes one drop-in
(`zram::DROP_IN`) and works out what the merged config leads to, so it can show
the saved values and notice files that override it.

`Op::SetZram` is to that file what `WriteKernelParam` is to a sysctl file: it
makes the running device match. Restarting swap can go wrong, so:

- The plan leaves the restart out, with a note, when what is swapped to zram
  would not fit in available memory. The file is still written.
- The backend finishes the reset of the device itself if needed. The unit's own
  reset can fail with "busy" right after the swapoff, and `systemctl stop` does
  not report it.
- The executor compares the new device with the plan and rolls back if they
  differ. zram-generator only logs a warning for an algorithm that the kernel
  does not have.

## Undoing everything

`tune revert --all` and `tune uninstall --revert` do not replay the snapshots
one by one: `undo_all::plan` makes one list of ops, which the executor runs with
the usual validation, snapshot and rollback.

- Files that only Tunecraft writes are removed, whatever the snapshots say. A
  backend lists them by lowering no intents at all.
- Kernel values and services go back to the oldest snapshot of each one, but not
  further than the last time everything was undone. The user may have changed
  things by hand since then.
- What cannot be restored now, like a full zram or a masked service, becomes a
  note instead of an error, so it cannot block the rest.

`tune uninstall` deletes the snapshots, and then the program, only after that
succeeded.

## TUI apply

The TUI normally runs as a regular user. To save an edit, it suspends itself,
runs `sudo tune set k=v --yes`, and resumes. The root process plans again from
the requested changes, never from a plan file the user could edit, and
validates everything. As root, or with `--root <dir>`, no sudo is needed and the
TUI calls `executor::apply` itself.

## Roadmap

1. [x] Foundation: Ctx, platform detection, executor, snapshots, memory module,
       CLI, read-only TUI.
2. [ ] zram (done), fstrim (done), journald modules.
3. [x] TUI editing and the sudo handoff.
4. [ ] THP, I/O scheduler, CPU (read-only when TLP, power-profiles-daemon, tuned
       or auto-cpufreq is present), OOM.
5. [ ] Profiles (`export` / `apply -f`) and hardware-based recommendations.
6. [ ] Other init systems, if there is demand (OpenRC first: it covers Alpine,
       Gentoo, and Artix and Devuan with OpenRC).
7. [ ] Simple sysctl and sysfs settings defined in TOML files, D-Bus helper,
       GUI, kernel boot parameters.
