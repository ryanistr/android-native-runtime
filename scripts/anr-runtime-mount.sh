#!/bin/sh
# Root helper for ANR runtime image mounts.
# Invoked once through pkexec/sudo to install itself and a narrowly scoped
# polkit rule, then called by `anr runtime start` to mount the active
# generation's read-only, idmapped loop filesystems under the data directory.
set -eu
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
umask 022

INSTALLED=/usr/local/libexec/anr-runtime-mount
RULES=/etc/polkit-1/rules.d/49-anr-runtime-mount.rules
SELF=$(readlink -f "$0" 2>/dev/null || printf '%s' "$0")
mode=${1:-}
[ "$#" -gt 0 ] && shift

die() {
    echo "anr-runtime-mount: $*" >&2
    exit 1
}

require_root() {
    [ "$(id -u)" = 0 ] || die "must be run as root (pkexec or sudo)"
}

# Install the root-owned helper and allow this user to invoke only this helper
# through pkexec without another password prompt. Caller passes its numeric uid.
install_self() {
    uid=$1
    case "$uid" in ''|*[!0-9]*) die "invalid uid" ;; esac
    printf 'polkit.addRule(function(action, subject) {\n' >"$RULES.tmp"
    printf '    if (action.id == "org.freedesktop.policykit.exec" &&\n' >>"$RULES.tmp"
    printf '        action.lookup("program") == "%s" &&\n' "$INSTALLED" >>"$RULES.tmp"
    printf '        subject.uid == %s) {\n' "$uid" >>"$RULES.tmp"
    printf '        return polkit.Result.YES;\n' >>"$RULES.tmp"
    printf '    }\n});\n' >>"$RULES.tmp"
    install -m 0644 -o root -g root "$RULES.tmp" "$RULES"
    rm -f "$RULES.tmp"
}

ensure_installed() {
    require_root
    uid=$1
    if [ "$SELF" != "$INSTALLED" ]; then
        install -D -m 0755 -o root -g root "$SELF" "$INSTALLED"
    fi
    install -d -m 0755 /etc/polkit-1/rules.d
    install_self "$uid"
}

validate_numeric() {
    case "$1" in ''|*[!0-9]*) die "invalid numeric argument: $1" ;; esac
}

validate_common() {
    data=$1
    id=$2
    [ -n "$data" ] || die "missing data directory"
    case "$data" in /*) ;; *) die "data directory must be absolute" ;; esac
    [ -d "$data" ] && [ ! -L "$data" ] || die "data directory missing or is a symlink"
    data=$(readlink -f "$data")
    length=${#id}
    [ "$length" -eq 64 ] || die "invalid generation id"
    case "$id" in *[!0-9a-f]*) die "invalid generation id" ;; esac
    images="$data/runtime/images/$id"
    [ -d "$images" ] && [ ! -L "$images" ] || die "generation images missing"
    case "$(readlink -f "$images")" in "$data/runtime/images/$id") ;; *) die "generation path escapes data directory" ;; esac
}

do_mount() {
    [ "$#" -eq 6 ] || die "usage: mount DATA_ROOT ID UID GID SUBUID SUBGID"
    data=$1
    id=$2
    uid=$3
    gid=$4
    subuid=$5
    subgid=$6
    for n in "$uid" "$gid" "$subuid" "$subgid"; do validate_numeric "$n"; done
    [ "$uid" != "0" ] || die "refusing uid 0"
    validate_common "$data" "$id"
    [ "$(stat -c %u "$data")" = "$uid" ] || die "data directory owner mismatch"
    ensure_installed "$uid"

    mounts="$data/runtime/mounts/$id"
    mkdir -p "$mounts"
    chmod 0755 "$data/runtime" "$data/runtime/mounts" "$mounts" 2>/dev/null || true

    mount_one() {
        name=$1
        target=$2
        image="$data/runtime/images/$id/$name.img"
        [ -f "$image" ] && [ ! -L "$image" ] || die "missing image $image"
        case "$(readlink -f "$image")" in "$data/runtime/images/$id/$name.img") ;; *) die "image path escapes" ;; esac
        if mountpoint -q "$target"; then
            umount "$target" || die "could not detach stale mount $target"
        else
            mkdir -p "$target"
            chmod 0755 "$target" 2>/dev/null || true
        fi
        modprobe loop >/dev/null 2>&1 || true
        for n in 0 1 2 3 4 5 6 7; do
            [ -b "/dev/loop$n" ] || mknod "/dev/loop$n" b 7 "$n" 2>/dev/null || true
        done
        mount -o loop,ro,nosuid,nodev,noexec \
            --map-users 0:"$uid":1 \
            --map-users 1:$((subuid + 1)):65434 \
            --map-users 99000:$((subuid + 65435)):100 \
            --map-users 65535:"$subuid":1 \
            --map-users 2147483647:$((subuid + 65535)):1 \
            --map-groups 0:"$gid":1 \
            --map-groups 1:$((subgid + 1)):65434 \
            --map-groups 99000:$((subgid + 65435)):100 \
            --map-groups 65535:"$subgid":1 \
            "$image" "$target"
        mountpoint -q "$target" || die "mount did not take effect: $target"
    }

    mount_one system "$mounts/system"
    mount_one vendor "$mounts/vendor"
    printf '%s\n' "$mounts/system" "$mounts/vendor"
}

do_unmount() {
    [ "$#" -eq 2 ] || die "usage: unmount DATA_ROOT ID"
    data=$1
    id=$2
    require_root
    validate_common "$data" "$id"
    mounts="$data/runtime/mounts/$id"
    for target in "$mounts/system" "$mounts/vendor"; do
        if mountpoint -q "$target"; then
            umount "$target" || die "could not unmount $target"
        fi
    done
    rmdir "$mounts/system" "$mounts/vendor" "$mounts" 2>/dev/null || true
}

case "$mode" in
    mount) do_mount "$@" ;;
    unmount) do_unmount "$@" ;;
    install) require_root; ensure_installed "${1:-${PKEXEC_UID:-${SUDO_UID:-}}}" ;;
    *) die "usage: anr-runtime-mount mount DATA_ROOT ID UID GID SUBUID SUBGID | unmount DATA_ROOT ID | install" ;;
esac
