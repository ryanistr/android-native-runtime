# Security boundaries and open risks

**Development use only.** See [reproduced issues](READINESS.md). Do not run the launcher as host root, install untrusted modules or rely on the current profile model to protect real data.

## Observed controls and limits

- Linux tests exercise user and mount namespaces, capability filtering, no-new-privileges, seccomp and temporary OverlayFS. The helper in `runtime-core/src/sandbox.rs` maps a single UID and GID. A full Android UID range and an enforced Android SELinux domain remain unverified.
- `anr-su/src/exec.rs` contains a local execution helper for Linux tests. Both production su entry points refuse host dispatch even after policy approval. The context environment variable is metadata. A host RPC peer UID does not authenticate a guest application package. Keep Android root disabled until a guest-only service can verify caller identity and reject host execution.
- Module extraction and disposable hook tests exist. The module runner requires user, mount and network namespaces. The host chroot uses host tools. Require guest execution, private mounts, read-only system paths, resource limits and explicit network policy before third-party modules.
- Imports use [Android signing verification](https://source.android.com/docs/security/features/apksigning) through apksigner with an API 24 floor. Initial publisher identity is not pinned externally. Updates require the same certificate. Rotation and multiple signers are unsupported. Existing records with legacy archive hashes require independent revalidation. Back up data before migration. The default profile must never expose, remove or reuse a rooted profile's data.
- Verify host confinement through process credentials, mount tables and actual policy decisions. Reject unsafe configuration instead of falling back to host execution. Exercise failed boot, module disablement and journal recovery in an isolated guest.

## External services and release policy

Never bypass authentication, attestation, anti-cheat, DRM or package signatures. Treat [Play Integrity](https://developer.android.com/google/play/integrity/verdicts) responses as service decisions. Availability, licensing, authentication, certification and device integrity are distinct. Report unobserved properties as unknown. Do not store tokens, account information, APKs, game data or proprietary Google components in Git or test artifacts. Review all public changes for sensitive data and revoke exposed credentials.

Embedded infrastructure must remain dormant when disabled. Verify guest denial, overlay removal and profile isolation independently. Host policy flags cannot prove Android root state. See [ADR 0008](adr/ADR-0008-minimal-image.md).
