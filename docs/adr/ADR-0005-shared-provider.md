# ADR 0005 — Establish an external Android provider baseline

**Historical comparison only. Superseded by ADR 0006.** Supersedes the implementation order in ADR 0002. No upstream Android build or host compatibility result is implied.

Evaluate stock Waydroid first as a separately installed provider. Its [session manager](https://github.com/waydroid/waydroid/blob/main/tools/actions/session_manager.py) and [application manager](https://github.com/waydroid/waydroid/blob/main/tools/actions/app_manager.py) provide an existing Android lifecycle and package path. Reusing AOSP services reduces the number of framework interfaces we must maintain. The shared kernel increases the consequence of container misconfiguration. Require a validated privilege boundary before accepting this provider. Measure CPU, GPU and memory cost on a supported device.

Keep the Rust workspace independent and communicate through documented external interfaces. Waydroid tools declare GPL-3.0-or-later. Preserve licenses and history for any separate source mirror, audit image contents and review redistribution obligations. A separate process alone is no licensing determination. Do not claim the current repository descends from Waydroid. If source changes are required, preserve source history, attribution, license terms and pinned revisions. Review upstream diffs before integration. Rebuild and retest before advancing the pin. Never merge unrelated histories into this workspace.

Fallback for comparative testing is a supported Android x86-64 virtual device with explicit graphics and ABI limitations. AOSP is the platform reference. A full custom image, a new translator and stripping system components all come after baseline measurement. Neither FEX nor Box64 supplies ARM64 guest execution on x86-64. QEMU user mode alone lacks Android's managed-runtime integration. No production ARM64 provider has been selected.

Reject a provider if it requires weakening host protections or unlicensed binaries. Guest-scoped integrity compatibility modules are handled inside the isolated rooted profile (see AGENTS.md). Report unsupported workloads and retain a working unrooted path.
