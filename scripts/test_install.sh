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
xvfb-run -a "$bin/anr-launcher" --smoke-test --verify-views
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
test ! -L "$bin/anr-launcher"
test ! -L "$XDG_DATA_HOME/applications/anr-launcher.desktop"
test -s "$data/state.db"
grep -qx preserved "$data/marker"
echo "User-level reinstall, removal and data preservation verified."
