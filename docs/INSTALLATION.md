# Install Android Native Runtime

The installer creates a per-user desktop application entry, launcher, CLI and
supporting runtime binaries. It never invokes `sudo` and never changes kernel
settings. Application data and Android images stay under the standard user
data directory across upgrades and uninstalls.

## Prerequisites

Use a regular Linux x86-64 desktop user. The host needs:

- Rust stable with Cargo, a C compiler/linker, `pkg-config`, and SQLite and SDL3
  development files (`sqlite3.pc` and `sdl3.pc`) to build from source.
- `curl`, `tar`, `sha256sum`, `git` and `desktop-file-validate` for installation
  and desktop-entry validation.
- Runtime guest support: `slirp4netns` for guest networking, `pkexec` with a
  polkit agent for the one-time read-only image mount authorization, Android
  build tools (`aapt`, `apksigner`) and Java for APK inspection, and the desktop
  GL/Wayland libraries used by the launcher and game windows.

On Debian 13 a practical set is:

```sh
sudo apt-get install curl ca-certificates build-essential pkg-config \
  libsqlite3-dev libgl1 libegl1 libgles2 libwayland-client0 libxkbcommon0 \
  desktop-file-utils apksigner aapt default-jre-headless slirp4netns pkexec \
  policykit-1-gnome
```

Install a current stable Rust toolchain through [rustup](https://rustup.rs/) if
needed. Packages vary by distribution; Arch, Fedora, and Ubuntu names are not
pinned here.

## One-line install (no manual clone)

```sh
curl -fsSL https://raw.githubusercontent.com/ryanistr/android-native-runtime/main/install.sh | bash
```

The script copies a source archive of the repository into a temporary build
directory, builds release binaries with `Cargo.lock`, and installs them under
`~/.local/lib/android-native-runtime/<version>` with links in `~/.local/bin`
and the standard XDG application/icon directories. It does not require a Git
checkout on the destination machine. To install a specific revision or archive,
set `ANR_INSTALL_REF=<branch-or-commit>` or `ANR_INSTALL_SOURCE_URL=<url>`.

When run from a checkout, the same script installs that checkout directly,
including local changes:

```sh
bash install.sh            # build and install this checkout for the current user
bash install.sh --check    # inspect host and dependency readiness only
bash install.sh --uninstall
```

The existing-install path is checksum-verified before it is switched; modifying
files in an installed version makes the next install stop with an error rather
than silently replacing them. Remove the reported version directory and rerun.
Uninstall removes the launcher entry and managed binaries but preserves
`~/.local/share/android-native-runtime` (or `$XDG_DATA_HOME/android-native-runtime`).
If `slirp4netns` is installed in a private prefix (not on the desktop PATH), set
`ANR_RUNTIME_TOOLS_DIR` to that prefix (`bin/slirp4netns` + `lib/`) while running
the installer; the generated desktop launcher wrapper records it.

## First launch

Open **Android Native Runtime** from your desktop application launcher, or run
`~/.local/bin/anr-launcher`. The launcher starts on the **Images** tab when no
active runtime image is loaded:

- **Import** a local image pair (`system.img`, `vendor.img` and `manifest.json`)
  or a generation folder.
- **Download** a release image pair from the configured HTTPS release base if
  assets are published there.
- **Activate** a verified generation and start Android. The first boot needs the
  read-only loop mounts prepared once through the administrator prompt; later
  boots reuse the installed mount helper without prompting. The host must
  provide the read-only images under image generations you are authorized to
  use; no proprietary or Google images are distributed by this repository.

The launcher reports readiness in the header and on the Runtime/Images tabs.
Once Android is ready, installs performed in the embedded Play Store appear in
the App list automatically (with a manual Refresh control if needed), and
launching a game from Play Store opens it in its own native window while the
Play Store stays available in the launcher. Close an app window to end only that
app session.

## Host checks

See [README](../README.md#reproduce-the-host-checks) and run the offline
workspace checks. `scripts/test_install.sh` exercises user-level install,
reinstall, tamper rejection, uninstall and the launcher smoke test in a
disposable HOME with nested headless KWin. Image-specific behavior is covered by
[PROVISIONING.md](PROVISIONING.md).
