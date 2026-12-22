# Product acceptance and live testing

**Clean-checkout status.** Without provisioned images `python3 scripts/review_runtime.py` returns exit 5 at startup. On the prepared baseline below, Android boot, Play Store presentation, per-app windows and input delivery have been observed; authenticated Play delivery, game download and FPS results do not exist. See [source audit](EXECUTION_AUDIT.md), [runtime gates](READINESS.md) and [installation](INSTALLATION.md).

**Observed 2026-12-22 (production per-app display and input path).** Through the production supervisor and CLI (`anr runtime supervise default off`, `anr app launch <package>`), ARM64 mpv and Play Store (`com.android.vending` 35.0.15-21) each opened an independent native SDL3 Wayland toplevel backed by a guest `VirtualDisplay` + `ImageReader` helper under UID 1000; KWin listed both as simultaneous independent `resizeable`/`moveable`/non-hidden toplevels. Resizing Play Store to a 1000×640 client area resized its guest display from 800×600 to 1000×640; duplicate launch of an active package was rejected; closing either window (KWin `closeWindow()`) removed only that app's display/helper/socket and left the other session alive; `runtime stop` cancelled the active display cleanly and removed `runtime/displays`. On Play Store session 1/display 2 (KWin frame 300,200 808×640 → client 304,234 800×600), pointer click through the presenter moved guest focus from Play Store to GMS `PreAddAccountActivity` then `MinuteMaidActivity`; an evdev `KEY_ESC` (Android BACK) moved focus to `AccountAddedActivity` with no `ANR_INPUT_ERROR` entries. The operator reports interactive account sign-in works; authenticated Play delivery (download/install) is not yet verified. Play Store import required raising the APK ZIP entry cap from 4096 to 16384 (Phonesky has 4126 entries). WebView content renders with `loadDataWithBaseURL()`; the earlier blank page used `loadData()` with CSS `#`. The production guest allocator AIDL v1 probe passes (`IAllocator/default`, stride 128, import/free=2, `init.svc.anr-allocator=running`). Keystore services run and `keystore_cli_v2` generates/verifies/deletes a software key, but RSA decrypt fails (`User ECDH key missing`, `ErrorCode -38`; no StrongBox/TEE Remote Provisioner). SELinux reports `Disabled` with no `/sys/fs/selinux` or `selinux` in `/proc/filesystems`, so enforcing policy cannot be verified in this environment. Host offline checks passed 169 tests with zero failures; launcher smoke rendering passed on nested headless KWin (`--smoke-test --verify-views`, exit 0, all 8 views). `scripts/build_anr_image.py` deterministically repacks the prepared tree (`fb429a20…`, two identical builds, `e2fsck -fn` clean) using a subordinate-id user namespace for Android-owned files. `scripts/stage_anr_image.py` now stages a fresh open-source LineageOS 20.0 VANILLA/MAINLINE base plus a caller-supplied authorized native-bridge overlay, applies the ANR boot contract and embedded root/allocator assets, rejects GMS package directories, and records provenance in `staging.json`; repeated stage/build runs produced identical system (`4fa4f55b…`), vendor (`1206a6b7…`) and manifest/generation `804d068d…`, both `e2fsck -fn` clean. Generation `804d068d…` was then booted live through the production CLI on read-only idmapped loop mounts: `runtime start` ready in ~59 s (unrooted, `network_validated=true`), `restart rooted on` ready (~54 s) with `init.svc.anr-root=running`, `restart default off` ready (~48 s), and `stop` clean. The guest reported Android 13/API 33 with `ro.anr.headless=1`, ARM64/x86 abilists, `sys.boot_completed=1`, `system_server`/`surfaceflinger`/`zygote`/`anr-allocator` running, and 154 packages with no GMS/Play Store packages (AOSP WebView present). ARM64 `is.xyz.mpv` launched on display 2 (`ndk_translation: Initialized NDK translation (aarch64)`) with its own 808×640 KWin toplevel. A conservative `--trim` F-60 run removed 46 stock media/launcher/wallpaper/telephony/boot-animation paths, producing generation `e8f1ffa2…` (`system.img` `a38c550c…`, unchanged vendor `1206a6b7…`, both `e2fsck -fn` clean; 4682 vs 4955 inodes, 406936 vs 472309 blocks). Booted live from read-only idmapped loop mounts: ready in ~47 s (`init_pid=1774246`, unrooted), Android 13/API 33, `ro.anr.headless=1`, ARM64/x86 abilists, `sys.boot_completed=1`, `system_server`/`surfaceflinger`/`zygote`/`anr-allocator` running, 110 packages (down from 154), no GMS/Play Store packages, AOSP WebView/Settings/SystemUI/PermissionController/PackageInstaller/DocumentsUI/NetworkStack/KeyChain/CertInstaller/LatinIME retained. ARM64 `is.xyz.mpv` launched on display 2 with its own 808×640 KWin toplevel; `com.anr.wvprobe` rendered `WebView OK`; the permission test APK displayed `GrantPermissionsActivity`; `restart rooted on` ready in ~50 s (`init_pid=1779466`, `init.svc.anr-root=running`); `stop` clean. The trim is conservative and live-validated without a `module-info.json` dependency audit. The local overlay is restricted and not redistributed. Packaging (`packaging/build-dist.sh`) and pinned `install.sh` (`scripts/test_install.sh`) passed. Remaining live gaps: authenticated Play delivery, game validation, full Keystore enforcement, SELinux enforcing policy, dependency-metadata-audited F-60 trimming beyond the conservative profile, and the restricted native-bridge overlay.

