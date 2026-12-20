# ADR-0002: Containerized Foundation Selection

- **Status** — Historical proposal. See ADR 0005 for the external provider evaluation.
- **Date:** 2026-12-20

## Context

Running Android games on Linux `x86_64` can be approached via full-system virtualization (QEMU / Android-x86 VM) or Linux containerization sharing the host kernel (Waydroid-style namespaces + Mesa + native bridge).

## Decision

Select a **Waydroid-inspired Linux container foundation** using `CLONE_NEWUSER`, `CLONE_NEWNS`, capability dropping, `seccomp-bpf`, and native Mesa GPU pass-through rather than full-system VM emulation.

## Rationale

- Eliminates double-kernel scheduling and virtualized GPU overhead.
- Enables direct DMA-BUF / Wayland / X11 window integration for standalone desktop app windows.
- Keeps memory footprint minimal and allows pre-init OverlayFS assembly before Android `init` starts `zygote`.

## Consequences

- Must enforce strict host-to-container privilege isolation (`ADR-0003`) because the host Linux kernel is shared.
- Hardware-backed TEE/StrongBox attestation is unavailable in a container (`docs/COMPATIBILITY.md`).
