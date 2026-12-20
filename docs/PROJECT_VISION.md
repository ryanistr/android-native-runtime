# Project Vision: `android-native-runtime`

## Overview

`android-native-runtime` is a general-purpose Android application and gaming compatibility runtime for Linux `x86_64`. Conceptually analogous to Wine/Proton for Windows titles on Linux, it aims to run unmodified `arm64-v8a` and `x86_64` Android games and applications directly on a Linux desktop with native GPU acceleration, isolated per-application storage, and an integrated desktop launcher.

While **Honkai: Star Rail** serves as an initial motivating workload for compatibility research, the runtime is architected as a reusable, game-independent platform—avoiding game-specific hacks or APK modifications.

## Core Design Pillars

1. **Containerized Execution over Heavy Virtualization (Implemented M1 Core / Planned M2+)**
   - Uses Linux namespaces (`CLONE_NEWUSER`, `CLONE_NEWNS`), capability dropping, `PR_SET_NO_NEW_PRIVS`, and `seccomp-bpf` rather than full-machine hardware emulation, sharing the host Linux kernel safely while keeping Android `uid=0` unprivileged on the host.
2. **Hybrid AOT/JIT ARM64-to-x86-64 Translation (Proposed / Planned M2)**
   - Establishes a deterministic dynamic/JIT execution baseline paired with an incremental translation cache (`translation-cache`) and ahead-of-time optimization passes (`binary-translator`), plus a native library bridge (`native-bridge`) for JNI, Bionic, and Vulkan/GLES calls.
3. **Native Linux Graphics & Input (Proposed / Planned M2)**
   - Routes Android graphics surfaces through Mesa Vulkan/GLES, Gralloc, and DMA-BUF to Wayland/X11 windows (`graphics-bridge`), with per-app standalone windows, FPS limits, and keyboard/mouse/controller mapping (`input-bridge`).
4. **Clean-Room Integrated Root & Systemless Module Management (M1 Foundation / Planned M3)**
   - Provides optional, per-profile root management without patching `boot.img` or installing third-party root manager APKs.
   - Uses Linux OverlayFS (`lowerdir:upperdir:workdir`) to keep base Android images immutable (`default` unrooted profile vs. `rooted` and `custom` profiles).
   - Supports conventional module layouts (`module.prop`, `system/`, `customize.sh`, `post-fs-data.sh`, `service.sh`, `system.prop`, `uninstall.sh`) with sandboxed installation, dependency/collision checks, and automatic Safe Mode + snapshot rollback.
5. **Isolated Persistent Storage & Decoupled Updates (Implemented M1)**
   - Stores runtime images, root/module registry, profiles, and per-package app data under `~/.local/share/android-native-runtime/` with SQLite-backed state (`state.db`).
   - Decouples APK/asset updates from framework, translation, and root/module updates.
6. **Desktop Integration & Diagnostics (Planned M4–M5)**
   - Exposes all runtime, profile, app, root, module, and diagnostic controls through both a scriptable `anr` CLI (`--json`) and a native Rust + `egui` desktop launcher (`anr-launcher`).
   - Provides transparent Play Integrity, TEE/StrongBox, and root/emulator detection diagnostics without spoofing or anti-cheat bypasses.
