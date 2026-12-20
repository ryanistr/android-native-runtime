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

**Experimental.** Use a trusted guest with persistent user storage and an authorized ADB connection. Run `adb devices` and `adb -s SERIAL shell pm list users` to identify existing users. Choose separate users that are already running and unlocked. The host needs Android platform tools, apksigner, Java and GNU coreutils. Import a base APK plus every installed split individually for launch. An outer XAPK can be inventoried but cannot be launched directly.

### App list and accounts

1. Use **Profiles** to create an unrooted custom profile. For each profile select **Accounts** in **App list**, enter the guest serial and Android user ID, and select **Save target**. Use **Check Android** to check services and user unlock status. An assignment is unique by serial and Android user number. Changing it clears that profile’s sharing grants. Serial aliases or recycled Android user IDs are unsafe. Recheck assignments after guest changes.
2. **View accounts** opens Android sync settings. **Add Google account** requests Android’s official Google account setup screen. Repeat for multiple accounts if Android permits it. GMS must already be provisioned. Android owns the accounts and authentication UI. A successful settings request does not confirm login or identify the account active inside a game.
3. Install a legitimate package in Android for the owner user. Import matching files in **App list**. Select the package tile and check another bound profile under **Share with**. Only the owner can update or remove the local package.
4. Select the other profile from the top menu. On the same guest use **Enable for this Android user** to ask Android Package Manager to reuse existing code. The launcher verifies the owner’s installed APK set before the request and the target user’s set after it. On a different guest, install the matching APK set separately. Revoking a local share removes launcher access only. It leaves Android installations, accounts and data intact.
5. Choose **Launch**. The launcher checks boot completion, activity, package, window and SurfaceFlinger services, user unlock state, signer, version and the SHA-256 multiset of installed APKs. Success requires an Android `am start -W --user` response for the requested package. This confirms an activity response only.

The profile menu does not reboot Android, switch the Android foreground user, force-stop apps or restart SystemUI. Android may block activities for background users or display them only in a different session. Use separate visible guest sessions if necessary. Two users on one guest share package code and updates. Use separate guests for different root or OS policies. Authentication expiry, account selection and session lifetime depend on Android and the app. No guarantee of uninterrupted login is possible.

### Example with existing users 0 and 10

```sh
anr profile switch default
anr profile bind emulator-5554 0
anr app install base.apk --split config.arm64_v8a.apk
# Create the unrooted profile "second" in Profiles first.
anr profile switch second
anr profile bind emulator-5554 10
anr profile accounts show
anr profile accounts add-google
anr profile switch default
anr app share org.example second
anr profile switch second
anr app enable-shared org.example
anr app launch org.example
```

The old `profiles/default/adb-serial` file selects user 0 only while there are no explicit bindings. The CLI contract test uses a stand-in that checks command arguments and ordering. Live verification still requires two separate Android users, distinct saves, returning to the original account, visible windows and a check that SystemUI and system_server retained their PIDs.

The App list ribbon, focused view and searchable grid adapt the layout of [AZenith ZXGameSpace](https://github.com/Liliya2727/AZenith/tree/e574fdf/manager/app/src/main/java/zx/azenith/ui/gamespace) to egui. The backdrop is drawn in Rust. Tiles use package-derived initials until native application labels and icons can be resolved.
