# Local GApps Boot Test (Dry-Run & Preflight)

This document describes the read-only preflight audit and hardened container boot plan for testing a local GApps-enabled LineageOS 20.0 x86_64 image pair with `android-native-runtime` (`anr`).

> **Scope:** Nothing in this guide or its helper script runs `sudo`, mounts filesystems, starts Android, or stores credentials. Local Android container boot remains blocked until host prerequisites and guest integration milestones are completed (see [READINESS.md](READINESS.md)).

## 1. Helper script

Run the read-only preflight helper:

```bash
# Human-readable audit + summarized dry-run boot plan
./scripts/prepare_gapps_boot.sh

# Raw JSON output from `anr --json runtime plan` (audit & caveats on stderr)
./scripts/prepare_gapps_boot.sh --print-plan
```

The script resolves `anr` via `ANR_BIN`, `$PATH`, `target/release/anr`, or `target/debug/anr`. Override the image directory with `ANR_GAPPS_IMAGE_DIR` if needed.

## 2. Expected image paths

The GApps image pair and manifest are expected at:

- `/home/ryanistr/Projects/Misc/Android-Linux/images/gapps/system.img` (symlink to `../system-gapps.img`)
- `/home/ryanistr/Projects/Misc/Android-Linux/images/gapps/vendor.img`
- `/home/ryanistr/Projects/Misc/Android-Linux/images/gapps/manifest.json`

Never commit APKs, proprietary GApps binaries, or image files to Git.

## 3. Hardened isolation & device contract

The dry-run boot plan emitted by `anr --json runtime plan` enforces:

| Requirement | Value | Why |
| :--- | :--- | :--- |
| Namespaces | `CLONE_NEWNS`, `CLONE_NEWPID`, `CLONE_NEWIPC`, `CLONE_NEWUTS`, **`CLONE_NEWNET`** | `CLONE_NEWNET` is mandatory so the container never touches the host network stack. |
| `sysfs` mount | `ro,nosuid,noexec,nodev` | Prevents Android `ueventd` from writing to sysfs and triggering host kernel uevents. |
| Binder IPC nodes | `/dev/binderfs/binder`, `/dev/binderfs/hwbinder`, `/dev/binderfs/vndbinder` | Bound into the guest `/dev/` tree for Android Binder, HwBinder, and VndBinder. |
| GPU render node | `/dev/dri/renderD128` | AMD Radeon render node used with `minigbm_gbm_mesa`, `mesa`, and `radeon` (no proprietary host override required). |

## 4. Honest caveats & current blockers

- **ARM64 native bridge still required for Honkai: Star Rail (HSR):** Stock LineageOS 20.0 x86_64 ships with `ro.dalvik.vm.native.bridge=0`. Without a real ARM64 native bridge (`libndk_translation` or `libhoudini` properly configured), ARM64-only games such as HSR cannot execute.
- **Live Wayland presenter in progress:** The host Wayland presentation layer is still under active development. Do not expect interactive game frames yet.
- **Interactive Play Store login only:** Google Play Store / account login must be performed interactively by the user inside the Android app UI. Zero credentials, tokens, or passwords are stored in scripts, configs, or documentation.
- **Clean-room policy:** Guest integrity compatibility modules (Play Integrity fixes, Magisk/Zygisk) are supported in the isolated rooted profile. APK re-signing remains prohibited, and no proprietary GApps binaries are committed.
- **Local GMS staging:** `scripts/stage_anr_image.py --allow-external-gms` permits a locally obtained GApps image for compatibility testing only. The resulting images, APKs and credentials stay out of Git and are never redistributed.
