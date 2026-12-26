#!/bin/sh
# Install or update Tunecraft's `tune` command on Linux:
#
#   curl -fsSL https://raw.githubusercontent.com/ghimiresdp/tunecraft/main/scripts/install.sh | sh
#
# It downloads the latest release, checks it against the release's checksums and
# puts it in /usr/local/bin, asking for your password through sudo if needed.
# Run it again to update; it does nothing if you already have that version.
#
# Environment variables:
#   TUNE_VERSION      release to install, e.g. v0.1.0 (default: the latest)
#   TUNE_INSTALL_DIR  folder to install into (default: /usr/local/bin, because
#                     sudo often does not search folders in your home)
set -eu

REPO="https://github.com/ghimiresdp/tunecraft"

say() { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

download() { curl -fsSL --proto '=https' --retry 3 "$@"; }

# The latest release's page redirects to its tag. Unlike the GitHub API, this
# has no hourly limit.
latest_tag() {
    url="$(download -o /dev/null -w '%{url_effective}' "$REPO/releases/latest")" ||
        die "could not reach $REPO/releases"
    case "${url##*/}" in
    v[0-9]*) printf '%s\n' "${url##*/}" ;;
    *) die "there is no release yet; see $REPO/releases" ;;
    esac
}

# Runs a command as root, unless the install folder is writable anyway.
as_owner() {
    if [ -w "$dir" ]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    elif command -v doas >/dev/null 2>&1; then
        doas "$@"
    else
        die "$dir is not writable; run this as root or set TUNE_INSTALL_DIR"
    fi
}

# Everything is in a function called on the last line, so that a download cut
# off halfway runs nothing.
main() {
    [ "$(uname -s)" = Linux ] || die "Tunecraft only runs on Linux"
    case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "there is no binary for $(uname -m); use \`cargo install tunecraft\`" ;;
    esac
    for tool in curl tar sha256sum; do
        command -v "$tool" >/dev/null 2>&1 || die "this script needs \`$tool\`"
    done

    dir="${TUNE_INSTALL_DIR:-/usr/local/bin}"
    tag="${TUNE_VERSION:-}"
    [ -n "$tag" ] || tag="$(latest_tag)"
    tag="v${tag#v}"

    old=""
    if [ -e "$dir/tune" ]; then
        # Other programs could be called `tune` too; do not replace those.
        grep -q tunecraft "$dir/tune" ||
            die "$dir/tune is not Tunecraft; set TUNE_INSTALL_DIR to another folder"
        old="$("$dir/tune" --version 2>/dev/null || true)"
        old="${old#tune }"
    fi
    if [ "$old" = "${tag#v}" ]; then
        say "Tunecraft $old is already installed in $dir"
        exit 0
    fi

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    archive="tunecraft-$tag-linux-$arch.tar.gz"
    say "Downloading Tunecraft ${tag#v} for $arch"
    download -o "$tmp/$archive" "$REPO/releases/download/$tag/$archive" ||
        die "could not download $archive; is $tag listed on $REPO/releases?"
    download -o "$tmp/SHA256SUMS" "$REPO/releases/download/$tag/SHA256SUMS" ||
        die "could not download the checksums of $tag"

    grep -F "  $archive" "$tmp/SHA256SUMS" >"$tmp/expected" ||
        die "the checksums of $tag do not list $archive"
    (cd "$tmp" && sha256sum -c expected >/dev/null 2>&1) ||
        die "$archive does not match its checksum; nothing was installed"
    tar -xzf "$tmp/$archive" -C "$tmp" tune

    [ -d "$dir" ] || mkdir -p "$dir" 2>/dev/null || as_owner mkdir -p "$dir"
    [ -w "$dir" ] || say "Installing into $dir, which needs root"
    # Copy next to the old binary and rename, so that `tune` is never half
    # written and an update works while it runs.
    as_owner install -m 755 "$tmp/tune" "$dir/.tune.new"
    as_owner mv -f "$dir/.tune.new" "$dir/tune"

    if [ -n "$old" ]; then
        say "Updated Tunecraft from $old to ${tag#v} in $dir"
    else
        say "Installed Tunecraft ${tag#v} in $dir"
    fi

    found="$(command -v tune || true)"
    if [ -z "$found" ]; then
        warn "$dir is not on your PATH; add it, or run $dir/tune"
    elif [ "$found" != "$dir/tune" ]; then
        warn "\`tune\` still runs $found, which comes first on your PATH"
    else
        say "Run \`tune\` to start"
    fi
}

main
