# Product acceptance and live testing

**Blocked at step 3.** The source build and native launcher work. Running `python3 scripts/review_runtime.py` returns exit 5 at startup. No Android process, AccountManager or Play Store is available. No login attempt, certification decision, game download or FPS result exists. See [source audit](EXECUTION_AUDIT.md), [runtime gates](READINESS.md) and [installation](INSTALLATION.md).

## Section 15 reassessment

| Requirement | Status | Evidence or remaining test |
|---|---|---|
| 15.6 Installation | Partial | install.sh builds pinned host tools. No signed release, automatic system dependencies or supervisor registration. Other distros unverified. |
| 15.7 Setup | Partial | application-storage/src/images.rs verifies local or HTTPS pairs. Missing signed catalog, first-launch orchestration, licensed components, boot and recovery. |
| 15.9, 15.22 Library | Partial | launcher/src/views/apps.rs and package-manager import host APKs and show supported icons. No live PMS synchronization, Play delivery, task state or update notifications. |
| 15.19–20 Windows | Missing | Only the launcher renders. Require confirmed local frames before minimize, restore, taskbar integration, resize, fullscreen, audio and input. |
| 15.10–13 Persistence | Model only | runtime-core/src/lifecycle.rs accepts events. No managed Android process, idle timer enforcement or shared boot evidence. |
| 15.14–15 Profiles | Partial | SQLite and directories support local name, create, switch, sharing and confirmed deletion. Missing Android user isolation, rename UI, usage, backup and restore, per-instance controls. |
| 15.16 Accounts | Missing | No AccountManager client or functional accounts tab. Legacy device accounts retired. |
| 15.17 Play Store | Missing | External file inventory cannot demonstrate a running store, account, license or delivery. |
| 15.25–27 Live tests | Blocked | Requires local Android boot, legitimate GMS and authorized testing. See protocol below. |
| 15.28 Evidence | Partial | Legacy device dispatch removed. Binder echo is a mock. OAuth state, policies, root controls, system settings and lifecycle models have no live Android enforcement. |
| 15.32 Final product | Missing | No locally rendered ARM64 application. |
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

The minimal image is missing. scripts/audit_image.py checks dependency paths on supplied AOSP metadata. Tests used synthetic graphs only. No production image or measured optimization result exists.
