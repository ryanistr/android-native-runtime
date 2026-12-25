# Resume notes (2026-12-25)

This note is the quick handoff for the next agent. Detailed historical evidence is in
[READINESS.md](READINESS.md); installation and image staging details are in
[INSTALLATION.md](INSTALLATION.md) and [PROVISIONING.md](PROVISIONING.md).

## State at handoff

The repository on `main` contains the current implementation; no local runtime images,
build caches or test data were pushed. Verified on the prepared lab baseline:

- **Persistent local Android guest** (`anr runtime start|restart|stop|status`): Android
  13 / API 33 x86-64 LineageOS guest with read-only idmapped `system`/`vendor` loop
  mounts, automatically mounted through the embedded `scripts/anr-runtime-mount.sh`
  helper + narrow polkit rule on first boot.
- **Images tab + release/local import** (`crates/application-storage/src/images.rs`,
  launcher Images tab): staged generation listing, newest-valid auto-select, local
  folder import, HTTPS release import, activate/unload/delete, auto-open Images when no
  image is active. No image assets are published in GitHub releases; the restricted
  GApps image and ARM64 translator overlay are never committed.
- **Embedded Play Store + app windows**: launcher Play Store tab renders the guest
  `com.android.vending` VirtualDisplay (dmabuf/EGL readback path with CPU fallback),
  forwards pointer/key input, and routes foreground launches from Play Store into their
  own dedicated VirtualDisplay + native `anr-window` SDL3 Wayland toplevel using
  `ForegroundObserver`, `Launch::Adopt` and `cmd activity display move-stack`. HSR
  launch and Play Store responsiveness after launch were live-verified.
- **Embedded display recovery**: `DisplayHost`/`ForegroundObserver` exit on
  `system_server` binder death and display removal; `EmbeddedPlay` resets only on
  Android ready/pid transitions, retries failed starts with delay, and reconnects
  automatically after Android restarts; top-header **Refresh** restarts the Play Store
  display session without an extra toolbar row.
- **Crash / ANR cleanup**: non-vending sessions receive `ANR_MONITOR_PACKAGE`; a
  DisplayHost closes its session when the app task disappears (crash/force-stop/task
  finish) or when `dumpsys window windows` reports an `Application Not Responding: pkg`
  / `Application Error: pkg` system dialog. The Wayland presenter then exits.
- **Live app list sync**: `PackageQuery.java` in the guest helper jar emits launchable
  third-party packages with version/ABI/signing-cert SHA-256/APK path; launcher polls
  every ~2 s while ready, syncs `applications`, loads guest artwork/labels through
  `/proc/<init_pid>/root`, and exposes an App-list **Refresh** action.
- **Additional bridges**: zero-copy dmabuf display import, live notifications, module
  WebUI, per-game storage mappings, guest-emulated storage `/dev/fuse` fix.
- **One-line user installer**: `install.sh` builds the current checkout in release mode
  or fetches a GitHub source archive without manual cloning, installs
  `~/.local/bin/{anr,anr-window,anr-launcher,anr-su}`, the desktop entry/icon under XDG
  data dirs, validates existing checksums, rejects tampered/unmanaged paths, and
  preserves `$XDG_DATA_HOME/android-native-runtime` across reinstall/uninstall.
- **Fail-fast image contract**: `scripts/image_contract.json` pins Android 13/API 33
  identity plus property/file/archive (`framework.jar`, `services.jar` `classes.dex`)
  and `ueventd.rc` anchors. `stage_anr_image.py` validates the extracted base image
  before patching any property; mismatch aborts with expected/found values and discards
  the temp tree.

## Cleanup performed on the old workstation

- Uninstalled the user app if present (check `~/.local/bin/anr*`,
  `~/.local/lib/android-native-runtime`, `~/.local/share/applications/anr-launcher.desktop`).
- Stopped any running ANR launcher/guest and detached the runtime image mounts.
- Removed local build caches, runtime/test data, workspace checkout and temporary
  scratch to reclaim disk. The root-owned `/usr/local/libexec/anr-runtime-mount` and
  `/etc/polkit-1/rules.d/49-anr-runtime-mount.rules` require `sudo rm` if the old host
  is to be completely cleaned; the user installer itself has no system-wide files.

## Resume on a new workstation

```sh
git clone https://github.com/ryanistr/android-native-runtime.git
cd android-native-runtime
cargo check --locked --offline --workspace --all-targets
cargo test --locked --offline --workspace --no-fail-fast
```

For the desktop application:

```sh
# standard system with slirp4netns/pkexec installed
bash install.sh
# or after pushing, without cloning:
curl -fsSL https://raw.githubusercontent.com/ryanistr/android-native-runtime/main/install.sh | bash
```

Then open **Android Native Runtime** from the application menu. If no runtime image is
active, the Images tab opens automatically: import an authorized `system.img` /
`vendor.img` pair + `manifest.json` (or a generation folder), or download from a
configured HTTPS release base, then activate and start Android. The first mount asks
for polkit authorization once; later boots reuse the installed helper.

To restage from fresh open-source LineageOS 20.0 VANILLA/MAINLINE base images after
redownloading, follow the `stage_anr_image.py` command in
[PROVISIONING.md](PROVISIONING.md). Provide the caller-supplied authorized ARM64
translator overlay separately (not in Git). If the upstream Android version changes,
the contract check aborts; review the new base, update `scripts/image_contract.json`
and affected transforms, and rerun.

## Remaining gaps / next steps

1. Official Play Integrity verdict, authenticated Play Store delivery/game validation
   and real FPS benchmarks.
2. External `anr-window` still consumes CPU frames only (dmabuf/EGL import for external
   windows is not implemented; embedded Play Store uses dmabuf).
3. Unrooted profiles use the 1 s DisplayHost foreground poll and have no root
   `ForegroundObserver`; test/verify Play Store routing fallback for unrooted profiles.
4. Publish authorized, non-restricted image release assets + manifest/SHA flow and
   licensing review; current releases have no image assets.
5. Audited F-60 dependency/trim review (`module-info.json` absent in VANILLA base).
6. `install.sh` desktop wrapper needs `slirp4netns` on PATH or `ANR_RUNTIME_TOOLS_DIR`
   pointing at a private prefix; no automatic package installation (no sudo).
7. Existing host `keyattestation` record with an older signer is skipped with a warning
   during live PMS sync; decide whether to reconcile/replace it explicitly.
8. Host `guest::probe` and helper death/recovery edge cases are verified for
   `system_server` restart and force-stop/ANR; verify on a clean reboot/machine with a
   newly staged image after cleanup.

## Useful tests

- `cargo test --locked --offline --workspace --no-fail-fast` — 218 tests, 0 failed at
  handoff.
- `python3 scripts/test_stage_anr_image.py` — 6 passed.
- `bash scripts/test_install.sh` — user install/reinstall/tamper/uninstall + nested KWin
  launcher smoke (`verified all 9 views and the module WebUI window`).
- `scripts/review_runtime.py` — clean checkout should report no image/exit 5 until images
  are provisioned; check [READINESS.md](READINESS.md) for prepared-baseline evidence.
