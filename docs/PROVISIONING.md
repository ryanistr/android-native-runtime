# Local image staging

Developer transport only. There is no supported Android image release, automatic installer, signed catalog, activation or container boot yet. No images are needed for the host suite. Use a trusted local directory outside the checkout, with sufficient capacity for a second copy. Never mount untrusted images on the host.

For a legally obtained, matching x86-64 system and vendor build, use two uncompressed raw ext4 filesystem files named `system.img` and `vendor.img`. Android sparse images, dynamic partition containers and compressed archives require separate preparation by the image producer. The producer writes UTF-8 `manifest.json` with the following schema. Replace the illustrative strings with actual lowercase 64-digit SHA-256 values.

```json
{"format":1,"arch":"x86_64","system_sha256":"SYSTEM_DIGEST","vendor_sha256":"VENDOR_DIGEST"}
```

Obtain the SHA-256 of the exact manifest bytes, including final newline if present, through an independent trusted channel. Set DIR and PIN to that directory and digest.

```sh
target/debug/anr --json runtime stage "$DIR" "$PIN"
target/debug/anr --json runtime verify "$PIN"
```

The default storage path is `$XDG_DATA_HOME/android-native-runtime/runtime/images/<pin>` with XDG data defaulting to `~/.local/share`. The CLI also accepts ANR_DATA_DIR as the application root. Staging checks a bounded manifest, file types, ext magic, declared block count against length and streaming hashes. It publishes a complete pair by same-filesystem rename. Repeating a pin verifies the stored files. Corruption fails verification and requires investigation. Files are read-only to discourage edits. Their owner can still change them.

These checks establish byte identity against the supplied pin. They cannot authenticate the producer, prove the declared ABI, validate filesystem health or demonstrate Android content. The regression test uses empty ext4 filesystems. Release provisioning still needs audited image recipes, licenses, signed metadata, revocation, an isolated mount and boot supervisor, health checks and rollback. Do not bundle GMS, proprietary ARM translators or games. Future optional components require legitimate provisioning and independent service and licensing checks.

## HTTPS developer transport

Set HTTPS_DIR to the base directory of a trusted build that you are authorized to download. Use a separate authenticated source for PIN. With curl and system CA certificates installed, run `target/debug/anr runtime fetch "$HTTPS_DIR" "$PIN"`. It requests manifest.json first, then system.img and vendor.img. It refuses HTTP, redirects, embedded credentials and URL query strings. Limits are 16 KiB for metadata and 16 GiB per image. Byte progress appears in human mode. Retry the same command after failure. Completed generations are reverified without network access. Clean up interrupted temporary downloads only when no writer is active.

This is developer infrastructure. First launch still needs automatic selection from a signed catalog, disk and driver checks, transfer recovery, verified embedded root infrastructure, an authorized bridge, optional licensed services, startup and live health checks. Track independent progress and retry for each stage. Never activate a conventional image as the production distribution. See [minimal image decisions](adr/ADR-0008-minimal-image.md).

## Deterministic repack

`scripts/build_anr_image.py` repacks an unpacked tree containing `system/` and `vendor/` into fixed-size raw ext4 images for local testing. It copies base `fs_config`/`file_contexts` metadata (default `<tree>/config`, or `--config-root`), lets RomTools' `gen_fs-config` and `gen_file-contexts` append entries for new tree files, and packs with `make_ext4fs` at 3221225472 bytes (system) and 805306368 bytes (vendor). When the tree contains Android-owned files the host user cannot read, the script re-executes itself in a user namespace mapped through `/etc/subuid` and `/etc/subgid`; no sudo is required. Output must be a new path: the script stages in a hidden sibling, writes `system.img`, `vendor.img`, `manifest.json`, `build.json` (tool/config/tree hashes), `SHA256SUMS` and the resulting `config/`, runs `e2fsck -fy` and `e2fsck -fn`, zeroes superblock write/check times so repeated builds are byte-identical, then atomically renames the directory. It refuses existing paths and never touches prior generations. Two consecutive builds of the prepared tree produced identical generation `fb429a206a8414ab109bfc39ad890cc324e592e9682ad259f51156dcfbf96684` (system `990b00bf…`, vendor `7b326b54…`, both `e2fsck -fn` clean). This is a deterministic packer for an existing tree; use the staging recipe below to build a clean-room base.

