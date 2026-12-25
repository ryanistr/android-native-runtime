# Android Native Runtime

**Experimental Linux x86-64 Android runtime.** ANR boots a persistent headless Android
13 x86-64 guest, embeds the Play Store and routes launched apps into native Wayland
windows, provisions read-only idmapped images, and syncs launchable Android apps into
the launcher library. Live Android boot, Play Store rendering, HSR launch routing,
app-list sync, crash/ANR window cleanup and the user installer are verified on a
prepared baseline; official Play Integrity verdicts, game/FPS validation and
distributable image release assets remain open. See the [source audit](docs/EXECUTION_AUDIT.md),
[current readiness](docs/READINESS.md), [resume notes](docs/RESUME.md) and
[local execution decision](docs/adr/ADR-0006-local-runtime.md).

The CLI and launcher Images tab stage, select, unload, import and release-download
[pinned filesystem images](docs/PROVISIONING.md) and automatically prepare their
idmapped mounts on boot; the CLI also imports signed APKs into a local library and
manages host policy. The egui launcher displays adaptive/raster APK icons, tiles or a
vertical list, an embedded Play Store, native app windows, module WebUI, notifications
and named local profiles. Root/Zygisk module compatibility is guest-scoped; external
images and the ARM64 translator overlay are caller-supplied and not redistributed.
`install.sh` installs a per-user desktop entry and launcher from a checkout or source
archive. Remaining gaps and next steps are tracked in [RESUME.md](docs/RESUME.md) and
[READINESS.md](docs/READINESS.md). The old external launch path and device bindings are
retired. Legacy grants do not transfer.

## Reproduce the host checks

Use a disposable Linux x86-64 environment. On Debian 13 install these packages and a current stable Rust toolchain through [rustup](https://rustup.rs/) with the default profile. The verification machine used rustc 1.100.1. Include the system administration utilities directory in PATH.

```sh
sudo apt-get install curl ca-certificates build-essential pkg-config libsqlite3-dev libgl1 libegl1 libgles2 \
  libvulkan1 libgl1-mesa-dri mesa-vulkan-drivers xvfb xauth libx11-6 libxkbcommon0 \
  libwayland-client0 desktop-file-utils apksigner aapt default-jre-headless openssl \
  coreutils util-linux e2fsprogs clang binutils python3 git
export PATH="/usr/sbin:$PATH"
git clone https://github.com/ryanistr/android-native-runtime.git
cd android-native-runtime
cargo fetch --locked
cargo check --locked --offline --workspace --all-targets
cargo test --locked --offline --workspace --no-fail-fast
cargo build --locked --offline -p launcher -p anr-cli
XDG_DATA_HOME=$(mktemp -d) xvfb-run -a target/debug/anr-launcher --smoke-test --verify-views
scripts/test_android_leaf.sh
```

Run as an ordinary user. The sandbox tests require user, mount and network namespaces, tmpfs and OverlayFS. Restricted containers can deny these operations. Run the suite on a suitable Linux installation or disposable Linux VM without disabling host protections. The VM supplies a Linux kernel for tests only. The compiler experiment uses Clang's AArch64 target and rust-lld to build a freestanding arithmetic function. It exercises neither JNI nor an Android application.

## Inspect the execution boundary

```sh
target/debug/anr --json runtime status
python3 scripts/review_runtime.py
```

The probe uses temporary storage and exits **5** at Android startup. This is an outstanding failure. The separate `policy-service start|status|stop` commands manage only a host policy socket and development hooks. Use trusted test fixtures only. No device, external emulator or Waydroid setup can complete the probe.

Use `target/debug/anr-launcher` in a desktop session. Use disposable data and verify the first APK signer against a trusted publisher. Back up older inventories before migration. See [security](docs/SECURITY.md), [compatibility](docs/COMPATIBILITY.md) and [benchmarks](docs/BENCHMARKS.md).

## Public development

Contribute to this existing public repository under its [license](LICENSE). Preserve upstream history, copyright notices and applicable licenses. Keep credentials, APKs, game data, Android images, Google binaries and proprietary translators out of Git. Provision restricted components separately through authorized channels. Review [AGENTS.md](AGENTS.md), [vision](docs/PROJECT_VISION.md), [research](docs/RESEARCH.md), [architecture](docs/ARCHITECTURE.md) and [roadmap](docs/ROADMAP.md).

See [host installation](docs/INSTALLATION.md) and [product integration checks](docs/INTEGRATION.md). The [minimal Android image and embedded root infrastructure](docs/adr/ADR-0008-minimal-image.md) remain unimplemented. Root controls currently manage host policy only.
