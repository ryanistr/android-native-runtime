# AGENTS.md — Engineering Rules & Interface Contracts

This file defines mandatory engineering rules, security boundaries, and interface contracts for contributors and automated agents working on `android-native-runtime`.

## 1. Status Discipline (Implemented vs. Planned)

Always clearly distinguish:
- **Implemented (M1–M4):** `crates/runtime-core`, `crates/application-storage`, `crates/translation-cache`, `crates/binary-translator`, `crates/native-bridge`, `crates/graphics-bridge`, `crates/input-bridge`, `crates/root-manager`, `crates/anr-su`, `crates/module-engine`, `crates/package-manager`, `crates/anr-cli`, documentation, and ADRs.
- **Proposed / Planned (M5):** `launcher`, `packaging`.

Never fabricate benchmark numbers, compatibility test results, or claims for unimplemented components.

## 2. Clean-Room & Security Policies

1. **Zero GPL-3.0 Contamination:** Do not copy, link, or embed GPL-3.0 code from Magisk, KernelSU, APatch, or `waydroid_script` into host crates. Module compatibility (`module.prop`, `system/`, `customize.sh`, `post-fs-data.sh`, `service.sh`, `system.prop`, `uninstall.sh`) is implemented clean-room.
2. **No Anti-Cheat / DRM / Play Integrity Bypass:** `runtime-core::policy::AntiCheatPolicyGate` enforces that attestation fabrication, Play Integrity spoofing, anti-cheat bypass, DRM bypass, and APK signature mutation are strictly rejected (`ExitCode::PolicyViolation = 3`).
3. **Host Isolation:** Android `uid=0` inside the container must remain mapped to an unprivileged host UID via `CLONE_NEWUSER`. Never execute untrusted module scripts (`customize.sh`, `post-fs-data.sh`, `service.sh`) directly on the host.
4. **APK Signature Preservation:** Never modify or re-sign original APKs.
5. **Persistent Shared Headless Runtime per Profile (`F-59`):** Each active runtime profile runs a single persistent, shared headless Android userspace managed by the Rust daemon (`Stopped -> Initializing -> Ready -> Active -> Idle -> Stopping`). Never boot a separate Android OS instance per game launch.
6. **Minimal Headless Android Distribution (`F-60`):** Strip Android Launcher, home screen, wallpaper, boot animation, unused telephony, unnecessary SystemUI, and stock bloat apps while retaining `init`, Bionic, ART, Zygote, System Server, Binder, AMS, PMS, WMS, SurfaceFlinger, Keystore, Permission Controller, WebView, networking/audio/input/storage, Native Bridge, and system/auth/permission dialogs.
7. **External GMS Provisioning & Public Repo Policy (`F-61`, Implemented M3–M4):** Public repository hosting is permitted (per user's explicit override). However, NEVER commit proprietary binaries, APKs, Google binaries (GMS, Play Store, GSF, DroidGuard), or credentials to the repository. External provisioning only; share GMS processes across apps in the same runtime instance without spoofing or fabricating attestation verdicts.

## 3. Interface Contracts

### 3.1 CLI (`anr`) Exit Codes (`runtime-core::exit_codes::ExitCode`)

| Code | Variant | Meaning |
| :--- | :--- | :--- |
| `0` | `Success` | Operation completed successfully |
| `2` | `ValidationError` | Invalid arguments, path traversal, or schema validation failure |
| `3` | `PolicyViolation` | Security/policy violation (spoofing attempt, root disabled, signature mismatch) |
| `4` | `DependencyOrCollision` | Module dependency unmet or `system/` file collision |
| `5` | `BootFailure` | Runtime boot timeout or crash loop (Safe Mode triggered) |
| `6` | `IpcUnreachable` | Daemon / Unix domain socket unreachable |

### 3.2 Host-to-Container & Launcher-to-Daemon IPC (`runtime-core::proto`)

- **Transport:** Line-delimited JSON-RPC 2.0 over Unix Domain Socket.
- **Host path:** `$XDG_RUNTIME_DIR/android-native-runtime/rootsvc.sock` (fallback: `/tmp/android-native-runtime-$UID/rootsvc.sock`).
- **Container path:** `/dev/anr/rootsvc.sock`.
- **Methods:** `su.authorize`, `runtime.status`, `module.list`, `module.install`, `module.toggle`, `module.remove`, `profile.list`, `profile.switch`, `snapshot.create`, `snapshot.rollback`, `app.install`, `app.update`, `app.launch`, `app.list`, `diag.report`.

### 3.3 SQLite Schema (`~/.local/share/android-native-runtime/state.db`)

Managed by `application-storage::db::StateDb`:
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