## Clean-room staging recipe

`scripts/stage_anr_image.py` builds a fresh staged tree from open-source Android 13 x86-64 LineageOS inputs (VANILLA system and MAINLINE vendor raw ext4 images) without modifying the inputs or any existing RomTools generation. It requires explicit caller inputs:

- `--base-system` and `--base-vendor`: open-source AOSP/LineageOS raw ext4 images.
- `--native-bridge-overlay DIR`: an authorized ARM64 `libndk_translation` overlay root (`system/` layout: `lib64/libndk_translation*.so`, `bin/arm64/…`, `bin/ndk_translation_program_runner_binfmt_misc_arm64`, `etc/init/ndk_translation.rc`, `etc/binfmt_misc/…`, `etc/ld.config.arm64.txt`, `etc/cpuinfo.arm64.txt`). The overlay is not in the repository and is not redistributed; verify its provenance and usage rights before distribution. `--native-bridge-provenance` records the source/license note.
- `--anr-root`, `--anr-su`, `--anr-allocator`, `--anr-modules`: x86_64 Android binaries built from this repository. Init and VINTF assets (`crates/anr-su/anr-root.rc`, `crates/anr-su/anr-modules.rc`, `crates/graphics-bridge/allocator/anr-allocator.rc`, `anr-allocator.xml`) are read from the checkout.
- `--tools`: RomTools bin directory (`py/imgextractor.py` and `py/ext4.py`).
- `anr-modules.rc` starts the staged module-runtime binary in the guest `post-fs-data` and `service` stages so Magisk/Zygisk modules can run inside the Android userspace.

The script re-executes inside a subordinate-id user namespace, extracts fresh system and vendor trees and base config, and rejects images containing GMS package directories (`app`, `priv-app`, `product/app`, `product/priv-app`, `system_ext/app`, `system_ext/priv-app`). The explicit `--allow-external-gms` flag keeps a locally obtained GApps image only for local compatibility testing; such images are never committed or redistributed. The script then applies the boot contract: `ueventd.rc` rcvbuf 16M→1M, system native-bridge/ARM64 ABI/`ro.anr.headless=1` properties, ODM ABI lists with `arm64-v8a`, host graphics `waydroid.prop`, overlay merge with zero overwrite (owners/modes recorded), and installation of root/allocator/module-runtime binaries and init/VINTF assets. It validates required files and base `file_contexts` root rules, normalizes timestamps, writes `staging.json` with input/overlay/artifact hashes and transformations, stages in a hidden sibling and renames atomically; existing outputs are refused. By default it performs no additional trimming. With `--trim` it applies a conservative, live-validated minimal profile that removes 46 paths: stock media/launcher/wallpaper/calculator/contacts/clock/gallery/recorder apps, printing, NFC/secure-element, companion-device, telephony stack, Seedvault, ThemePicker, QuickAccessWallet, LineageParts, WaydroidUpdater and the two boot-animation zips. It keeps SystemUI, Settings/SettingsProvider, the PermissionController APEX (permission dialogs), AOSP WebView, PackageInstaller, DocumentsUI, DownloadProvider, NetworkStack, KeyChain, CertInstaller, LatinIME, storage/input/netd/audio components and the native bridge; removed paths are recorded in `staging.json`. No `module-info.json` exists in the VANILLA base, so this is a conservative live-validated trim, not a dependency-reachability audit.

Example run (paths illustrative):

```sh
python3 scripts/stage_anr_image.py \
  --base-system images/system.img --base-vendor images/vendor.img \
  --native-bridge-overlay /path/to/authorized-overlay/system \
  --native-bridge-provenance "authorized local translator; redistribution reviewed" \
  --anr-root target/x86_64-linux-android/debug/rootsvc \
  --anr-su target/x86_64-linux-android/debug/anr-su \
  --anr-allocator target/allocator/anr-allocator \
  --tools /path/to/RomTools/tool/bin \
  --out /path/to/fresh-staged-tree

python3 scripts/build_anr_image.py --tree /path/to/fresh-staged-tree \
  --config-root /path/to/fresh-staged-tree/config \
  --tools /path/to/RomTools/tool/bin --out /path/to/fresh-output
```

