# Application & Game Compatibility (`F-46`)

> [!IMPORTANT]
> **Status:** This document records architectural compatibility research and policy boundaries. Live execution benchmarks and title-specific runtime telemetry are **Proposed / Planned (M2–M4)** and will only be populated from real measured runs.

## 1. Compatibility Matrix Overview

| Category | Expected Support | Primary Technical Dependencies | Known Blockers |
| :--- | :--- | :--- | :--- |
| Standard `x86_64` / `arm64-v8a` Android Apps | Target Supported (M2+) | ART/Bionic, `binary-translator`, `native-bridge`, `graphics-bridge` | Apps requiring StrongBox/TEE hardware attestation |
| Vulkan / OpenGL ES 3.x Games | Target Supported (M2+) | Mesa Vulkan/GLES, Gralloc, DMA-BUF, `input-bridge` | Kernel-level anti-cheat drivers |
| **Honkai: Star Rail** (Research Target) | **Research / Conditional** | `arm64-v8a` translation (`binary-translator`), Vulkan/GLES (`graphics-bridge`), persistent asset storage (`application-storage`), WebView/OAuth | Anti-cheat / Play Integrity checks; **not** bypassed |

## 2. Honkai: Star Rail Compatibility Research (`F-46`)

Honkai: Star Rail is an `arm64-v8a` Unity-based mobile game with large downloadable asset packs, Vulkan/GLES rendering, and online authentication/anti-cheat checks:

1. **Binary ABI & Translation:** Requires `arm64-v8a` translation (`libil2cpp.so`, `libunity.so`) via `binary-translator` and `native-bridge` (Planned M2), with incremental caching in `translation-cache` to avoid re-translating unchanged libraries across asset updates.
2. **Graphics:** Requires OpenGL ES 3.x / Vulkan with ASTC/ETC2 texture support via Mesa (`graphics-bridge`, Planned M2).
3. **Storage & Updates:** Base APK + split APKs + large in-game asset downloads must persist cleanly under `~/.local/share/android-native-runtime/applications/<package-name>/` (`application-storage`, **Implemented M1**).
4. **Authentication & WebView:** Login flows require Android WebView / OAuth compatibility (`F-09`, Planned M2).
5. **Anti-Cheat & Play Integrity Boundary:** If a game version enforces Play Integrity (`MEETS_DEVICE_INTEGRITY` / `MEETS_STRONG_INTEGRITY`) or kernel-level anti-cheat that rejects containerized Linux environments, `android-native-runtime` **will not** spoof verdicts or bypass anti-cheat. Instead, `diag.report` (Planned M3) surfaces the exact compatibility blocker to the user.

## 3. Google Play Integrity & Hardware Attestation Limitations

In a Linux `x86_64` container:
- **Hardware-backed TEE / StrongBox** key attestation is unavailable.
- **`MEETS_STRONG_INTEGRITY`** cannot be satisfied without certified Android hardware.
- **`MEETS_DEVICE_INTEGRITY`** typically fails in uncertified container builds.
- Rooted profiles (`profiles/rooted/`) are explicitly expected to trigger root-detection checks in integrity-sensitive titles; users should use the `default` unrooted profile for unmodified compatibility testing.

## 4. Real Open-Source Game APK Import & Launch Test (F-Droid, DevBox VM)

We tested importing and launching a real open-source Android game APK from F-Droid (no Google account required) using `target/release/anr` with an isolated temporary `ANR_DATA_DIR`:

- **Test APK:** Simon Tatham's Puzzles (`name.boyle.chris.sgtpuzzles_149.apk`, 10.0 MiB, downloaded from `https://f-droid.org/repo/name.boyle.chris.sgtpuzzles_149.apk`)
- **Parsed Metadata (`anr app install` / `anr app list`):**
  - `package_name`: `name.boyle.chris.sgtpuzzles`
  - `version_name`: `2025-09-12-1919-23762278-fdroid`
  - `version_code`: `149`
  - `abi`: `arm64-v8a` (12 native `.so` libraries indexed across `arm64-v8a`, `armeabi-v7a`, `x86`, and `x86_64`, including `libpuzzles.so`, `libpuzzlesgen.so`, and `libandroidx.graphics.path.so`)
  - `sig_sha256`: `127e68a1e7543644c1562881cf3733c23b406e6e30a9992cba77e6969a9f76ff`
- **Runtime & Launch (`anr runtime start` -> `anr app launch` -> `anr runtime stop`):**
  - Shared runtime daemon started cleanly in the `default` unrooted profile (`root_enabled: false`, `safe_mode: false`).
  - `anr app launch name.boyle.chris.sgtpuzzles --json` returned `launched: true`, `abi: "arm64-v8a"`, `cache_hit: false`, `cache_key: "6acdb505c5433cd9c00064c590b40a582c8711bb6927fa25bee113411c5829a3"`, `translated_bytes: 17`, and populated `applications/name.boyle.chris.sgtpuzzles/translated/<cache_key>.{bin,sha256}` plus `translation_cache_stats.json`.
  - `anr runtime stop --json` cleanly stopped the daemon.

### What Works on This DevBox VM vs. Full Linux Desktop Host

| Capability | DevBox VM Status | Full Linux Desktop Host Requirement |
| :--- | :--- | :--- |
| Binary AXML `AndroidManifest.xml` parsing (`package_name`, `versionCode`, `versionName`) | **Verified** | — |
| APK v1/v2 signature verification & unmodified `base.apk` preservation | **Verified** | — |
| Native `.so` ABI indexing & SHA-256 inventory (`native-libs.json`) | **Verified** | — |
| Isolated persistent app storage (`applications/<pkg>/`) & `state.db` | **Verified** | — |
| `translation-cache` population & stats tracking | **Verified** | — |
| Shared runtime daemon lifecycle & `anr` / `anr-launcher` (`Xvfb :99`) orchestration | **Verified** | — |
| Live Android `Activity` / `SurfaceFlinger` / ART UI frame rendering | **Requires Host Runtime** | Full Android container / Waydroid with KVM, `/dev/binder` (`binder_linux`), `/dev/dri` DRM render node, and Wayland/X11 GPU compositor |

