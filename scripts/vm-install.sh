#!/usr/bin/env bash
# Build `tune` from this checkout and install it in a Multipass test VM.
#
# See CONTRIBUTING.md ("Testing in a VM") for the prerequisites and a test
# checklist. Run with --help for the options.

set -euo pipefail

readonly DEFAULT_IMAGE="26.04"
readonly GUEST_BIN="/usr/local/bin/tune"

vm="${TUNE_VM:-tune-test}"
image="${TUNE_VM_IMAGE:-$DEFAULT_IMAGE}"
create=false
fresh=false
profile=release

usage() {
    cat <<EOF
Usage: scripts/vm-install.sh [OPTIONS]

Build \`tune\` from this checkout and install it as $GUEST_BIN in a
Multipass VM. The binary it replaces is kept as $GUEST_BIN.old.

Options:
  -n, --name NAME   VM to install into (default: \$TUNE_VM or tune-test)
      --create      Create the VM first if it does not exist: Ubuntu
                    \$TUNE_VM_IMAGE (default $DEFAULT_IMAGE) with zram, plus a
                    Multipass snapshot named "clean" for --fresh
      --fresh       Restore the VM's "clean" snapshot before installing, so
                    the test starts from an untouched system
      --debug       Install a debug build instead of a release build
  -h, --help        Show this help
EOF
}

say() { printf '==> %s\n' "$*"; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

while (($#)); do
    case "$1" in
    -n | --name)
        (($# >= 2)) || die "$1 needs a VM name"
        vm="$2"
        shift 2
        ;;
    --create) create=true && shift ;;
    --fresh) fresh=true && shift ;;
    --debug) profile=debug && shift ;;
    -h | --help) usage && exit 0 ;;
    *) die "unknown option \`$1\` (see --help)" ;;
    esac
done

command -v multipass >/dev/null ||
    die "multipass not found; install it with \`sudo snap install multipass\`"
command -v cargo >/dev/null || die "cargo not found; install Rust from https://rustup.rs"
[[ "$(uname -s)" == Linux ]] ||
    die "the VM runs a Linux build of this checkout, so build on Linux"

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo"

# Prints the VM's state (Running, Stopped, ...), or nothing if it does not exist.
vm_state() {
    local info
    info="$(multipass info "$vm" --format csv 2>/dev/null)" || return 0
    awk -F, 'NR == 2 { print $2 }' <<<"$info"
}

has_clean_snapshot() {
    multipass info "$vm.clean" >/dev/null 2>&1
}

create_vm() {
    say "Creating VM $vm (Ubuntu $image)"
    multipass launch "$image" --name "$vm" --cpus 2 --memory 4G --disk 10G
    say "Installing zram in $vm"
    multipass exec "$vm" -- sudo apt-get update -q
    multipass exec "$vm" -- sudo DEBIAN_FRONTEND=noninteractive \
        apt-get install -y -q systemd-zram-generator
    say "Taking snapshot $vm.clean"
    multipass stop "$vm"
    multipass snapshot "$vm" --name clean \
        --comment "Fresh Ubuntu $image with zram, before Tunecraft"
    multipass start "$vm"
}

state="$(vm_state)"
if [[ -z "$state" ]]; then
    $create || die "no VM named $vm; pass --create to make one, or --name to pick another"
    create_vm
elif $fresh; then
    has_clean_snapshot ||
        die "$vm has no snapshot named \"clean\" to restore (see \`multipass list --snapshots\`)"
    say "Restoring $vm.clean"
    multipass stop "$vm"
    multipass restore --destructive "$vm.clean"
    multipass start "$vm"
elif [[ "$state" != Running ]]; then
    say "Starting $vm ($state)"
    multipass start "$vm"
fi

host_arch="$(uname -m)"
guest_arch="$(multipass exec "$vm" -- uname -m)"
[[ "$host_arch" == "$guest_arch" ]] ||
    die "$vm is $guest_arch but this machine builds $host_arch"

# The binary links against the host's glibc, so the guest's must not be older.
# Prints nothing where there is no glibc (a musl host builds static binaries).
glibc_version() {
    { "$@" ldd --version 2>/dev/null || true; } | awk 'NR == 1 && tolower($0) ~ /libc/ { print $NF }'
}
host_glibc="$(glibc_version)"
guest_glibc="$(glibc_version multipass exec "$vm" --)"
if [[ -n "$host_glibc" && -n "$guest_glibc" ]] &&
    [[ "$(printf '%s\n%s\n' "$host_glibc" "$guest_glibc" | sort -V | head -n1)" != "$host_glibc" ]]; then
    die "$vm has glibc $guest_glibc, older than this machine's $host_glibc; use a newer image"
fi

say "Building tune ($profile)"
build=(cargo build --locked --bin tune --message-format=json-render-diagnostics)
[[ "$profile" == release ]] && build+=(--release)
# Ask cargo where it put the binary: CARGO_TARGET_DIR or `build.target-dir`
# can move it out of ./target, which may still hold an older build.
binary="$("${build[@]}" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n1)"
[[ -n "$binary" && -x "$binary" ]] || die "cargo did not say where it built tune"

commit="$(git -C "$repo" describe --always --dirty 2>/dev/null || echo unknown)"
staged="/home/ubuntu/tune-$commit"

say "Installing $commit into $vm"
# Through stdin: the Multipass snap cannot read files outside the home folder.
multipass transfer - "$vm:$staged" <"$binary"
multipass exec "$vm" -- bash -c "
    set -e
    if [[ -e $GUEST_BIN ]]; then sudo cp -p $GUEST_BIN $GUEST_BIN.old; fi
    sudo install -m 0755 '$staged' $GUEST_BIN
    rm -f '$staged'
"

version="$(multipass exec "$vm" -- "$GUEST_BIN" --version)"
say "Installed $version ($commit) as $GUEST_BIN in $vm"
echo "    Open a shell there with: multipass shell $vm"