**Observed 2026-12-21 (baseline image only).** The production CLI now boots an isolated guest (`anr runtime start` → ready; `restart rooted on` / `restart default off` confirm the root broker state; `stop` works) and the Play Store sign-in activity is focused. A trimmed variant (home launcher, wallpapers, boot animation, SystemUI removed; `qemu.hw.mainkeys=1`; density 160) boots with no StatusBar/NavigationBar windows and ARM64 mpv logs `NDK translation (aarch64)`. Guest internet was verified when slirp runs (Ethernet CONNECTED `IS_VALIDATED`, ping 8.8.8.8 and play.google.com), but `slirp4netns` is missing from the host PATH while the runtime spawns it by name. On the trimmed image the production CLI lifecycle is verified (`start`, `restart rooted on` → rooted=true, `restart default off` → rooted=false, `stop`; on the latest generation the initial `start` reached ready at 258 s). Reported by the user on the running baseline: fullscreen window, phone-scale density (now set to 160), and unreliable guest internet. This is a conventional baseline, not the ANR minimal product image; interactive window resizing remains unconfirmed (KWin reports no fixed-size hints, but its scripting API cannot set geometry, so a human drag is needed) (the guest window is a non-fullscreen 1280x800 toplevel, `fs=false resizeable=true` per KWin). Further trimming removed 62 stock APKs in eight measured batches → 107 runtime packages, tree 1736 MB, boot 46-49 s, Play Store focused and ARM64 mpv still logging `NDK translation (aarch64)`. WebView content does not render yet: the isolated gid abort is fixed by the namespace mapping, but the page stays blank although the WebView package is installed.

## Section 15 reassessment

| Requirement | Status | Evidence or remaining test |
|---|---|---|
| 15.6 Installation | Partial | install.sh builds pinned host tools. No signed release, automatic system dependencies or supervisor registration. Other distros unverified. |
| 15.7 Setup | Partial | application-storage/src/images.rs verifies local or HTTPS pairs. Missing signed catalog, first-launch orchestration, licensed components, boot and recovery. |
| 15.9, 15.22 Library | Partial | launcher/src/views/apps.rs and package-manager import host APKs (including Phonesky after raising the APK ZIP entry cap) and show supported icons; CLI `app launch` starts real per-app displays. No live PMS synchronization, Play delivery, task state or update notifications. |
| 15.19–20 Windows | Partial | Production supervisor/CLI opens independent SDL3 Wayland toplevels for mpv and Play Store via guest `VirtualDisplay`s; resize, duplicate rejection, per-window close, clean shutdown and pointer/back-key input focus observed on Play Store. Simultaneous input on two apps, taskbar/minimize/restore, fullscreen and audio remain unverified. |
| 15.10–13 Persistence | Partial | Supervisor owns one persistent guest boot across mpv and Play Store launches and cleans displays on close/stop. Launcher lifecycle model only; no idle timer, managed Android task recovery or shared-boot persistence evidence beyond the observed generation. |
| 15.14–15 Profiles | Partial | SQLite and directories support local name, create, switch, sharing and confirmed deletion. Missing Android user isolation, rename UI, usage, backup and restore, per-instance controls. |
| 15.16 Accounts | Missing | No AccountManager client or functional accounts tab. Legacy device accounts retired. |
| 15.17 Play Store | Partial | Phonesky 35.0.15-21 imports and launches in an independent window on the local guest; interactive sign-in flow opens GMS account activities and operator reports sign-in works, but authenticated license/delivery untested. |
| 15.25–27 Live tests | Blocked | Local boot, two-window presentation and input focus observed; Play delivery and game live tests remain blocked on authenticated delivery. See protocol below. |
| 15.28 Evidence | Partial | Legacy device dispatch removed. Binder echo is a mock. Live display/guest boot evidence observed; OAuth state, policies, root controls, system settings and lifecycle models have no live Android enforcement. |
| 15.32 Final product | Partial | ARM64 mpv and Play Store render in independent local toplevels through the production CLI; no signed game, Play delivery or full product validation. |
| 15.29–33 Reassessment | Documented | See [ADR 0007](adr/ADR-0007-product-provisioning.md) and [roadmap](ROADMAP.md). |

