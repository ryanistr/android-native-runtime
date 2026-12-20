# Roadmap (`M1`–`M6`)

| Milestone | Name | Features Covered | Status |
| :--- | :--- | :--- | :--- |
| **M1** | Repo, Docs, Storage & Sandbox Core | `F-01`, `F-02`, `F-03`, `F-04`, `F-13`, `F-16`, `F-17`, `F-18`, `F-19`, `F-20`, `F-28`, `F-35`, `F-36`, `F-37`, `F-44`, `F-46`, `F-59`, `F-60` | **Implemented (M1)** |
| **M2** | Translation, Graphics, Input & Native Bridges | `F-05`, `F-06`, `F-07`, `F-08`, `F-09`, `F-10`, `F-11`, `F-14`, `F-15`, `F-45` | Proposed / Planned |
| **M3** | Controlled Root, `anr-su` & Module Engine | `F-21`–`F-27`, `F-29`–`F-34`, `F-38`, `F-39`, `F-41`–`F-43`, `F-61`, `F-63`, `F-64` | Proposed / Planned |
| **M4** | Package Manager & `anr` CLI | `F-12`, `F-40`, `F-57`, `F-62` | Proposed / Planned |
| **M5** | `egui` Desktop Launcher & Packaging | `F-47`–`F-56`, `F-58` | Proposed / Planned |
| **M6** | Final E2E Pass & Adversarial Hardening | Full `TEST_READY.md` Tiers 1–5 verification | Proposed / Planned |

## Milestone Details

### M1: Repo, Docs, Storage & Sandbox Core (**Implemented**)
- Local git repository and Cargo workspace (`crates/runtime-core`, `crates/application-storage`).
- Full documentation and ADR suite (`docs/`, `docs/adr/`).
- Namespace/capability/seccomp-bpf sandbox, OverlayFS assembler, `LifecycleManager` + `SharedRuntimeDaemon` (`Stopped -> Initializing -> Ready -> Active -> Idle -> Stopping`, concurrent sessions, service readiness, idle shutdown, Safe Mode), `MinimalDistributionSpec` (`F-60`), and anti-cheat/non-spoofing policy gate.
- Persistent storage layout (`~/.local/share/android-native-runtime/`), SQLite `state.db`, profile manager (`default` unrooted profile), snapshot store, and per-app storage.

### M2: Translation, Graphics, Input & Native Bridges (**Planned**)
- `binary-translator`, `translation-cache`, `native-bridge`, `graphics-bridge`, `input-bridge`, and reproducible benchmark runner.

### M3: Controlled Root, `anr-su` & Module Engine (**Planned**)
- `root-manager` host policy/audit daemon over `rootsvc.sock`, `anr-su` in-container client, `module-engine` (`module.prop`, safe ZIP extraction, sandboxed `customize.sh`, dependency/collision checks, boot hooks, Safe Mode rollback), external GMS provisioning & shared GMS monitoring (`F-61`), runtime-level root/modules with per-app isolation (`F-63`), and granular Play Integrity diagnostics (`F-64`).

### M4: Package Manager & `anr` CLI (**Planned**)
- `package-manager` (APK/split-APK parsing, Play Store app sync + local APK fallback `F-62`, signature preservation, decoupled updates) and `anr-cli` (`--json`, canonical exit codes).

### M5: `egui` Desktop Launcher & Packaging (**Planned**)
- `anr-launcher` (`eframe`/`egui`) and `.deb` / `.tar.gz` distribution packaging.
