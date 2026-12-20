# android-native-runtime

**Development prototype.** This Rust workspace provides a CLI, egui launcher, APK inventory, translation experiments and host-side policy tools. It cannot currently boot Android or independently run ARM64 games. The optional [ADB launch path](docs/COMPATIBILITY.md#5-launch-on-a-configured-android-guest) requires a provisioned guest. [App list and profiles](docs/COMPATIBILITY.md#5-launch-on-a-configured-android-guest) support sharing one signed package across separately provisioned Android users.

**Use disposable data only.** Imports require a valid single-signer APK. Check the first signer against a trusted publisher independently. One profile owns the local package and can explicitly grant other profiles access. Android controls accounts, saves and authentication. No live Android or Google session has been verified here.

Read [current evidence and blockers](docs/READINESS.md), [project vision](docs/PROJECT_VISION.md), [architecture](docs/ARCHITECTURE.md), [provider decision](docs/adr/ADR-0005-shared-provider.md), [roadmap](docs/ROADMAP.md) and [security requirements](docs/SECURITY.md).

## Build & Test

### Prerequisites
- Android SDK `apksigner` on PATH with Java, plus OpenSSL for disposable test keys. Guest operations require `adb` and GNU `timeout`.
- Rust toolchain (`cargo`, `rustc`, edition 2021)
- `libsqlite3-dev` (`pkg-config --libs sqlite3`)
- Linux kernel with user namespaces (`unshare -Umr`), `tmpfs`, and `overlay` support for sandbox and OverlayFS integration tests
- Graphics diagnostics tests also expect Xvfb, Mesa drivers and GL, EGL, GLES and Vulkan libraries.

### Commands

```bash
cargo check --locked --workspace --all-targets
cargo test --locked --workspace --no-fail-fast
```

These commands validate host components. A full Linux VM can provide namespace and mount support for the Rust tests. It does not replace the separate Android integration environment.