## Reproduce component checks

After the README build run `python3 scripts/test_provisioning.py`. It uses a disposable loopback HTTPS server, a generated local certificate, two empty ext4 filesystems and the compiled CLI. It rejects HTTP, untrusted TLS, a mismatched manifest and damaged vendor bytes, retries cleanly, verifies stored content and reuses it offline. An expected startup refusal protects the distinction between validation and activation. This is a transport regression test. Run `bash scripts/test_install.sh` for a networked installation test in temporary HOME. Preserve the failing Android probe separately.

## Required real Play Store run

Stop at the first unmet dependency. Use only the ANR-owned instance. Never use device discovery, external emulators, mirroring or fake accounts. Record revision, host, image pins, redacted stage results and exit status.

1. Build or install our application.
2. Launch the existing native frontend.
3. Start our runtime daemon.
4. Provision our Android environment.
5. Provision the required translation backend.
6. Provision supported Google services.
7. Initialize a dedicated test profile.
8. Open the Google Accounts section.
9. Authenticate the authorized Google account.
10. Verify actual Android AccountManager state.
11. Open the real Google Play Store.
12. Verify account recognition.
13. Search for a free application or game.
14. Install it through Play Store.
15. Verify package installation.
16. Verify automatic launcher synchronization.
17. Launch the application from our frontend.
18. Verify local execution.
19. Verify an independent Linux application window.
20. Verify automatic launcher minimization.
21. Restore the launcher.
22. Launch a second application.
23. Verify shared runtime reuse.
24. Close one application.
25. Verify the other application remains operational.
26. Restart the runtime.
27. Verify persistent application data and account state.

Repeat with an ARM64-only game after baseline validation. Test HSR last. Follow the [benchmark protocol](BENCHMARKS.md).

Stop for interactive verification or MFA. Never collect passwords in the launcher, expose secrets in logs or screenshots, change account security, bypass challenges or access unrelated data. Record only sanitized errors. Distinguish actual integrity refusals from untested requirements.

## Isolation matrix

Create A and B with independent Android users and demonstrate a clean B after adding an authorized account to A. Check private files, package visibility, permissions and resources in both directions. Test zero, one and multiple accounts using separately authorized identities. Request a second account only when the live test needs it. Remove a registration in A and verify B and the underlying account are unaffected. Switch repeatedly without restarting SystemUI. Verify independent app state after updates and restarts. Verify that a rooted instance cannot modify the clean instance. Test backup, restore, explicit deletion scope, shared-service reuse and recovery from interrupted setup.

## 15.21 and 15.34 release blockers

Mandatory embedded infrastructure is a requirement in runtime-core/src/distribution.rs. The guest broker, verified activation, isolated profile restarts and live overlays are missing. Host policy and module retention tests pass. Verify infrastructure on a fresh image, ON and OFF from the same switch, actual grants and denials, module activation and overlay removal, persistence across toggles and restarts, profile independence and denial of host privileges. Verify certification separately.

The clean-room staging recipe now exists: `scripts/stage_anr_image.py` stages open-source VANILLA/MAINLINE inputs plus an authorized external native-bridge overlay into deterministic `system.img`/`vendor.img`/`manifest.json` (generation `804d068d…`, `e2fsck -fn` clean, no GMS package directories). Both that generation and the `--trim` minimal profile (`e8f1ffa2…`, 46 paths removed, 110 packages) boot live through the production CLI and launch ARM64 mpv in its own KWin toplevel; the trimmed guest retained AOSP WebView rendering and the PermissionController grant dialog. `scripts/audit_image.py` still requires a supplied `module-info.json` for dependency-reachability checks; tests use synthetic graphs only, so the trim is live-validated rather than dependency-audited. No distributable product image or measured optimization result exists beyond these conservative image-size reductions.
