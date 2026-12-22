# Install the host development preview

The native library and CLI are usable. Android boot, service registration, live root and Play are unavailable. The install script compiles pinned development sources. Allow several GiB of disk and network access for Cargo. It never invokes sudo or changes the kernel.

## Prerequisites

Use a regular Linux x86-64 desktop user, Rust stable with Cargo, a compiler and linker, Git, curl, CA certificates, pkg-config, SQLite and SDL3 development files (`sqlite3.pc`/`sdl3.pc`), desktop-file-utils, Java, Android build tools (aapt and apksigner), slirp4netns (guest networking), and working desktop libraries. `scripts/test_install.sh` runs the launcher smoke test under nested headless `kwin_wayland --virtual`, or under `xvfb-run` when KWin is unavailable. See [Debian dependencies](../README.md#reproduce-the-host-checks). Install prerequisites through trusted package sources. The script checks availability and reports missing dependencies. It does not install system packages automatically.

| Host | Status |
|---|---|
| Debian 13 x86-64 | Tested with development tools already provisioned and a temporary home |
| Ubuntu | Unverified. Check Debian package names against the release. |
| Arch Linux | Unverified. Check base-devel, sqlite, jre-openjdk and official Android build tools. |
| Fedora | Unverified. Check gcc, sqlite-devel, pkgconf-pkg-config, OpenJDK and official Android build tools. |

## Inspect before running

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/ryanistr/android-native-runtime/main/install.sh
less install.sh
bash install.sh --check
bash install.sh
```

For a trusted checkout use the tracked install.sh directly. The shorter command executes whatever is currently on main. Review changes before using it.

```sh
curl -fsSL https://raw.githubusercontent.com/ryanistr/android-native-runtime/main/install.sh | bash
```

The script verifies a pinned Git object ID, builds with Cargo.lock and records local checksums for subsequent checks. This detects local file changes but does not authenticate the script itself or a signed binary release. No signed releases are offered here. The pin may lag main. Use the README build to test an exact checkout.

Launch `~/.local/bin/anr-launcher` or the desktop entry. Run `~/.local/bin/anr --json runtime status` to see the local blocker. A missing render node or Binder filesystem can also block future Android use. Installing the host tools cannot resolve those conditions.

Rerun the script for updates. It checks existing files before switching the user-local version link and refuses unrelated entry points. With the inspected script run `bash install.sh --uninstall` to remove managed links and the dedicated program directory under ~/.local/lib/android-native-runtime. Keep application data separate. The default ~/.local/share/android-native-runtime data directory is preserved. Custom XDG application menu locations and unusual home path characters are unsupported.
