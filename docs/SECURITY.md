# Security boundaries and open risks

**Development use only.** See [reproduced issues](READINESS.md). Do not run the launcher as host root, install untrusted modules or rely on the current profile model to protect real data.

## Observed controls and limits

- Linux tests exercise user and mount namespaces, capability filtering, no-new-privileges, seccomp and temporary OverlayFS. The helper in `runtime-core/src/sandbox.rs` maps a single UID and GID. A full Android UID range and an enforced Android SELinux domain remain unverified.
- `anr-su/src/exec.rs` contains a local execution helper for Linux tests. Root execution stays guest-only: the su entry point verifies caller identity through the in-guest `anr-root` broker and rejects host dispatch. The context environment variable is metadata; a host RPC peer UID does not authenticate a guest application package. The broker currently authorizes guest UID 0 locally when the host policy upstream is unreachable; ordinary-app allowlists and prompts are not implemented.
- Third-party Magisk/Zygisk modules run inside the Android guest as its root user through `/system/bin/anr-modules`: module trees are staged under the guest `/data/adb/modules`, merged with nested OverlayFS lower layers, and their boot scripts execute in the guest with the Android environment. Module install scripts run in a host-side user/mount/network namespace chroot without host system access. Host crates do not execute module code directly.
- Local-only GApps images may be staged with `--allow-external-gms` for compatibility testing. They are never committed, published or redistributed.
- Imports use [Android signing verification](https://source.android.com/docs/security/features/apksigning) through apksigner with an API 24 floor. Initial publisher identity is not pinned externally. Updates require the same certificate. Rotation and multiple signers are unsupported. Existing records with legacy archive hashes require independent revalidation. Back up data before migration. The default profile must never expose, remove or reuse a rooted profile's data.
- Verify host confinement through process credentials, mount tables and actual policy decisions. Reject unsafe configuration instead of falling back to host execution. Exercise failed boot, module disablement and journal recovery in an isolated guest.

## External services and release policy

Inside the isolated rooted guest profile, Play Integrity fixes, attestation compatibility layers, and anti-cheat/DRM compatibility modules are permitted for game compatibility. Never bypass host authentication, and never mutate or re-sign original APKs. Module-based integrity changes are guest-scoped; they do not grant host privileges and do not alter the host policy store. Treat [Play Integrity](https://developer.android.com/google/play/integrity/verdicts) responses as service decisions; availability, licensing, authentication, certification and device integrity are distinct. Report unobserved properties as unknown. Do not store tokens, account information, APKs, game data or proprietary Google components in Git or test artifacts. Review all public changes for sensitive data and revoke exposed credentials.

Embedded infrastructure must remain dormant when disabled. Verify guest denial, overlay removal and profile isolation independently. Host policy flags cannot prove Android root state. See [ADR 0008](adr/ADR-0008-minimal-image.md).
