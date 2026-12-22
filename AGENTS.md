# AGENTS.md — Engineering Rules & Interface Contracts

This file defines mandatory engineering rules, security boundaries, and interface contracts for contributors and automated agents working on `android-native-runtime`.

## 1. Status Discipline (Implemented vs. Planned)

The repository contains a host CLI, egui launcher, Linux sandbox tests and experimental bridges. Read docs/READINESS.md and docs/ROADMAP.md before claiming completion. Record host tests, guest integration and hardware results separately. Label unobserved capabilities unknown. Require real Android process, service, package and frame evidence for execution claims. Never present synthetic fixtures as gameplay.

Develop publicly in the existing ryanistr/android-native-runtime repository. Preserve history, attribution and public visibility. Document build dependencies, provisioning and compatibility limits. Keep APKs, proprietary services, credentials and private traces out of Git. Preserve upstream history and licensing in any provider mirror.

## 2. Clean-Room & Security Policies

1. **Zero GPL-3.0 Contamination:** Do not copy, link, or embed GPL-3.0 code from Magisk, KernelSU, APatch, or `waydroid_script` into host crates. Module compatibility (`module.prop`, `system/`, `customize.sh`, `post-fs-data.sh`, `service.sh`, `system.prop`, `uninstall.sh`) is implemented clean-room.
2. **Guest Integrity Compatibility Modules:** Play Integrity fixes, attestation compatibility layers, anti-cheat/DRM compatibility, and Magisk/Zygisk modules (for example AlwaysStrong and ReZygisk) are supported inside the isolated rooted guest profile so games can run. Host isolation, clean-room licensing, credential hygiene, and original APK signature verification remain required.
3. **Host Isolation:** Android `uid=0` inside the container must remain mapped to an unprivileged host UID via `CLONE_NEWUSER`. Never execute untrusted module scripts (`customize.sh`, `post-fs-data.sh`, `service.sh`) directly on the host.
4. **APK Signature Preservation:** Never modify or re-sign original APKs.
5. **Persistent Shared Headless Runtime per Compatible Instance (`F-59`):** Target one persistent local Android userspace shared across ordinary profiles. Isolate incompatible OS privileges. The Rust supervisor owns lifecycle (`Stopped -> Initializing -> Ready -> Active -> Idle -> Stopping`). Never boot a separate Android OS instance per game launch.
6. **Minimal Headless Android Distribution (`F-60`):** Only after measured framework validation consider removing Android Launcher, home screen, wallpaper, boot animation, unused telephony, unnecessary SystemUI, and stock bloat apps while retaining `init`, Bionic, ART, Zygote, System Server, Binder, AMS, PMS, WMS, SurfaceFlinger, Keystore, Permission Controller, WebView, networking/audio/input/storage, Native Bridge, and system/auth/permission dialogs.
7. **External services (F-61):** Support lawful external provisioning only. Android manages shared Google processes. Require legitimate WebView and authentication checks and distinguish missing services from actual integrity decisions.
8. **Isolation:** Require verified package identity and profile ownership before any mutation. Keep the default guest unrooted. Never execute untrusted code through the host CLI. Require real guest confinement and private mount propagation before enabling modules.
9. **Baseline first:** Follow ADR 0006. Own provisioning, Android init, lifecycle, translation and presentation locally. Demonstrate dynamic execution before AOT. Never rely on an external device, emulator or separately installed Waydroid. Limit ADB to optional diagnostics of an authenticated ANR-owned instance. Never discover devices. Preserve the full suite and add failures as regression tests.

## 3. Interface Contracts

### 3.1 CLI (`anr`) Exit Codes (`runtime-core::exit_codes::ExitCode`)

| Code | Variant | Meaning |
| :--- | :--- | :--- |
| `0` | `Success` | Operation completed successfully |
| `2` | `ValidationError` | Invalid arguments, path traversal, or schema validation failure |
| `3` | `PolicyViolation` | Security/policy violation (root disabled, unsafe path, signature mismatch) |
| `4` | `DependencyOrCollision` | Module dependency unmet or `system/` file collision |
| `5` | `BootFailure` | Missing Android boot backend or failed policy hooks |
| `6` | `IpcUnreachable` | Local Android unavailable or policy socket unreachable |

### 3.2 Target host-to-Container & Launcher-to-Daemon IPC (`runtime-core::proto`)

- **Transport:** Line-delimited JSON-RPC 2.0 over Unix Domain Socket.
- **Host path:** `$XDG_RUNTIME_DIR/android-native-runtime/rootsvc.sock` (fallback: `/tmp/android-native-runtime-$UID/rootsvc.sock`).
- **Container path:** `/dev/anr/rootsvc.sock`.
- **Methods:** `su.authorize`, `runtime.status`, `module.list`, `module.install`, `module.toggle`, `module.remove`, `profile.list`, `profile.switch`, `snapshot.create`, `snapshot.rollback`, `app.install`, `app.update`, `app.launch`, `app.list`, `diag.report`.

### 3.3 SQLite Schema (`~/.local/share/android-native-runtime/state.db`)

Current host schema managed by `application-storage::db::StateDb`. One host inventory owner per package. Explicit shares grant inventory access only.
- `library_shares(package_name, profile_id)` grants local inventory visibility only. Never reuse legacy device grants.
- `profiles(id PK, name, kind CHECK('default'|'rooted'|'custom'), root_enabled, active, created_at)`
- `modules(id, version, version_code, name, author, description, dependencies_json, conflicts_json, enabled, profile_id, installed_at, PK(id, profile_id))`
- `root_policies(profile_id, package_name, uid, decision CHECK('allow'|'deny'|'prompt'), updated_at, PK(profile_id, package_name))`
- `audit_logs(id PK AUTOINCREMENT, ts, profile_id, package_name, uid, command, decision, reason)`
- `snapshots(id PK, profile_id, kind CHECK('manual'|'pre_module'|'pre_runtime_update'|'safe_mode'), manifest_json, created_at)`
- `applications(package_name PK, version_name, version_code, apk_path, sig_sha256, profile_id, abi, installed_at, updated_at)`
- `translation_cache(key PK, package_name, abi, backend, artifact_path, created_at)`

## 4. Build & Test Commands

```bash
cargo check --workspace --all-targets
cargo test --workspace
```

Preserve the approved egui frontend. Build a standalone local Android gaming platform for Linux x86-64. Follow ADR 0008. Require embedded root infrastructure in every product image with activation controlled per isolated profile. Follow docs/INTEGRATION.md through actual local execution before claiming product success.
