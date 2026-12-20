# android-native-runtime

A general-purpose Android application and gaming compatibility runtime for Linux `x86_64`, combining containerized Android execution, hybrid AOT/JIT ARM64-to-x86-64 binary translation, native GPU/input bridges, isolated application and profile storage, and a clean-room integrated root and systemless module management subsystem.

> [!NOTE]
> **Implementation status** — The workspace contains 13 Rust crates. App launch requires a [configured Android guest](docs/COMPATIBILITY.md#5-launch-on-a-configured-android-guest) with the package installed. Local APK import alone cannot run Android apps.

## Target architecture

```text
anr-launcher (egui, M5) / anr (CLI, M4)
  │
  ▼  Unix Domain Socket JSON-RPC 2.0 (rootsvc.sock)
Host Runtime Orchestrator
  ├── runtime-core (M1: namespaces, seccomp-bpf, cap-drop, OverlayFS, lifecycle, policy)
  ├── application-storage (M1: ~/.local/share/android-native-runtime/, SQLite state.db)
  ├── root-manager / module-engine (M3)
  └── package-manager (M4)
  │
  ▼  [CLONE_NEWUSER + CLONE_NEWNS + PR_SET_NO_NEW_PRIVS + cap-drop + seccomp-bpf + OverlayFS]
Android Container
  ├── anr-su / rootsvc + boot hooks (M3)
  └── binary-translator / native-bridge / graphics-bridge / input-bridge (M2)
```

## Milestone Status

| Milestone | Scope | Status |
| :--- | :--- | :--- |
| **M1** | Repo, Docs, ADRs, `runtime-core`, `application-storage` | **Implemented (M1)** |
| **M2** | `binary-translator`, `native-bridge`, `translation-cache`, `graphics-bridge`, `input-bridge`, benchmark harness | Crates present |
| **M3** | `root-manager`, `anr-su`, `module-engine`, Play Integrity & compat diagnostics | Crates present |
| **M4** | `package-manager`, `anr-cli` (`anr`), e2e validation suite | CLI and repository tests present |
| **M5** | `launcher` (`anr-launcher` egui), Linux `.deb` / `.tar.gz` packaging | Launcher and packaging scripts present |

## Workspace Layout

```text
android-native-runtime/
├── Cargo.toml
├── README.md
├── AGENTS.md
├── docs/
│   ├── PROJECT_VISION.md
│   ├── ARCHITECTURE.md
│   ├── RESEARCH.md
│   ├── ROADMAP.md
│   ├── COMPATIBILITY.md
│   ├── BENCHMARKS.md
│   ├── SECURITY.md
│   └── adr/
│       ├── ADR-0001-tech-stack.md
│       ├── ADR-0002-foundation-selection.md
│       ├── ADR-0003-root-security-boundary.md
│       └── ADR-0004-overlayfs-profiles.md
└── crates/
    ├── runtime-core/          # Implemented (M1)
    └── application-storage/   # Implemented (M1)
```

## Build & Test

### Prerequisites
- Rust toolchain (`cargo`, `rustc`, edition 2021)
- `libsqlite3-dev` (`pkg-config --libs sqlite3`)
- Linux kernel with user namespaces (`unshare -Umr`), `tmpfs`, and `overlay` support for sandbox and OverlayFS integration tests

### Commands

```bash
cargo check --workspace --all-targets
cargo test --workspace
```

## Policy & Clean-Room Commitments

- **Clean-Room Root & Module Subsystem:** Zero GPL-3.0 code from Magisk, KernelSU, or APatch is linked or embedded in host crates.
- **Non-Spoofing & Anti-Cheat Policy:** No Play Integrity verdict spoofing, hardware attestation fabrication, or anti-cheat/DRM bypasses are implemented.
- **APK Integrity:** Original APKs and cryptographic signatures are preserved untouched.
