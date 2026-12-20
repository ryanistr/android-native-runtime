# Shared Android runtime architecture

## Current data flow

```mermaid
flowchart LR
    UI[egui launcher] --> Model[Profile to guest serial and Android user]
    CLI[anr runtime start] --> RPC[Host root RPC server]
    UI --> PM[Host package manager]
    CLI --> PM
    PM --> Store[SQLite and APK copies]
    PM --> ADB[Check services and APK bytes, enable or launch per user]
    Model --> ADB
    ADB --> Guest[Previously provisioned guest with app installed]
```

The host server does not provision the guest. Import, guest installation and activity launch are distinct operations. One local owner can grant read access to a package to other profiles. Profiles can target different users on one trusted guest. Android owns app data, login and account management. The launcher checks installed APK bytes before requesting an activity. See [the audit](READINESS.md).

## Target design

```mermaid
flowchart TD
    UI[Desktop launcher and CLI] -->|Authenticated profile IPC| D[One Rust supervisor per profile]
    D --> Provider[Android provider adapter]
    D --> DB[Profile storage and recovery journal]
    Provider --> Init[Android init and Binder]
    Init --> ART[Zygote and ART]
    ART --> SS[System Server]
    SS --> AMS[Activity and window managers]
    SS --> PMS[Package manager and permissions]
    SS --> Services[Keystore, WebView, networking, audio and input]
    SS --> Google[Optional externally provisioned Google services]
    Google --> Store[Play Store]
    Store --> PMS
    PMS --> Events[Verified package events]
    Events --> D
    Events --> Cache[Translation cache]
    AMS --> A[App A with private UID and data]
    AMS --> B[App B with private UID and data]
    A --> Bridge[Native Bridge and Bionic]
    B --> Bridge
    Bridge --> Dynamic[ARM64 dynamic execution]
    Dynamic --> Cache
    Dynamic -. measured hot code .-> AOT[Optional AOT]
    AOT --> Cache
    A --> SF[SurfaceFlinger and gralloc]
    B --> SF
    SF --> GPU[Mesa Vulkan or EGL, DMA-BUF and fences]
    GPU --> Windows[Separate Wayland windows]
    D --> Policy[Optional profile root policy and audit]
    Policy --> GuestRoot[Guest-only superuser and module service]
    GuestRoot --> Overlay[Private overlays and safe-mode rollback]
    Overlay --> Init
```

The provider owns Android boot, package transactions and application execution. Use the external Waydroid baseline in [ADR 0005](adr/ADR-0005-shared-provider.md) first. Keep stock framework services until differential tests justify trimming launcher, wallpaper, boot animation or telephony. Preserve system dialogs, permission and authentication activities. Android owns GMS processes and binding lifetimes. Never infer certification from provisioning.

```mermaid
stateDiagram-v2
    [*] --> Stopped
    Stopped --> Initializing: first request under profile lock
    Initializing --> Ready: boot and service probes pass
    Initializing --> Failed: timeout
    Ready --> Active: first confirmed activity
    Active --> Active: sessions remain
    Active --> Ready: final session ends
    Ready --> Idle: persistence enabled
    Idle --> Active: new request
    Idle --> Stopping: idle deadline
    Active --> Stopping: explicit stop
    Ready --> Stopping: no persistence
    Active --> Failed: guest lost
    Failed --> Initializing: bounded retry
    Failed --> SafeMode: repeated failure
    SafeMode --> Initializing: authorized recovery without overlays
    Stopping --> Stopped: children reaped
```

Acquire a per-profile lock before hooks or boot. Bind IPC and session records to an authenticated peer, profile and boot generation. Require boot completion plus live activity, package, window, compositor and Binder probes. Report optional service failures independently. Track package, Android user, task, PID and window events. Reconcile after reconnect. Never assign a fabricated PID or automatically infer guest readiness from a host socket.

## Target persistence and updates

Use private profile volumes for Android data and one package record per profile and package. Preserve Android ownership, labels and permissions for /data/user, /data/app, emulated external storage and OBB files. Keep root configuration, overlays, logs, snapshots and caches profile-scoped. Migrate old package-only paths explicitly. Refuse ambiguous ownership.

```mermaid
flowchart LR
    Source[Play delivery or local APK set] --> Check[Validate package, splits, version and signer lineage]
    Check --> Stage[Journal previous state and stage PMS session]
    Stage --> Commit{Guest commit succeeds}
    Commit -->|No| Restore[Abandon and reconcile previous version]
    Commit -->|Yes| Read[Read installed identity and library hashes]
    Read --> Diff{Library or execution context changed}
    Diff -->|Yes| Rebuild[Invalidate affected translations and regenerate]
    Diff -->|No| Reuse[Reuse validated entries]
    Rebuild --> Test[Launch, verify data and record result]
    Reuse --> Test
```

Cache identity must cover package and profile, source library digest, translator build and settings, guest ABI and bridge version, target CPU architecture and features, and dependency versions. Asset downloads remain app-managed. Separately journal OS, root, module and translation backend updates. A failed framework upgrade must support rollback with root disabled.
