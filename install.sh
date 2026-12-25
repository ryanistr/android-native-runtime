#!/usr/bin/env bash
# Install ANR for the current desktop user without sudo. Run from a checkout
# with `bash install.sh`, or remotely with `curl .../install.sh | bash`.
set -euo pipefail

die() { printf 'ANR: %s\n' "$*" >&2; exit 1; }

script_path=${BASH_SOURCE[0]:-}
script_dir=""
if [[ -n $script_path && -f $script_path ]]; then
    script_dir=$(cd "$(dirname "$script_path")" && pwd)
fi
source_dir=""
if [[ -n $script_dir && -f $script_dir/Cargo.toml && -d $script_dir/crates/launcher ]]; then
    source_dir=$script_dir
fi

[[ $EUID -ne 0 ]] || die "Run as your desktop user without sudo."
[[ -z ${CARGO_TARGET_DIR:-} || $CARGO_TARGET_DIR == /* ]] || die "Set CARGO_TARGET_DIR to an absolute directory."
[[ $HOME =~ ^/[a-zA-Z0-9_./-]+$ ]] || die "This installer requires a simple absolute HOME path."

prefix=$HOME/.local
root=$prefix/lib/android-native-runtime
share=${XDG_DATA_HOME:-$prefix/share}
targets=(
    "$prefix/bin/anr"
    "$prefix/bin/anr-window"
    "$prefix/bin/anr-launcher"
    "$prefix/bin/anr-su"
    "$share/applications/anr-launcher.desktop"
    "$share/icons/hicolor/scalable/apps/anr-launcher.svg"
)

case "${1:-install}" in
    --uninstall)
        for path in "${targets[@]}"; do
            if [[ -L $path && $(readlink "$path") == "$root/current/${path##*/}" ]]; then
                unlink "$path"
            fi
        done
        if [[ -f $root/.anr-install ]]; then
            rm -rf -- "$root"
        fi
        if command -v update-desktop-database >/dev/null 2>&1 && [[ -d $share/applications ]]; then
            update-desktop-database "$share/applications" >/dev/null 2>&1 || true
        fi
        echo "ANR removed from your application menu. Application data and profiles preserved."
        exit 0 ;;
    install|--check) ;;
    -h|--help)
        echo "Usage: bash install.sh [--check|--uninstall]"
        exit 0 ;;
    *) die "Usage: bash install.sh [--check|--uninstall]" ;;
esac

[[ $(uname -sm) == "Linux x86_64" ]] || die "Linux x86-64 required"
[[ ! -L $root ]] || die "Unexpected symlink at $root"
if [[ -e $root ]]; then
    [[ -f $root/.anr-install && ! -L $root/.anr-install ]] || die "Unmanaged installation at $root"
fi

distro=$(awk -F= '$1=="ID"{gsub(/"/,"",$2);print $2}' /etc/os-release 2>/dev/null || echo unknown)
echo "Host: ${distro:-unknown} $(uname -mr)"
grep -qw binder /proc/filesystems 2>/dev/null || echo "Note: Binder filesystem is not listed; Android boot needs it."
compgen -G '/dev/dri/renderD*' >/dev/null || echo "Note: No GPU render node found."

missing=()
for tool in cargo rustc cc git pkg-config curl tar desktop-file-validate aapt apksigner java sha256sum; do
    command -v "$tool" >/dev/null || missing+=("$tool")
