# ADR-0001: Technology Stack

- **Status:** Accepted (Implemented M1; Launcher & Bridges Planned M2–M5)
- **Date:** 2026-12-20

## Context

`android-native-runtime` requires low-level Linux namespace/seccomp/OverlayFS control, reliable IPC, persistent structured state, and a responsive native Linux desktop GUI, while also interfacing with Android userspace (C/C++/Java/JNI/Bionic) and Mesa graphics libraries.

## Decision

1. **Rust Cargo Workspace** for host orchestrator, storage, root/module management, package management, CLI, and bridge abstractions (`runtime-core`, `application-storage` in M1; remaining crates in M2–M5).
2. **SQLite (`rusqlite` linked against system `libsqlite3-dev`)** for persistent state (`state.db`: profiles, modules, root policies, audit logs, snapshots, applications, translation cache).
3. **Rust `eframe` / `egui`** (Planned M5) for the native desktop launcher (`anr-launcher`) with a Linear-inspired minimal UI and headless `Xvfb` smoke-testability.
4. **C/C++/Android Runtime Interop** (Planned M2–M3) where existing Android/Mesa ABIs require native symbols (`anr-su`, `native-bridge`, `graphics-bridge`).

## Consequences

- Memory-safe systems code for security-critical host boundaries (`sandbox`, `overlayfs`, `policy`, ZIP validation).
- Fast incremental builds and strong type-safe JSON-RPC 2.0 contracts across crates.
