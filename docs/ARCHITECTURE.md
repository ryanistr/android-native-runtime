# Architecture

This document describes the system architecture of `android-native-runtime`, distinguishing **Implemented (M1)** components from **Proposed / Planned (M2–M5)** components.

## 1. High-Level Data Flow

```text
+-----------------------------------------------------------------------+
| Host User Space (Unprivileged Linux UID)                              |
|                                                                       |
|  anr-launcher (egui, M5)  /  anr CLI (M4)                             |
|         |                                                             |
|         v  Line-delimited JSON-RPC 2.0 (rootsvc.sock)                 |
|  Host Runtime Orchestrator                                            |
|   ├── runtime-core (M1: Implemented)                                  |
|   │     ├── exit_codes, proto, policy (AntiCheatPolicyGate)           |
|   │     ├── sandbox (CLONE_NEWUSER, CLONE_NEWNS, caps, seccomp-bpf)   |
|   │     ├── overlayfs (lowerdir:upperdir:workdir assembler)           |
|   │     └── lifecycle (BootState, Safe Mode on timeout/crash-loop)    |
|   ├── application-storage (M1: Implemented)                           |
|   │     ├── layout (~/.local/share/android-native-runtime/)           |
|   │     ├── db (SQLite state.db)                                      |
|   │     └── profile, snapshot, app_storage                            |
|   ├── root-manager & module-engine (M3: Planned)                      |
|   └── package-manager (M4: Planned)                                   |
+-----------------------------------------------------------------------+
          |
          |  [UserNS + MountNS + PR_SET_NO_NEW_PRIVS + CapDrop + Seccomp]
          v
+-----------------------------------------------------------------------+
| Android Container (Android uid 0..65535 -> Host unprivileged UID)     |
|                                                                       |
|  ├── /dev/anr/rootsvc.sock (bind-mounted host UDS)                    |
|  ├── anr-su & rootsvc daemon (M3: Planned)                            |
|  ├── OverlayFS merged rootfs (system, vendor, product)                |
|  └── binary-translator, native-bridge, graphics-bridge, input-bridge  |
|      (M2: Planned)                                                    |
+-----------------------------------------------------------------------+
```

## 2. Crate Modularity

### Implemented (M1)
- **`crates/runtime-core`**:
  - `exit_codes`: Canonical CLI/orchestrator exit codes (`0, 2, 3, 4, 5, 6`).
  - `proto`: JSON-RPC 2.0 request/response/error schemas and typed payloads for all 15 `rootsvc.sock` methods.
  - `sandbox`: `PR_SET_NO_NEW_PRIVS`, bounding capability drops (`CAP_SYS_MODULE`, `CAP_SYS_RAWIO`, `CAP_SYS_BOOT`, `CAP_MAC_ADMIN`, `CAP_NET_ADMIN`), classic BPF `seccomp` filter blocking `init_module`, `finit_module`, `kexec_load`, `pivot_root`, `bpf` on `x86_64`, and `unshare -Umr` user/mount namespace execution.
  - `overlayfs`: `OverlaySpec` validation, `lowerdir:upperdir:workdir` option formatting, backend detection (`UserNsTmpfsOverlay`, `LoopExt4Overlay`, `FuseOverlayFs`), ephemeral userns overlay execution, and sparse `ext4` creation via `mke2fs`.
  - `lifecycle`: `LifecycleManager` state machine (`Stopped -> StartingInit -> ZygoteReady -> BootCompleted -> ShuttingDown -> Stopped`) with automatic `SafeMode` transition on boot timeout or repeated failures.
  - `policy`: SELinux context constant (`u:r:runtime_su:s0`), AppArmor profile specification, and `AntiCheatPolicyGate` rejecting spoofing/bypass/signature-mutation actions.

- **`crates/application-storage`**:
  - `layout`: Manages `~/.local/share/android-native-runtime/{runtime,root,profiles,applications}` and `state.db`.
  - `db`: SQLite `state.db` connection manager with WAL mode, foreign keys, and 7 core tables (`profiles`, `modules`, `root_policies`, `audit_logs`, `snapshots`, `applications`, `translation_cache`).
  - `profile`: `ProfileManager` supporting `default` (unrooted), `rooted`, and `custom` profiles with atomic switching and deletion protection for `default`.
  - `snapshot`: `SnapshotStore` recording `manual`, `pre_module`, `pre_runtime_update`, and `safe_mode` manifests.
  - `app_storage`: `AppStorageStore` managing per-package `apk/`, `data/`, `cache/`, and `translated/` directories alongside SQLite metadata.

### Proposed / Planned (M2–M5)
- **M2:** `binary-translator`, `native-bridge`, `translation-cache`, `graphics-bridge`, `input-bridge`.
- **M3:** `root-manager`, `anr-su`, `module-engine`.
- **M4:** `package-manager`, `anr-cli`.
- **M5:** `launcher` (`anr-launcher` using `eframe`/`egui`).

## 3. Persistent Storage Layout (`~/.local/share/android-native-runtime/`)

```text
~/.local/share/android-native-runtime/
├── state.db
├── runtime/
│   ├── system/
│   ├── framework/
│   ├── vendor/
│   └── native-bridge/
├── root/
│   ├── modules/
│   └── logs/
├── profiles/
│   ├── default/        # Unrooted profile (no su, no module overlays)
│   ├── rooted/         # Rooted development profile (planned M3)
│   └── custom/         # User-defined profiles (planned M3)
└── applications/
    └── <package-name>/
        ├── apk/
        ├── data/
        ├── cache/
        └── translated/
```