done
if (( ${#missing[@]} )); then
    die "Missing: ${missing[*]}. See https://github.com/ryanistr/android-native-runtime/blob/main/docs/INSTALLATION.md"
fi
if ! printf 'extern int sqlite3_libversion_number(void); int main(void){return sqlite3_libversion_number();}' |
    cc -x c - -lsqlite3 -o /dev/null 2>/dev/null; then
    die "Install SQLite development libraries (sqlite3.pc / libsqlite3)."
fi
pkg-config --exists sdl3 || die "Install SDL3 development libraries (sdl3.pc)."
for optional in slirp4netns pkexec; do
    if ! command -v "$optional" >/dev/null 2>&1; then
        if [[ $optional == slirp4netns ]]; then
            echo "Note: slirp4netns is not on PATH; set ANR_RUNTIME_TOOLS_DIR=/path/to/usr (containing bin/slirp4netns and lib/) or install it before launching Android."
        else
            echo "Note: $optional is not on PATH; the first-time image mount prompt needs it."
        fi
    fi
done
if [[ -n ${ANR_RUNTIME_TOOLS_DIR:-} ]]; then
    [[ -x $ANR_RUNTIME_TOOLS_DIR/bin/slirp4netns ]] || die "ANR_RUNTIME_TOOLS_DIR lacks executable bin/slirp4netns"
fi
[[ ${1:-} != --check ]] || exit 0

for path in "${targets[@]}"; do
    if [[ -e $path || -L $path ]]; then
        [[ -L $path && $(readlink "$path") == "$root/current/${path##*/}" ]] || die "Will not replace $path"
    fi
done

mkdir -p "$root"
touch "$root/.anr-install"
work=$(mktemp -d "$root/build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT

version=""
label=""
if [[ -n $source_dir ]]; then
    if git -C "$source_dir" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        head=$(git -C "$source_dir" rev-parse HEAD)
        if [[ -z $(git -C "$source_dir" status --porcelain --untracked-files=all 2>/dev/null) ]]; then
            version=${head:0:16}
        else
            digest=$(
                {
                    git -C "$source_dir" diff --binary HEAD -- .
                    git -C "$source_dir" ls-files --others --exclude-standard -z |
                        while IFS= read -r -d '' path; do
                            printf 'untracked %s\0' "$path"
                            cat "$source_dir/$path"
                        done
                } | sha256sum | awk '{print $1}'
            )
            version=${head:0:12}-dirty-${digest:0:12}
        fi
    else
        digest=$(
            find "$source_dir" \( -path "$source_dir/target" -o -path "$source_dir/.git" \) -prune -o \
                -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | awk '{print $1}'
        )
        version=local-${digest:0:16}
    fi
    label="working tree"
    echo "Building from local checkout ($version)."
else
    ref=${ANR_INSTALL_REF:-main}
    if [[ -n ${ANR_INSTALL_SOURCE_URL:-} ]]; then
        url=$ANR_INSTALL_SOURCE_URL
    elif [[ $ref =~ ^[0-9a-f]{40}$ ]]; then
        url="https://github.com/ryanistr/android-native-runtime/archive/$ref.tar.gz"
    else
        url="https://github.com/ryanistr/android-native-runtime/archive/refs/heads/$ref.tar.gz"
    fi
    echo "Downloading source ($ref) without cloning the repository."
    curl -fsSL "$url" -o "$work/source.tar.gz"
    archive_sha=$(sha256sum "$work/source.tar.gz" | awk '{print $1}')
    mkdir "$work/source"
    tar -xzf "$work/source.tar.gz" -C "$work/source"
    source_dir=$(find "$work/source" -mindepth 1 -maxdepth 1 -type d | head -n 1)
    [[ -n $source_dir && -f $source_dir/Cargo.toml ]] || die "Downloaded source archive is incomplete"
    version=${ref//\//-}-${archive_sha:0:12}
    label="source archive $ref"
fi

echo "Installing version $version ($label)."
version_dir=$root/$version
extra_path=""
extra_lib=""
if [[ -n ${ANR_RUNTIME_TOOLS_DIR:-} ]]; then
    extra_path=$ANR_RUNTIME_TOOLS_DIR/bin
    extra_lib=$ANR_RUNTIME_TOOLS_DIR/lib
else
    slirp=$(command -v slirp4netns 2>/dev/null || true)
    if [[ -n $slirp && $slirp != /usr/bin/* && $slirp != /bin/* && $slirp != /usr/local/bin/* ]]; then
        slirp_dir=$(cd "$(dirname "$slirp")" && pwd)
        slirp_prefix=$(cd "$slirp_dir/.." && pwd)
        extra_path=$slirp_dir
        if [[ -d $slirp_prefix/lib ]]; then
            extra_lib=$slirp_prefix/lib
        fi
    fi
fi
if [[ -d $version_dir ]]; then
    [[ -f $version_dir/SHA256SUMS && -x $version_dir/anr-launcher-desktop ]] ||
        die "Incomplete installed tree at $version_dir; remove that directory and rerun."
    (cd "$version_dir" && sha256sum --check --status SHA256SUMS) ||
        die "Installed files in $version_dir were modified; remove that directory and rerun."
else
    [[ -n $source_dir ]] || die "Source tree unavailable"
    build_target=${CARGO_TARGET_DIR:-$source_dir/target}
    (
        cd "$source_dir"
        export CARGO_PROFILE_DEV_DEBUG=0
        cargo build --locked --release --target-dir "$build_target" \
            -p anr-cli -p anr-window -p launcher -p anr-su
    )
    release=$build_target/release
    mkdir "$work/output"
    for bin in anr anr-window anr-launcher anr-su; do
        [[ -x $release/$bin ]] || die "Expected build output $release/$bin"
        install -m755 "$release/$bin" "$work/output/$bin"
    done
    install -m644 "$source_dir/LICENSE" "$work/output/LICENSE"
    install -m644 "$source_dir/crates/launcher/assets/Inter-OFL.txt" "$work/output/Inter-OFL.txt"
    install -m644 "$source_dir/packaging/anr-launcher.svg" "$work/output/anr-launcher.svg"
    cat >"$work/output/anr-launcher-desktop" <<'WRAPPER'
#!/bin/sh
WRAPPER
    if [[ -n $extra_path ]]; then
        printf 'export PATH=%s${PATH:+:$PATH}\n' "$(printf '%s' "$extra_path" | sed "s/'/'\\\\''/g; s/^/'/; s/$/'/")" >>"$work/output/anr-launcher-desktop"
    fi
    if [[ -n $extra_lib ]]; then
        printf 'export LD_LIBRARY_PATH=%s${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}\n' "$(printf '%s' "$extra_lib" | sed "s/'/'\\\\''/g; s/^/'/; s/$/'/")" >>"$work/output/anr-launcher-desktop"
    fi
    cat >>"$work/output/anr-launcher-desktop" <<'WRAPPER'
exec "$(dirname "$0")/anr-launcher" "$@"
WRAPPER
    chmod 755 "$work/output/anr-launcher-desktop"
    sed "s|^Exec=.*|Exec=$root/current/anr-launcher-desktop|" \
        "$source_dir/packaging/anr-launcher.desktop" >"$work/output/anr-launcher.desktop"
    desktop-file-validate "$work/output/anr-launcher.desktop"
    (
        cd "$work/output"
        sha256sum anr anr-window anr-su anr-launcher anr-launcher-desktop \
            anr-launcher.desktop anr-launcher.svg LICENSE Inter-OFL.txt >SHA256SUMS
    )
    mv -T "$work/output" "$version_dir"
fi

(cd "$version_dir" && sha256sum --check --status SHA256SUMS)
ANR_DATA_DIR="$work/probe" "$version_dir/anr" --json runtime status >/dev/null 2>&1 || true
ln -s "$version_dir" "$work/current"
mv -Tf "$work/current" "$root/current"
for path in "${targets[@]}"; do
    mkdir -p "$(dirname "$path")"
    [[ -L $path ]] || ln -s "$root/current/${path##*/}" "$path"
done
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$share/applications" >/dev/null 2>&1 || true
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
fi
echo "Installed Android Native Runtime. Open it from your application launcher or run $prefix/bin/anr-launcher."
echo "First launch opens the Images tab when no runtime image is active. Data lives in ${XDG_DATA_HOME:-$prefix/share}/android-native-runtime."
