# Local execution audit

**Decision — blocked before Android provisioning.** The audited public baseline is [26fb690](https://github.com/ryanistr/android-native-runtime/tree/26fb690), with host-only launcher work at 4f13b57. This records the state before the local-only correction. Paths below refer to that baseline, relative to `crates/` unless specified. Later changes are identified separately.

## Evidence and disposition

The locked workspace run at cd7ccb2 passed 100 component tests. The four mount-sensitive test executables used a Debian Linux VM. No Android guest was part of that run. Test names below identify reproducible evidence, including tests of models. The count measures no fraction of Android compatibility.

| Subsystem | Classification | Evidence and decision |
|---|---|---|
| Rust workspace and desktop UI | IMPLEMENTED AND VERIFIED | `launcher/src/app.rs`, `launcher/tests/launcher_tests.rs`. Xvfb smoke rendered nine views. Keep egui, treat desktop rendering as UI evidence only. |
| Host RPC service | IMPLEMENTED AND VERIFIED | `anr-cli/src/commands/runtime.rs::cmd_daemon` runs `RootRpcServer::serve`. Fresh start/status/stop returned scope host_policy_service with running true/true/false. No images appeared. Keep policy IPC, separate from Android startup. |
| Shared runtime lifecycle | PARTIALLY IMPLEMENTED | `runtime-core/src/lifecycle.rs::SharedRuntimeDaemon` accepts service and session events from callers. Its state transitions do not observe Android processes. Require process ownership, one boot generation, PID tracking and recovery. |
| Android provisioning and init | NOT IMPLEMENTED | `runtime-core/src/distribution.rs` validates component names. `application-storage/src/layout.rs` creates directories. No image acquisition, mount plan, Android init child, Zygote or System Server boot in cmd_start. |
| External launch and accounts | EXTERNAL DEPENDENCY | `package-manager/src/launch.rs` runs adb shell pm, am and settings intents. `tests/package_and_cache.rs::launch_requires_confirmation_from_selected_guest` supplied a shell script as adb. Remove this execution route. No evidence of Android login, data separation or launch. |
| Waydroid or AOSP integration | NOT IMPLEMENTED | No integrated upstream container, image build or runtime dependency in workspace manifests. No code currently boots an independent Waydroid install either. Reuse audited components with provenance. |
| APK inventory and updates | PARTIALLY IMPLEMENTED | `package-manager/src/{apk,signature,manager,pms_sync,updates}.rs`. Temporary apksigner keys, byte preservation, wrong signer, split validation and failed database commit tested. Local scans and supplied records are not live PMS. Require Android transactions, crash reconciliation and signer lineage. |
| Storage and profiles | PARTIALLY IMPLEMENTED | `application-storage/src/{db,profile,app_storage,snapshot}.rs`. Tests verify SQLite CRUD, host directory and owner guards. Local sharing did not install into an Android UID. Configuration snapshots omit game saves. |
| ARM64 translator | PARTIALLY IMPLEMENTED | `binary-translator/src/{elf,ir,translator}.rs`. ELF parsing, IR simulation, leaf lowering and cold/warm byte storage tests. No general relocations, ABI, atomic, NEON, memory, threading or signal support. QEMU backend selection rejects translation. No game binary executed. |
| Translation cache | IMPLEMENTED AND VERIFIED | `translation-cache/src/lib.rs`, `hybrid_translator_cold_vs_warm_cache`, `adv_pm_01_incremental_cache_update`. Verified host cache and invalidation only. No runtime retranslation of JNI libraries. |
| Framework, Native Bridge and Binder | PLACEHOLDER | `native-bridge/src/{framework,symbols,binder}.rs` store readiness flags, symbol descriptions and an explicit mock. Kernel transactions return Unsupported. `binder_transport_probes_and_transacts` echoes only in the mock. No Bionic, DEX, JNI or Binder transport execution. |
| Graphics and input | PARTIALLY IMPLEMENTED | `graphics-bridge/src/{backend,diagnostics,gralloc,frame_pacer}.rs`, `input-bridge/src/lib.rs`. Host library discovery, descriptor arithmetic, supplied durations and key mapping tests. No Android buffer import, fence, hardware frame or live input delivery. |
| Audio and standalone Android windows | NOT IMPLEMENTED | `input-bridge/src/lib.rs::AppWindowConfig` tests configuration. egui owns the launcher window. No guest audio stream, surface-to-window mapping or independent close evidence. |
| GMS, authentication and WebView | PLACEHOLDER | `native-bridge/src/gms_compat.rs` changes OAuth enum state. `root-manager/src/diagnostics.rs` probes external files. No AccountManager, WebView activity, GMS binding, certification or integrity result. |
| Root and modules | PARTIALLY IMPLEMENTED | `root-manager/src/{policy_store,server}.rs`, `module-engine/src/{registry,customize,hooks,overlay,recovery}.rs`. Linux tests exercise policy, namespaces and hooks. Both su commands deny host dispatch. No Android superuser or module lifecycle. Exclude untrusted scripts from deployment. |
| Android confinement | IMPLEMENTED BUT UNVERIFIED | `runtime-core/src/{sandbox,overlayfs}.rs` implement Linux primitives tested on Debian. An Android UID range, Binder domains, SELinux policy and GPU device boundary were never exercised together. |
| Game compatibility and performance | BLOCKED | `binary-translator/src/bench.rs` generates instructions. `graphics-bridge/src/frame_pacer.rs` consumes durations. No local game, authentication, resource download, presentation timestamps, GPU acceleration or Proton comparison. No FPS result. |

## Audit reproduction

At the audited revision, build the CLI and run `anr --json runtime start`, `status` and `stop` in disposable storage. Inspect the scope, child process and created files. The old CLI name is retained here solely to identify the historical finding. Review `git grep -n 'Command::new' 26fb690 -- crates` and the referenced tests. Do not connect any device. The historical Puzzles result in COMPATIBILITY.md used generated instructions. The development Android-x86 ISO download was stopped before boot and supplies no evidence.

The audit machine has no Binder filesystem, KVM device or GPU render node. KVM is unnecessary for the container design. The missing implementation alone prevents the baseline even on a better equipped computer. Follow [ADR 0006](adr/ADR-0006-local-runtime.md) and the [roadmap](ROADMAP.md) for acceptance.
