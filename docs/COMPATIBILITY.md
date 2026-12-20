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
