# Application & Game Compatibility (`F-46`)

**No Android game has passed a live compatibility test in this audit.** See [readiness](READINESS.md).

## 1. Baseline

First run a signed, redistributable x86-64 app and an ARM64-only JNI fixture. Record actual ABI, guest process identity, rendered frames, input and state after restart. Then run separate open-source GLES and Vulkan games. A successful ADB activity response covers only the launch request.

## 2. Honkai: Star Rail

No legitimate game package was inspected in this review. For a specific official version, record split inventory, native ABI and dependencies, Unity or IL2CPP evidence, required Android APIs, permissions, graphics backend, WebView, authentication providers, GMS calls, resource storage and upgrade behavior. Keep all proprietary files external. Do not guess whether the game requires a particular integrity verdict.

## 3. Authentication and integrity

Distinguish service presence, account login, licensing, actual integrity decisions and anti-cheat failures. No official verdict was collected. Respect unsupported configurations and continue with open-source workloads when blocked.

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
  - Shared runtime daemon started cleanly in the `default` unrooted profile (`root_enabled: false`, `safe_mode: false`).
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


## 5. Launch on a configured Android guest

The CLI and desktop launcher can request an activity on an existing Android guest.
Use a dedicated trusted guest per profile. Install Android platform tools and GNU
coreutils on the host. Run `adb devices` and select an authorized guest. The package
must already be installed in Android and imported into the active ANR profile.
Local import does not install anything on the guest. ANR matches the package name
only, so check the guest version and signing identity separately.

For the default profile and standard data location, replace the example serial and package.

```sh
root="${XDG_DATA_HOME:-$HOME/.local/share}/android-native-runtime"
printf '%s\n' 'emulator-5554' > "$root/profiles/default/adb-serial"
anr --json app launch org.example
```

The command uses `adb -s SERIAL shell am start -W` with a package-scoped launcher
intent. Success requires exit zero, `Status: ok` and an activity belonging to the
requested package. An unavailable guest or unconfirmed launch returns exit 6.
The host timeout is 30 seconds. Android may bring an existing activity to the front.
This operation does not boot a guest, verify rendered frames or create a host session.
The CLI integration test uses a stand-in for ADB. Live guest verification remains open.
