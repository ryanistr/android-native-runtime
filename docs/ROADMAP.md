# Delivery roadmap

Current gate: **Phase 2/3 and authenticated Play delivery remain open; a prepared-image Android execution baseline is measured.** On the prepared Waydroid-derived baseline, the production CLI boots the isolated guest, launches two apps on one boot with independent per-app Wayland windows, resizes and closes one independently, delivers pointer/key input to Android focus, and stops cleanly. Interactive account sign-in is reported working by the operator. A clean-room staging and deterministic pack recipe (`scripts/stage_anr_image.py` + `scripts/build_anr_image.py`) produces byte-identical images from open LineageOS VANILLA/MAINLINE inputs plus a caller-supplied authorized native-bridge overlay; generation `804d068d…` booted live through the production CLI (unrooted/rooted lifecycle, ARM64 mpv in its own KWin toplevel, no GMS packages). F-60 trimming, authenticated Play delivery, game validation, full Keystore enforcement, SELinux enforcing policy and FPS results remain open. Past M1–M6 labels track host development. Use the [13 acceptance checks](READINESS.md) to decide release readiness. A passing component suite cannot close an Android gate.

| Phase | Required work | Exit evidence |
|---|---|---|
| 0. Foundation | Maintain the public repository, Apache-2.0 license and upstream provenance. Review provider and image licenses, security model and supported versions. | Clean public build, reproducible image manifest with pinned revisions, licenses and image hashes |
| 1. Unrooted baseline | Stage trusted images, create an isolated Android container and boot it from ANR. Validate user mapping and Binder before enabling apps. Implement provider liveness, package sessions, task observation and stop. | Clean boot log, guest fingerprint, signed open-source x86-64 app launch, real surface and input, repeat after shutdown. Run two apps on one boot and close one independently. |
| 2. ARM64 execution | Evaluate a legitimately distributable Android Native Bridge. Compare dynamic translation with a native reference before AOT. | ARM64-only JNI fixture loads and returns correct results across threads, signals, TLS, NEON, atomics, callbacks, indirect branches and relocations. Record failures and overhead. |
| 3. Packages and data | Fix profile ownership before real data. Delegate split transactions and signer verification to PMS. Reconcile package events, snapshots and cache context. | Correct upgrade, rejected wrong signer, interrupted update, retained saves, asset-only cache reuse and native update retranslation |
| 4. Services | Validate networking, WebView, Keystore and permitted external GMS. Keep the no-GMS path working. | Redacted callback and licensing results, service identity across apps, separate unavailable/unknown/denied statuses |
| 5. Games | Start with redistributable GLES and Vulkan games. Inspect a legally obtained HSR release only after the open-source gate. | Package and split versions, ABIs, actual native dependencies, permissions, login, first interactive frame, resource update and restart. Record official integrity blockers and stop there. |
| 6. Optimization | Profile dynamic execution first. Benchmark AOT, cache policy, buffer sharing and headless image changes separately. | Differential correctness, service regressions and measured cold/warm cost for each change |
| 7. Desktop | Connect the existing launcher to the supervisor. Implement per-game display, input, controller, audio, clipboard, notifications and independent windows. | Two active windows, correct input focus, frame pacing, clean close and tested recovery |
| 8. Comparison | Run [benchmark protocol](BENCHMARKS.md). | Matched runs, raw traces and documented exclusions for four environments |

## Independent root and module milestone

After the unrooted baseline, verify the guest UID map, SELinux policy, mount propagation, capability restrictions and network isolation. Authenticate package identity inside Android. Add guest-only authorization, prompts and audit records. Validate profile overlays, dependency checks, restricted lifecycle hooks, ARM64 module handling and versioned rollback using licensed open-source fixtures. Require an unrooted negative control, a failed module boot and recovery, persistence across an APK update and denied host file writes. Neither a desktop switch nor a passing host hook test proves Android root compatibility.

## Ordered acceptance run

1. Build from a clean public checkout. Start the integrated supervisor and record its version, socket ownership, PID and instance identity. A policy socket alone fails this gate.
2. Provision a verified image generation through ANR. Reject mismatched, corrupt and partial updates. Verify private mounts, user mapping, Binder isolation, Android init and a stable boot ID. Prove Zygote, ART, system_server, PMS, AMS, WindowManager and SurfaceFlinger readiness.
3. Install a signed, redistributable x86-64 app through local PMS. Capture UID, PID, task, responsive input and window. Repeat with an ARM64-only JNI app and record executed bridge calls and output against a reference.
4. Require hardware renderer and presentation traces. Exercise two concurrent apps under one boot and system_server, close one and verify the other responds. Verify separate saves and accounts across profile switches, update and cold restart. Inject boot and update failures and demonstrate recovery.
5. Test a supported ARM64 game from a clean installation without external execution software or device setup. Record frame timestamps, errors and unsupported requirements. HSR login and full resource downloads need legitimate delivery and supported services. Publish only reviewed, redacted evidence.

Each gate needs direct evidence from ANR. Stop release validation at the first unmet prerequisite. Run independent component tests separately.

Section 15 priority order supersedes earlier numbering. Complete local boot first, then ARM64 and graphics, Google services, isolated profiles, embedded root activation, product integration and game benchmarks. Include inactive root infrastructure in every product image. Follow [live checks](INTEGRATION.md).
