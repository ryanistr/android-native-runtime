# Security Architecture & Threat Model

## 1. Threat Model & Core Invariant

The primary security invariant of `android-native-runtime` is:
> **Android `uid=0` (`root`) inside the container MUST NEVER equate to host Linux `root` or gain write access to host filesystems or host kernel state.**

## 2. Container-to-Host Security Boundary (**Implemented in `runtime-core` M1**)

1. **User Namespace Isolation (`CLONE_NEWUSER`, `F-16`):**
   - Container UIDs `0..65535` map to unprivileged host UIDs (`unshare -Umr` or `subuid`/`subgid` mapping).
   - Inside the container, processes may hold `uid=0` for Android system/root operations while remaining unprivileged on the host kernel.
2. **Mount Namespace & `PR_SET_NO_NEW_PRIVS` (`F-17`):**
   - Private `CLONE_NEWNS` isolates all OverlayFS mounts (`/system`, `/vendor`, `/product`).
   - `prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)` prevents privilege escalation via setuid binaries or file capabilities.
3. **Linux Capability Dropping (`F-18`):**
   - Drops bounding capabilities via `PR_CAPBSET_DROP`:
     - `CAP_SYS_MODULE` (16)
     - `CAP_SYS_RAWIO` (17)
     - `CAP_SYS_BOOT` (22)
     - `CAP_MAC_ADMIN` (33)
     - `CAP_NET_ADMIN` (12)
4. **Seccomp-BPF Syscall Filtering (`F-19`):**
   - Classic BPF filter (`PR_SET_SECCOMP`, `SECCOMP_MODE_FILTER`) verifying `AUDIT_ARCH_X86_64` and returning `EPERM` for:
     - `init_module`
     - `finit_module`
     - `kexec_load`
     - `pivot_root`
     - `bpf`
5. **SELinux & AppArmor Confinement (`F-20`):**
   - Controlled in-container root domain constant `u:r:runtime_su:s0`.
   - Host AppArmor profile specification (`AppArmorProfileSpec`) restricting host filesystem writes and raw kernel/module access.

## 3. Clean-Room Root & Module Security (**M1 Policy / M3 Implementation**)

- **Clean-Room Zero-GPL-3.0 Implementation:** `anr-su`, `rootsvc`, `root-manager`, and `module-engine` are clean-room Rust implementations containing zero GPL-3.0 code from Magisk, KernelSU, or APatch.
- **Zero Host Execution of Untrusted Scripts:** Module `customize.sh` scripts (Planned M3) will execute strictly inside a network-disabled temporary user/mount namespace, never on the host.
- **Safe ZIP Extraction (Planned M3):** Archive extraction will reject `..` traversal, absolute paths, and symlink escapes prior to staging.
- **OverlayFS Path Validation (`runtime-core::overlayfs`, Implemented M1):** Rejects empty `lowerdir` lists, `..` components, and `,` / `:` characters that could inject mount options.
- **Safe Mode & Rollback (`runtime-core::lifecycle`, Implemented M1 / M3):** Boot timeouts or repeated crash loops automatically transition to `SafeMode` with overlays and root disabled.

## 4. Non-Spoofing & Anti-Cheat Policy Gate (`F-44`, **Implemented M1**)

`runtime-core::policy::AntiCheatPolicyGate` strictly rejects:
- `IntegritySpoof` (Play Integrity verdict spoofing)
- `AttestationFabrication` (TEE/StrongBox key attestation fabrication)
- `AntiCheatBypass`
- `DrmBypass`
- `SignatureModification` (APK signature tampering)

All such actions return `ExitCode::PolicyViolation` (`3`).
