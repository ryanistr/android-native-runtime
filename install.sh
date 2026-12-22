#!/usr/bin/env bash
# Install the development host tools from a reviewed source revision.
set -euo pipefail
install_anr_host() {
umask 022
revision=6cf8cc342b626fc48f5a39f24394d4b5653c3f48
repo=https://github.com/ryanistr/android-native-runtime.git
die() { printf 'ANR: %s\n' "$*" >&2; exit 1; }
[[ $EUID -ne 0 ]] || die "Run as your desktop user without sudo."
[[ -z ${CARGO_TARGET_DIR:-} || $CARGO_TARGET_DIR == /* ]] || die "Set CARGO_TARGET_DIR to an absolute directory."
[[ $HOME =~ ^/[a-zA-Z0-9_./-]+$ ]] || die "This preview requires a simple absolute HOME path."
prefix=$HOME/.local
root=$prefix/lib/android-native-runtime
share=$prefix/share
targets=("$prefix/bin/anr" "$prefix/bin/anr-window" "$prefix/bin/anr-launcher" "$prefix/bin/anr-su"
         "$share/applications/anr-launcher.desktop" "$share/icons/hicolor/scalable/apps/anr-launcher.svg")
[[ ! -L $root ]] || die "Unexpected symlink at $root"
if [[ -e $root ]]; then
    [[ -f $root/.anr-install && ! -L $root/.anr-install ]] || die "Unmanaged installation at $root"
fi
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
        echo "Host tools removed. Application data and profiles preserved."
        exit 0 ;;
    install|--check) ;;
    *) die "Usage: bash install.sh [--check|--uninstall]" ;;
esac
[[ $(uname -sm) == "Linux x86_64" ]] || die "Linux x86-64 required"
distro=$(awk -F= '$1=="ID"{gsub(/"/,"",$2);print $2}' /etc/os-release)
echo "Host: $distro $(uname -mr)"
grep -qw binder /proc/filesystems || echo "Binder filesystem not listed."
compgen -G '/dev/dri/renderD*' >/dev/null || echo "No GPU render node found."
echo "Development host tools only. Android boot is unavailable."
missing=()
for tool in cargo rustc cc git pkg-config curl desktop-file-validate aapt apksigner java sha256sum; do
    command -v "$tool" >/dev/null || missing+=("$tool")
done
if (( ${#missing[@]} )); then
    die "Missing: ${missing[*]}. See https://github.com/ryanistr/android-native-runtime/blob/main/docs/INSTALLATION.md"
fi
printf "extern int sqlite3_libversion_number(void); int main(void){return sqlite3_libversion_number();}" | cc -x c - -lsqlite3 -o /dev/null || die "Install SQLite development libraries."
pkg-config --exists sdl3 || die "Install SDL3 development libraries (sdl3.pc)."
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
version=$root/$revision
if [[ ! -d $version ]]; then
    git init -q "$work/src"
    git -C "$work/src" -c fetch.fsckObjects=true fetch -q --depth=1 "$repo" "$revision"
    git -C "$work/src" checkout -q --detach FETCH_HEAD
    [[ $(git -C "$work/src" rev-parse HEAD) == "$revision" ]] || die "Source revision mismatch"
    cd "$work/src"
    export CARGO_PROFILE_DEV_DEBUG=0
    cargo build --locked --target-dir "${CARGO_TARGET_DIR:-$work/target}" -p anr-cli -p anr-window -p launcher -p anr-su
    mkdir "$work/output"
    for bin in anr anr-window anr-launcher anr-su; do
        install -m755 "${CARGO_TARGET_DIR:-$work/target}/debug/$bin" "$work/output/"
    done
    install -m644 LICENSE crates/launcher/assets/Inter-OFL.txt packaging/anr-launcher.svg "$work/output/"
    sed "s|^Exec=.*|Exec=$prefix/bin/anr-launcher|" packaging/anr-launcher.desktop >"$work/output/anr-launcher.desktop"
    cd "$work/output"
    desktop-file-validate anr-launcher.desktop
    sha256sum anr anr-window anr-su anr-launcher anr-launcher.desktop anr-launcher.svg LICENSE Inter-OFL.txt >SHA256SUMS
    cd "$root"
    mv -T "$work/output" "$version"
fi
(cd "$version" && sha256sum --check SHA256SUMS)
ANR_DATA_DIR="$work/probe" "$version/anr" --json runtime status
ln -s "$version" "$work/current"
mv -Tf "$work/current" "$root/current"
for path in "${targets[@]}"; do
    mkdir -p "$(dirname "$path")"
    [[ -L $path ]] || ln -s "$root/current/${path##*/}" "$path"
done
echo "Host tools installed. Open $prefix/bin/anr-launcher. Android has not been provisioned."
}
install_anr_host "$@"
