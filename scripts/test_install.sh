#!/usr/bin/env bash
# Exercise the public source pin and the installed programs in a disposable HOME.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
export HOME=$(mktemp -d)
trap 'rm -rf -- "$HOME"' EXIT
export XDG_DATA_HOME="$HOME/.local/share" XDG_RUNTIME_DIR="$HOME/run"
unset ANR_DATA_DIR
mkdir -m700 "$XDG_RUNTIME_DIR"

smoke_launcher() {
    local bin=$1
    if command -v kwin_wayland >/dev/null 2>&1; then
        local socket="anr-smoke-$$"
        local log="$HOME/kwin-smoke.log"
        kwin_wayland --virtual --socket "$socket" --no-lockscreen \
            --no-global-shortcuts --no-kactivities >"$log" 2>&1 &
        local pid=$!
        local rc=0
        for _ in $(seq 1 100); do
            [[ -S "$XDG_RUNTIME_DIR/$socket" ]] && break
            if ! kill -0 "$pid" 2>/dev/null; then break; fi
            sleep 0.1
        done
        if [[ ! -S "$XDG_RUNTIME_DIR/$socket" ]]; then
            cat "$log" >&2
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
            return 1
        fi
        env -u DISPLAY WAYLAND_DISPLAY="$socket" \
            "$bin/anr-launcher" --smoke-test --verify-views || rc=$?
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
        return "$rc"
    fi
    xvfb-run -a "$bin/anr-launcher" --smoke-test --verify-views
}
bash install.sh --check
mkdir -p "$HOME/.local/bin"
echo "unmanaged" >"$HOME/.local/bin/anr"
if bash install.sh; then exit 1; fi
grep -qx unmanaged "$HOME/.local/bin/anr"
unlink "$HOME/.local/bin/anr"
bash install.sh
bin=$HOME/.local/bin
"$bin/anr" --json profile list
"$bin/anr" --json runtime status
if "$bin/anr" --json runtime start; then
    echo "Review the Android execution gate" >&2
    exit 1
else
    test "$?" = 5
fi
test -L "$bin/anr-window"
test -L "$bin/anr-su"
smoke_launcher "$bin"
data=$XDG_DATA_HOME/android-native-runtime
test -s "$data/state.db"
echo "preserved" >"$data/marker"
bash install.sh
grep -qx preserved "$data/marker"
echo changed >>"$HOME/.local/lib/android-native-runtime/current/anr-launcher.svg"
if bash install.sh; then exit 1; fi
bash install.sh --uninstall
bash install.sh --uninstall
test ! -L "$bin/anr"
test ! -L "$bin/anr-window"
test ! -L "$bin/anr-launcher"
test ! -L "$bin/anr-su"
test ! -L "$XDG_DATA_HOME/applications/anr-launcher.desktop"
test -s "$data/state.db"
grep -qx preserved "$data/marker"
echo "User-level reinstall, removal and data preservation verified."
