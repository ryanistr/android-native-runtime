# Delivery roadmap

Current gate: **Phase 1 has no demonstrated Android execution baseline.** Past M1–M6 labels track host development. Use the [13 acceptance checks](READINESS.md) to decide release readiness. A passing component suite cannot close an Android gate.

| Phase | Required work | Exit evidence |
|---|---|---|
| 0. Foundation | Resolve private hosting, root license and upstream provenance. Review provider and image licenses, security model and supported versions. | Private remote verified, reproducible provider manifest with pinned revisions, licenses and image hashes |
| 1. Unrooted baseline | Boot an unmodified Waydroid session on a disposable compatible Linux host. Validate user mapping and Binder before enabling apps. Implement provider liveness, package sessions, task observation and stop. | Clean boot log, guest fingerprint, signed open-source x86-64 app launch, real surface and input, repeat after shutdown. Run two apps on one boot and close one independently. |
| 2. ARM64 execution | Evaluate a legitimately distributable Android Native Bridge. Compare dynamic translation with a native reference before AOT. | ARM64-only JNI fixture loads and returns correct results across threads, signals, TLS, NEON, atomics, callbacks, indirect branches and relocations. Record failures and overhead. |
| 3. Packages and data | Fix profile ownership before real data. Delegate split transactions and signer verification to PMS. Reconcile package events, snapshots and cache context. | Correct upgrade, rejected wrong signer, interrupted update, retained saves, asset-only cache reuse and native update retranslation |
| 4. Services | Validate networking, WebView, Keystore and permitted external GMS. Keep the no-GMS path working. | Redacted callback and licensing results, service identity across apps, separate unavailable/unknown/denied statuses |
| 5. Games | Start with redistributable GLES and Vulkan games. Inspect a legally obtained HSR release only after the open-source gate. | Package and split versions, ABIs, actual native dependencies, permissions, login, first interactive frame, resource update and restart. Record official integrity blockers and stop there. |
| 6. Optimization | Profile dynamic execution first. Benchmark AOT, cache policy, buffer sharing and headless image changes separately. | Differential correctness, service regressions and measured cold/warm cost for each change |
| 7. Desktop | Connect the existing launcher to the supervisor. Implement per-game display, input, controller, audio, clipboard, notifications and independent windows. | Two active windows, correct input focus, frame pacing, clean close and tested recovery |
| 8. Comparison | Run [benchmark protocol](BENCHMARKS.md). | Matched runs, raw traces and documented exclusions for four environments |

## Independent root and module milestone

After the unrooted baseline, verify the guest UID map, SELinux policy, mount propagation, capability restrictions and network isolation. Authenticate package identity inside Android. Add guest-only authorization, prompts and audit records. Validate profile overlays, dependency checks, restricted lifecycle hooks, ARM64 module handling and versioned rollback using licensed open-source fixtures. Require an unrooted negative control, a failed module boot and recovery, persistence across an APK update and denied host file writes. Neither a desktop switch nor a passing host hook test proves Android root compatibility.
