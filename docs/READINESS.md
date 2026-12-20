# Android execution readiness

**Release decision for 3b61b46 — engineering required before user acceptance testing.**
The first missing milestone is Phase 1, a reproducible Android boot and app execution baseline. No end-to-end section 21 criterion has been demonstrated in full. This does not imply every component failed a test.

## Follow-up on the host fixes

The findings below describe the original audit at 3b61b46. The follow-up enforces package ownership, explicit sharing and Android user selection. Local writes use private staging, signer checks and rollback on database commit failure. An interrupted directory swap can leave `apk.previous` for manual reconciliation. Cache eviction still operates per package. Do not treat metadata snapshots as save backups.

Host policy status is separate from Android checks. The production su commands refuse host execution. Binder probing no longer selects a mock implicitly. Experimental lowering supports a small X0 arithmetic leaf subset and rejects unimplemented operations. None of this establishes native execution of a game.

See [the guest procedure](COMPATIBILITY.md#5-launch-on-a-configured-android-guest) for profile assignment and account settings. The repository owner explicitly authorized public main for these changes. Live Android, Google sign-in, rendering, user isolation and comparative performance remain open.

At cd7ccb2, the locked offline workspace check passed and all 100 Rust tests passed with zero ignored or filtered. Four integration binaries (CLI contracts, module validation, module engine and core tests) ran under a Debian Linux VM with real mounts and namespaces. The remaining tests ran on the host, including temporary signed archives verified by apksigner and an ADB command contract with a stand-in. Xvfb smoke verification covered nine views. Screenshots of four signed manifest fixtures exercise the UI only.

## What was measured

- GitHub reported public visibility for `ryanistr/android-native-runtime`. The project is an independent Rust workspace with only an origin remote. There is no checked-in Waydroid source lineage or Android image. Cargo declares Apache-2.0 but there is no root LICENSE file. Resolve visibility, provenance and distribution terms before publication.
- The archived run for this commit passed 97 tests across 25 Rust test executables using a Debian Linux VM. This exercised real Linux mounts. The guest ran Linux test binaries. The ADB contract test in `tests/package_and_cache.rs` supplies a shell stand-in. The launcher smoke test covered nine egui views.
- A fresh CLI probe used disposable storage, no Android guest, no ADB, no Binder device and no GPU render node. The unsigned fixture contained only a text manifest and no executable code. It was never sent to a device. The importer labeled it arm64-v8a despite an empty native library inventory (apk.rs:340-345). Report an unknown or architecture-independent ABI instead. No HSR package, credentials or game assets were used.

## Blocking findings

1. **False readiness.** On the empty host, start and status returned running, and diagnostics reported ART, Bionic and Binder present. `crates/anr-cli/src/commands/runtime.rs:226-243` serves root RPC. `commands/diag.rs:79-88` writes literal booleans. `crates/launcher/src/state.rs:539-553` marks every service ready locally. Even the kernel branch of `crates/native-bridge/src/binder.rs:44` echoes the request. Separate host liveness, configured requirements and measured guest state. Fail closed on an absent guest or missing service.
2. **Cross-profile data loss.** Imported org.example.review under default, switched to rooted, listed it and removed it successfully. Switching back showed an empty list. A second run confirmed that a marker file inside the default application data directory disappeared. The CLI lists all profiles and removal accepts only a package name. `crates/application-storage/src/app_storage.rs:177-184` deletes the application directory. Scope every operation, path and cache entry by profile and package, migrate existing data with backups, and test deletion from the wrong profile before using real saves.
3. **Unsigned input accepted.** Local import succeeded for the manifest-only ZIP and assigned a signature field. `crates/package-manager/src/signature.rs:51-114` checks optional manifest digests and hashes archive material. These hashes do not authenticate a signer. Separate untrusted import from verified installation. Delegate signed package and split verification, update lineage and version enforcement to Android PMS. Use official apksigner for independent fixture checks. The probe establishes local acceptance only.
4. **Root boundary incomplete.** The CLI authorizes a request then starts a local process through `crates/anr-su/src/exec.rs:20-75`. Its defaults disable new user and mount namespaces. An environment string cannot assign an SELinux domain. See also `commands/root.rs:225-229` and `crates/module-engine/src/customize.rs:18-27` for conditional capability and network controls. Do not use host root or untrusted modules. Require guest-side execution with verified identity and confinement. No host privilege escalation was demonstrated.
5. **No working game translator.** In `crates/binary-translator/src/translator.rs:115-163` the emitter discards register operands and emits zero relative displacements for branches. The QEMU choice at lines 231–240 returns lowered bytes. It never invokes QEMU there. Validate a real dynamic backend on ARM64 JNI workloads before optimizing or trusting cached code.
6. **Package state can diverge.** The launch path in `crates/package-manager/src/launch.rs` checks a local record and asks an existing guest to launch by package name. It does not check guest version or signing identity. The launcher passes None to PMS sync (`state.rs:669`), selecting a local scan. Update snapshots hold metadata, and `manager.rs:148-190,277-302` invalidates cache and replaces files before the database commit. An interrupted update needs a recoverable journal or guest transaction and reconciliation.
7. **Missing performance and compatibility evidence.** Hardware selection and DMA-BUF descriptors do not demonstrate presentation. `binary-translator/src/bench.rs:104` builds synthetic instructions. No reproducible Android frame trace, HSR login, resource persistence, or matched Proton comparison has been established.

## Shared runtime acceptance matrix

| §21.10 | Current evidence | Evidence needed to close |
|---|---|---|
| 1. Headless boot | Host lifecycle model only | Clean image boot, real system services, working permission dialog with home UI suppressed |
| 2. Concurrent apps | Session bookkeeping only | Two live package PIDs and responsive activities on one guest |
| 3. Shared services | No guest process observation | Stable boot ID and system_server identity through both launches |
| 4. Independent data | Cross-profile deletion reproduced | Distinct Android UIDs and permissions, denied cross-reads, separate saves after restart |
| 5. Google services | External file probes only | Legitimately provisioned guest, live service binding and supported API call shared across apps |
| 6. WebView and auth | Readiness inferred from files | Real WebView navigation and official login callback with secrets excluded |
| 7. Install and update | Local file operations | PMS install and split update, signer rejection, user data retained after failed replacement |
| 8. Cache invalidation | Local library hash comparison and package eviction | Track real updated libraries through retranslation and preserve unaffected entries |
| 9. Root and modules | Host registry and sandbox tests | Guest overlays survive restart and update, default remains clean, rollback demonstrated |
| 10. Desktop windows | Launcher and window configuration | Two separate Android windows with hardware frame traces, audio and input |
| 11. Independent close | No session-to-window binding | Close A while B renders and shared service identities remain stable |
| 12. Recovery | Host socket start and stop | Kill and recover guest, verify safe mode, idle shutdown and no orphan processes |
| 13. Host boundary | Linux component tests only | Verify UID maps, mount, network and MAC policy, denied host writes and no host-side su dispatch |

## Reproduction and next decision

Run `cargo build --locked -p anr-cli` and `python3 scripts/review_runtime.py` in an isolated development environment. The script operates only on data it creates and logs current behavior. Its exit status reports completion of observation, not acceptance of the product. Review the individual JSON results. After fixes, add permanent negative regression tests and require a missing guest to report unavailable, unsigned input to remain untrusted, and foreign-profile removal to fail without file changes.

Prioritize a clean, unrooted x86-64 baseline with an audited external provider. Follow [the roadmap](ROADMAP.md) before requesting game downloads, account sign-in or performance testing.
