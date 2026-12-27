# Contributing to Tunecraft

Thanks for helping. This guide covers the tools you need, the checks a change
must pass, how to try a change on a real system without risking your own, and
how to send it.

## Prerequisites

- **Rust 1.88 or newer**, installed with [rustup](https://rustup.rs).
- **Linux**, for testing in a VM. The VM script builds `tune` on your machine
  and copies the binary in, so the host must be Linux on the same CPU
  architecture as the VM (x86_64 or arm64).
- **Hardware virtualisation (KVM)** for the VM. Check that `/dev/kvm` exists;
  if not, turn on VT-x or AMD-V in the firmware settings.
- **[Multipass](https://canonical.com/multipass)** to run Ubuntu VMs. On Linux
  it runs them with QEMU and KVM, which the snap brings along:

  ```sh
  sudo snap install multipass
  multipass version
  ```

The unit tests and fake-root runs need only Rust. The VM is for checking what
a fake root cannot: real `/proc/sys` writes, `systemd-sysctl` at boot, and
reboots.

## Checks

Every change must pass these, as the pull request template asks:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

GitHub Actions runs them on every pull request, along with `shellcheck` on the
scripts, a build with the oldest supported Rust and a packaging test of the
crates.

## Running against a fake root

`--root <dir>` runs `tune` against a copy of a system instead of `/`. It needs
no root and runs no programs, only prints them. Changes go to the copy.

[`scripts/fake-root.sh`](scripts/fake-root.sh) makes one in `./tmp/fake`,
which git ignores:

```sh
scripts/fake-root.sh                  # copy the ubuntu-zram test fixture
scripts/fake-root.sh -f fedora-zram   # another fixture (--list shows them)
scripts/fake-root.sh --host           # copy what Tunecraft reads here
scripts/fake-root.sh --host tmp/mine  # into another folder

cargo run -- --root tmp/fake status
cargo run -- --root tmp/fake set memory.swappiness=180 --dry-run
```

`--host` only reads, needs no root and changes nothing on the machine. It
copies the files Tunecraft reads and nothing else: `/etc/os-release`, the
`vm.*` values and a few other `/proc` files, every `sysctl.d` folder, the state
and config of zram, the fstrim timer, which disks support TRIM, and Tunecraft's
own state and snapshots if there are any. Paths that Tunecraft only checks for,
like `/run/systemd/system`, become empty placeholders.
`tune status` on the copy matches `tune status` on the machine, except that it
cannot tell whether a service is running and shows `-` for that.

Running the script again resets the folder. It only ever deletes a folder it
made, which it marks with a `.tunecraft-fake-root` file. The fixtures are
small on purpose: the tests use them, so a fixture fake root shows `-` for
values it leaves out.

## Testing in a VM

Use a real VM, not a container. `vm.*` sysctls are not namespaced, so in LXD,
Incus, Docker or systemd-nspawn `/proc/sys/vm` is either read-only or the
host's own kernel.

### Installing your build

[`scripts/vm-install.sh`](scripts/vm-install.sh) builds `tune` from your
checkout and installs it as `/usr/local/bin/tune` in a Multipass VM. The binary
it replaces is kept as `/usr/local/bin/tune.old`.

```sh
scripts/vm-install.sh --create   # first time: make the VM, then install
scripts/vm-install.sh            # after each change: rebuild and install
scripts/vm-install.sh --fresh    # reset the VM to untouched, then install
multipass shell tune-test        # open a shell in the VM
```

| Option | What it does |
| --- | --- |
| `-n`, `--name NAME` | VM to use. Default: `$TUNE_VM`, or `tune-test` |
| `--create` | Make the VM if it does not exist: Ubuntu `$TUNE_VM_IMAGE` (default `26.04`) with zram, 2 CPUs, 4 GiB of memory, 10 GiB of disk |
| `--fresh` | Restore the VM's `clean` snapshot first, throwing away all changes made in it |
| `--debug` | Install a debug build instead of a release build |

`--create` installs `systemd-zram-generator`, because Tunecraft's
recommendations depend on zram, and then takes a Multipass snapshot named
`clean`. That snapshot is what `--fresh` restores. If you made the VM yourself,
take one the same way:

```sh
multipass stop tune-test
multipass snapshot tune-test --name clean
multipass start tune-test
```

The script stops if the VM's CPU architecture differs from the host's, or if
its glibc is older than the host's, which the binary would not run on. In that
case use a newer image, for example `TUNE_VM_IMAGE=26.10`.

### What to check

Run these in the VM with `multipass shell tune-test`. Diffs are coloured
there. `multipass exec` sets `TERM=dumb`, which turns colour off.

1. **Dry run changes nothing.** `tune set memory.swappiness=180 --dry-run`
   prints a plan; afterwards `sysctl vm.swappiness` is unchanged and
   `/etc/sysctl.d/99-tunecraft.conf` does not exist.
2. **Apply.** After `sudo tune set memory.swappiness=180 memory.page_cluster=0`,
   `sysctl vm.swappiness vm.page-cluster` shows the new values and
   `tune status` marks them `*`.
3. **Reboot.** After `sudo reboot`, the values are still set and `tune status`
   shows them under SAVED.
4. **Drift.** After `sudo sysctl vm.swappiness=10`, `tune apply --dry-run`
   plans the fix and `sudo tune apply` makes it.
5. **Conflict.** After
   `echo 'vm.swappiness = 30' | sudo tee /etc/sysctl.d/99-zzz.conf`,
   `tune status` marks the setting `!` and `tune get memory.swappiness` names
   the file. Remove the file afterwards.
6. **Revert.** `tune revert --dry-run` shows the undo as a diff;
   `sudo tune revert` does exactly that. After a reboot the old values are
   still in place.

7. **zram.** `sudo tune set zram.size=1G zram.algorithm=zstd` changes what
   `zramctl` shows, also after a reboot; `sudo tune revert` brings the old
   device back. Try it with data in zram too, for example while a program that
   uses more memory than its limit runs under `systemd-run -p MemoryHigh=100M`.
8. **fstrim.** After `sudo tune set fstrim.enabled=off`,
   `systemctl status fstrim.timer` shows it disabled and inactive, also after a
   reboot; `sudo tune revert` turns it on again. After
   `sudo systemctl stop fstrim.timer`, `tune status` marks a managed timer `!`
   and `sudo tune apply` starts it.
9. **Revert everything.** After changing memory, zram and fstrim settings one
   by one, `sudo tune revert --all` puts all old values back, and
   `sudo tune revert` brings the changes back.
10. **Uninstall.** With those changes in place, `sudo tune uninstall` lists them
    as not restored and removes only the program. Install it again:
    `sudo tune uninstall --revert` puts all old values back and leaves no
    `/etc/tunecraft` or `/var/lib/tunecraft`.

Each `set`, `apply` and `revert` saves a snapshot of the old state in
`/var/lib/tunecraft/snapshots/`; `tune snapshots` lists them. When you are
done, `scripts/vm-install.sh --fresh` resets the whole VM.

### Other distributions

The script uses Ubuntu images only. For a distribution without systemd, like
the `alpine-openrc` fixture, make a VM with QEMU or virt-manager and copy in a
static build:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

## Sending a change

- Keep commits small and focused: each one does one thing and leaves the
  tests passing. A message like `feat(core): ...` or `fix(tui): ...` is
  welcome but not required.
- Update the README, this guide or `--help` text when behaviour changes.
- Open the pull request against `main` and fill in the template, including how
  you tested. Paste output such as the plan from `tune set ... --dry-run`.
- Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing modules, backends
  or the executor. Modules only read through `Ctx` and return intents; they
  never write files or run programs themselves.
- Report security problems privately, as [SECURITY.md](SECURITY.md) describes,
  not in a public issue.

## Releasing

For maintainers. The three crates share one version and are released together.

1. In the root [`Cargo.toml`](Cargo.toml), set the new version in
   `workspace.package.version` and in the `tunecraft-core` and `tunecraft-tui`
   dependencies. Run `cargo check` to update `Cargo.lock`, and merge the
   change into `main`.
2. Tag that commit and push the tag:

   ```sh
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

The [release workflow](.github/workflows/release.yml) then checks that the tag
matches the version, runs the checks above, builds static binaries for x86_64
and arm64, publishes the crates, creates the GitHub release with the binaries
and the install script, and runs that script. A version on crates.io can never
be replaced, only yanked. If a job fails, fix the cause and re-run the failed
jobs; crates that are already uploaded are skipped.

A tag with a suffix, such as `v0.2.0-rc.1`, becomes a pre-release, which the
install script does not pick unless asked.

### Before the first release

The workflow signs in to crates.io with
[trusted publishing](https://crates.io/docs/trusted-publishing), so the
repository stores no token. That can only be set up for crates that exist, so
the first version is uploaded by hand:

1. Make the repository public. The install script and the images in the crate's
   README do not work while it is private.
2. From an up-to-date `main`, run `cargo login`, then
   `cargo publish --workspace --dry-run`, then `cargo publish --workspace`.
3. On crates.io, open **Settings → Trusted Publishing** of `tunecraft`,
   `tunecraft-core` and `tunecraft-tui`, and add the GitHub repository
   `ghimiresdp/tunecraft` with the workflow file `release.yml`.
4. Tag the version as above. The workflow skips the uploaded crates and creates
   the GitHub release.