Measured 2026-12-22 from the local LineageOS 20.0 VANILLA `system.img` (`30c87ee4…`) and MAINLINE `vendor.img` (`5cc42675…`) with the local restricted API 33 overlay: the staged tree contains no GMS components; repeated stage/build runs produced identical `system.img` (`4fa4f55b…`), `vendor.img` (`1206a6b7…`) and `manifest.json` (`804d068d…`, generation `804d068d…`), both `e2fsck -fn` clean. `debugfs` confirmed ANR binaries at `/system/bin/anr-root`, `/system/bin/anr-su`, `/system/bin/anr-allocator` (0:2000 0755, `u:object_r:system_file:s0`), init rc files at 0644, `libndk_translation.so` (0:0 0644, `u:object_r:system_lib_file:s0`), target build props, `uevent_socket_rcvbuf_size 1M`, host graphics `vendor/waydroid.prop`, and `anr-allocator.xml` under `/vendor/etc/vintf/manifest`. Live boot verified on 2026-12-22 from generation `804d068d…` mounted through read-only idmapped loop mounts: `anr runtime start` reached ready in about 59 s (`init_pid=1759269`, `network_validated=true`, unrooted), with Android 13/API 33, `ro.anr.headless=1`, ARM64/x86 abilists, `sys.boot_completed=1`, `system_server`/`surfaceflinger`/`zygote` running, `init.svc.anr-allocator=running`, and no GMS/Play Store packages (154 packages; the sole `com.google.*` package is LineageOS's Aperture lens launcher `com.google.android.apps.googlecamera.fishfood`). `anr runtime restart rooted on` reached ready (~54 s) with `init.svc.anr-root=running`; `restart default off` returned to unrooted ready (~48 s), and `runtime stop` exited cleanly (`running=false`). ARM64 `is.xyz.mpv` launched on display 2 (`ndk_translation: Initialized NDK translation (aarch64)`) and KWin listed its own `is.xyz.mpv` toplevel at 808×640 on `eDP-1`. The untrimmed generation has no F-60 trimming; the local API 33 overlay remains Google-SDK-derived and restricted, so the recipe proves reproducible composition and live boot, not redistribution rights for that overlay.

Measured `--trim` run on 2026-12-22 from the same inputs and overlay: 46 paths removed, producing generation `e8f1ffa247f36e35aa82b43c12714e49118940fa53ae1ceb045daaad09fc9025`, `system.img` sha256 `a38c550c043d9a8d02faa853e54d8fc3104e653d53c6848d504bcc530710132b` and unchanged `vendor.img` `1206a6b7…`; both `e2fsck -fn` clean. System inodes fell from 4955 to 4682 and used 4 KiB blocks from 472309 to 406936 (about 255 MiB less system content), while checksummed ownership/modes/contexts and the generated config remained valid. The trimmed generation was staged and mounted through read-only idmapped loop mounts, then booted live through the production CLI: `runtime start` reached ready in ~47 s (`init_pid=1774246`, unrooted, `network_validated=true`), the guest reported Android 13/API 33, `ro.anr.headless=1`, ARM64/x86 abilists, `sys.boot_completed=1`, running `system_server`/`surfaceflinger`/`zygote`/`anr-allocator`, and 110 packages (down from 154) with no GMS/Play Store packages and AOSP `com.android.webview` present. Required packages remained: Settings, SystemUI, PermissionController, WebView, PackageInstaller, DocumentsUI, NetworkStack, KeyChain, CertInstaller and LatinIME. ARM64 `is.xyz.mpv` launched on display 2 (`ndk_translation: Initialized NDK translation (aarch64)`) with its own 808×640 KWin toplevel; guest WebView rendered `WebView OK` via `com.anr.wvprobe`; the permission test APK displayed `com.android.permissioncontroller/.permission.ui.GrantPermissionsActivity` (+773 ms); `restart rooted on` reached ready in ~50 s (`init_pid=1779466`, `init.svc.anr-root=running`), and `runtime stop` exited cleanly. The trimmed generation is now staged/active in the local runtime (`idmapped-cleanroom-trim-{system,vendor}` mounts); baseline mounts and earlier clean-room images remain available. This validates the conservative trim only; dependency-metadata audit and broader F-60 removals remain open.
