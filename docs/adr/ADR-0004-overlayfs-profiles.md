# ADR-0004: OverlayFS & Isolated Runtime Profiles

- **Status:** Accepted (Implemented M1 in `runtime-core::overlayfs` & `application-storage::profile`)
- **Date:** 2026-12-20

## Context

Systemless Android modifications (`/system`, `/vendor`, `/product`) affect the entire running Android instance. Modifying base runtime images directly breaks clean unrooted execution and makes rollback error-prone. Furthermore, in containerized environments where `/` is already an `overlay`, direct `mount -t overlay` on `/tmp` or `~/.local` fails without user namespaces or a backing filesystem.

## Decision

1. Use **per-profile Linux OverlayFS stacks** (`lowerdir:upperdir:workdir`):
   - `profiles/default/`: Unrooted profile with clean `runtime/` mounts, zero `su`, and zero overlays.
   - `profiles/rooted/`: Rooted development profile (Planned M3).
   - `profiles/custom/`: User-defined module profiles (Planned M3).
2. Support three OverlayFS backends in `runtime-core::overlayfs`:
   - `UserNsTmpfsOverlay`: `unshare -Umr` + `tmpfs` + `mount -t overlay` (verified on host DevBox for ephemeral/test mounts).
   - `LoopExt4Overlay`: Sparse `ext4` loopback image via `mke2fs` for persistent disk-backed `upperdir`/`workdir`.
   - `FuseOverlayFs`: `fuse-overlayfs` fallback when available.

## Consequences

- Base `runtime/` images remain strictly read-only and shared across all profiles.
- Disabling root or entering `SafeMode` simply omits module `upperdir` layers without mutating base images.
