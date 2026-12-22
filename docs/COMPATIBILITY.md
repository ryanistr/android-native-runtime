# Application & Game Compatibility

**No Android game has passed a live compatibility test in this audit.** See [readiness](READINESS.md).

## 1. Baseline

First run a signed, redistributable x86-64 app and an ARM64-only JNI fixture. Record actual ABI, guest process identity, rendered frames, input and state after restart. Then run separate open-source GLES and Vulkan games.

## 2. Honkai: Star Rail

No legitimate game package was inspected in this review. For a specific official version, record split inventory, native ABI and dependencies, Unity or IL2CPP evidence, required Android APIs, permissions, graphics backend, WebView, authentication providers, GMS calls, resource storage and upgrade behavior. Keep all proprietary files external. Do not guess whether the game requires a particular integrity verdict.

## 3. Authentication and integrity

Distinguish service presence, account login, licensing, actual integrity decisions and anti-cheat failures. No official verdict was collected. Rooted profiles can address integrity and anti-cheat blockers with guest Magisk/Zygisk modules (for example AlwaysStrong and ReZygisk); record the module set and measured verdict for every result. The measured module runtime injects Zygisk into both zygotes and TEESimulator attests GMS DroidGuard, but no official Play Integrity verdict or game compatibility pass exists yet.

## 4. Historical APK import and synthetic translation test (F-Droid, DevBox VM)

The original DevBox report at `ff4dc02` recorded the following observations using `target/release/anr` with an isolated temporary `ANR_DATA_DIR`:

- **Test APK:** Simon Tatham's Puzzles (`name.boyle.chris.sgtpuzzles_149.apk`, 10.0 MiB, downloaded from `https://f-droid.org/repo/name.boyle.chris.sgtpuzzles_149.apk`)
- **Parsed Metadata (`anr app install` / `anr app list`):**
  - `package_name`: `name.boyle.chris.sgtpuzzles`
  - `version_name`: `2025-09-12-1919-23762278-fdroid`
  - `version_code`: `149`
  - `abi`: `arm64-v8a` (12 native `.so` libraries indexed across `arm64-v8a`, `armeabi-v7a`, `x86`, and `x86_64`, including `libpuzzles.so`, `libpuzzlesgen.so`, and `libandroidx.graphics.path.so`)
  - `sig_sha256`: `127e68a1e7543644c1562881cf3733c23b406e6e30a9992cba77e6969a9f76ff`
- **Historical CLI output (`anr runtime start` -> `anr app launch` -> `anr runtime stop`):**
  - Host policy service started in the `default` unrooted profile (`root_enabled: false`, `safe_mode: false`).
  - `anr app launch name.boyle.chris.sgtpuzzles --json` returned `launched: true`, `abi: "arm64-v8a"`, `cache_hit: false`, `cache_key: "6acdb505c5433cd9c00064c590b40a582c8711bb6927fa25bee113411c5829a3"`, `translated_bytes: 17`, and populated `applications/name.boyle.chris.sgtpuzzles/translated/<cache_key>.{bin,sha256}` plus `translation_cache_stats.json`.
  - `anr runtime stop --json` cleanly stopped the daemon.

The old command translated a generated instruction sequence. Its 17-byte output and `launched: true` proved neither execution of the APK nor rendering. The table below records the original report only.

### Historical DevBox observations

| Capability | DevBox VM Status | Full Linux Desktop Host Requirement |
| :--- | :--- | :--- |
| Binary AXML `AndroidManifest.xml` parsing (`package_name`, `versionCode`, `versionName`) | **Verified** | — |
| APK byte preservation and signer validation | Byte copy reported. **Signer verification unsupported** | — |
| Native `.so` ABI indexing & SHA-256 inventory (`native-libs.json`) | **Verified** | — |
| Local persistent app storage (`applications/<pkg>/`) & `state.db` | **Verified** | — |
| `translation-cache` population & stats tracking | **Verified** | — |
| Host daemon lifecycle & `anr` / `anr-launcher` (`Xvfb :99`) orchestration | **Verified** | — |
| Live Android `Activity` / `SurfaceFlinger` / ART UI frame rendering | **Requires Host Runtime** | Android guest, Binder, working compositor and GPU path for acceleration. Waydroid containers do not require KVM. |


## 5. Current local execution

No Android package has been demonstrated running under ANR. The launcher displays a host library and disables launch. The CLI rejects launch of a locally imported package with exit 6. Legacy device bindings are ignored. Local profiles can share an inventory entry. They have no provisioned Android users or account sessions. The local ARM64 arithmetic experiment and [image staging](PROVISIONING.md) have separate component tests.

The [27-step product run](INTEGRATION.md) stops at step 3. The installed launcher rendered under Xvfb. Local startup exited 5 before any Google or Android service could run.
