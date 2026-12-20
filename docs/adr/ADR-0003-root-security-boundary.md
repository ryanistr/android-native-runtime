# ADR-0003: Clean-Room Root & Host Security Boundary

- **Status:** Accepted (Boundary Implemented M1; `rootsvc` / `anr-su` Planned M3)
- **Date:** 2026-12-20

## Context

Users need optional Android root and module support without patching `boot.img` or installing third-party root manager APKs. Existing Android root frameworks (Magisk, KernelSU, APatch) are GPL-3.0; KernelSU and APatch inject hooks into the Linux kernel, which is unsafe on a shared host kernel.

## Decision

1. Implement a **clean-room, host-bridged root subsystem** (`anr-su` + `rootsvc` over `rootsvc.sock` JSON-RPC 2.0) with zero GPL-3.0 code in host crates.
2. Enforce `CLONE_NEWUSER` (Android `uid=0` mapped to unprivileged host UID), `CLONE_NEWNS`, `PR_SET_NO_NEW_PRIVS`, capability dropping (`CAP_SYS_MODULE`, `CAP_SYS_RAWIO`, `CAP_SYS_BOOT`, `CAP_MAC_ADMIN`, `CAP_NET_ADMIN`), and `seccomp-bpf` (`init_module`, `finit_module`, `kexec_load`, `pivot_root`, `bpf` -> `EPERM`).
3. Maintain compatibility with conventional module layouts (`module.prop`, `system/`, `customize.sh`, `post-fs-data.sh`, `service.sh`, `system.prop`, `uninstall.sh`) via sandboxed execution.

## Consequences

- Android root operations cannot escalate to host Linux `root` or load host kernel modules.
- Host policy store (`state.db`) remains the single source of truth for per-app `Allow`/`Deny`/`Prompt` decisions and audit logs.
