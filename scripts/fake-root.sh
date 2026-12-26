#!/usr/bin/env bash
# Make a fake root folder for `tune --root`, from a test fixture or from the
# files Tunecraft reads on this machine. Run with --help for the options.

set -euo pipefail

readonly MARKER=".tunecraft-fake-root"

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fixtures="$repo/crates/core/tests/fixtures"
dir="$repo/tmp/fake"
fixture="ubuntu-zram"
from_host=false

usage() {
    cat <<EOF
Usage: scripts/fake-root.sh [OPTIONS] [DIR]

Make a fake root for \`tune --root DIR\` (default DIR: ./tmp/fake). Running it
again resets DIR, but only a DIR this script made: any other folder is left
alone.

Options:
  -f, --fixture NAME  Copy the test fixture NAME (default: $fixture)
      --host          Copy the files Tunecraft reads from this machine
                      instead. Reads only; needs no root and changes nothing
                      here
  -l, --list          List the fixtures
  -h, --help          Show this help
EOF
}

say() { printf '==> %s\n' "$*"; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

list_fixtures() {
    find "$fixtures" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | sort
}

while (($#)); do
    case "$1" in
    -f | --fixture)
        (($# >= 2)) || die "$1 needs a fixture name (see --list)"
        fixture="$2"
        shift 2
        ;;
    --host) from_host=true && shift ;;
    -l | --list) list_fixtures && exit 0 ;;
    -h | --help) usage && exit 0 ;;
    -*) die "unknown option \`$1\` (see --help)" ;;
    *) dir="$1" && shift ;;
    esac
done

# Reset DIR, refusing any folder this script did not make.
prepare_dir() {
    if [[ -e "$dir" ]]; then
        [[ -d "$dir" ]] || die "$dir exists and is not a folder"
        if [[ -n "$(ls -A "$dir")" && ! -e "$dir/$MARKER" ]]; then
            die "$dir is not empty and was not made by this script; pick another DIR"
        fi
        rm -rf -- "$dir"
    fi
    mkdir -p -- "$dir"
    dir="$(cd "$dir" && pwd)"
    echo "Made by scripts/fake-root.sh; safe to delete." >"$dir/$MARKER"
}

from_fixture() {
    cp -R "$fixtures/$fixture/." "$dir/"
}

# Copy one file's contents to the same path under DIR. Uses `cat`, which
# reads /proc files correctly, and follows symlinks. Skips missing files.
copy_file() {
    local src="$1"
    [[ -f "$src" ]] || return 0
    if [[ ! -r "$src" ]]; then
        printf 'warning: cannot read %s; skipped\n' "$src" >&2
        return 0
    fi
    mkdir -p -- "$dir$(dirname "$src")"
    cat -- "$src" >"$dir$src"
}

# Copy every regular file directly in a folder.
copy_folder() {
    local src="$1" file
    [[ -d "$src" ]] || return 0
    mkdir -p -- "$dir$src"
    for file in "$src"/*; do
        copy_file "$file"
    done
}

# Recreate a path Tunecraft only tests for existence, as an empty file or
# folder like the original.
mark() {
    local src="$1"
    if [[ -d "$src" ]]; then
        mkdir -p -- "$dir$src"
    elif [[ -e "$src" ]]; then
        mkdir -p -- "$dir$(dirname "$src")"
        : >"$dir$src"
    fi
}

from_host() {
    local link

    # Merged /usr: keep /lib -> usr/lib and friends, so /lib/sysctl.d is
    # /usr/lib/sysctl.d as on the real system. Links stay inside DIR.
    local target
    for link in /bin /sbin /lib /lib64; do
        target="$(readlink "$link")" || continue
        # Only relative links: an absolute one would point out of DIR.
        [[ "$target" != /* ]] || continue
        mkdir -p -- "$dir/$target"
        ln -s -- "$target" "$dir$link"
    done

    # Platform: distribution, init system, device manager.
    copy_file /etc/os-release
    copy_file /usr/lib/os-release
    copy_file /proc/1/comm
    mark /run/systemd/system
    mark /run/openrc
    mark /run/udev
    mark /sbin/mdev

    # About: kernel, memory, swap, zram tools.
    copy_file /proc/sys/kernel/arch
    copy_file /proc/sys/kernel/osrelease
    copy_file /proc/meminfo
    copy_file /proc/swaps
    for link in \
        /usr/lib/systemd/system-generators/zram-generator \
        /lib/systemd/system-generators/zram-generator \
        /usr/sbin/zramswap /sbin/zramswap \
        /usr/bin/init-zram-swapping /bin/init-zram-swapping \
        /usr/bin/systemd-swap /etc/systemd/swap.conf \
        /usr/sbin/zram-init /sbin/zram-init \
        /usr/bin/zramen; do
        mark "$link"
    done

    # zram: the running device, and the config that sets it up at boot. The
    # kernel command line can turn it off; keep only that part of it.
    copy_file /sys/block/zram0/disksize
    copy_file /sys/block/zram0/comp_algorithm
    grep -oE '(^| )systemd\.zram[^ ]*' /proc/cmdline >"$dir/proc/cmdline" || true
    for link in /usr/lib /usr/local/lib /etc /run; do
        copy_file "$link/systemd/zram-generator.conf"
        copy_folder "$link/systemd/zram-generator.conf.d"
    done

    # fstrim: its timer, what enables it, and which disks support TRIM.
    mark /run/systemd/container
    for link in /etc /run /usr/local/lib /usr/lib /lib; do
        link+=/systemd/system
        copy_file "$link/fstrim.timer"
        # A masked unit links to /dev/null, which reads as an empty file.
        [[ "$(readlink "$link/fstrim.timer")" != /dev/null ]] ||
            mark "$link/fstrim.timer"
        for target in "$link"/*.{wants,requires,upholds}; do
            mark "$target/fstrim.timer"
        done
    done
    for link in /sys/block/*; do
        copy_file "$link/queue/discard_max_bytes"
    done

    # Settings: running values, and the config files that set them at boot.
    for link in swappiness vfs_cache_pressure dirty_background_ratio \
        dirty_ratio page-cluster; do
        copy_file "/proc/sys/vm/$link"
    done
    for link in /etc/sysctl.d /run/sysctl.d /usr/local/lib/sysctl.d \
        /usr/lib/sysctl.d /lib/sysctl.d; do
        # Through a merged-/usr link the folder is already copied.
        [[ -e "$dir$link" ]] || copy_folder "$link"
    done
    copy_file /etc/sysctl.conf

    # Tunecraft's own state, if it has changed this machine before.
    copy_file /etc/tunecraft/state.toml
    if [[ -d /var/lib/tunecraft/snapshots ]]; then
        mkdir -p -- "$dir/var/lib/tunecraft"
        cp -R /var/lib/tunecraft/snapshots "$dir/var/lib/tunecraft/" ||
            printf 'warning: could not copy every snapshot\n' >&2
    fi
}

if ! $from_host && [[ ! -d "$fixtures/$fixture" ]]; then
    die "no fixture named $fixture; there are: $(list_fixtures | paste -sd ' ')"
fi
prepare_dir
if $from_host; then
    say "Copying the files Tunecraft reads on this machine into $dir"
    from_host
else
    say "Copying fixture $fixture into $dir"
    from_fixture
fi

rel="${dir#"$repo"/}"
say "Fake root ready: $rel"
cat <<EOF
    cargo run -- --root $rel info
    cargo run -- --root $rel status
    cargo run -- --root $rel set memory.swappiness=180 --dry-run
EOF
