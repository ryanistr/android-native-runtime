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

`scripts/build_anr_image.py` repacks an unpacked tree containing `system/` and `vendor/` into fixed-size raw ext4 images for local testing. It copies base `fs_config`/`file_contexts` metadata (default `<tree>/config`, or `--config-root`), lets RomTools' `gen_fs-config` and `gen_file-contexts` append entries for new tree files, and packs with `make_ext4fs` at 3221225472 bytes (system) and 805306368 bytes (vendor). When the tree contains Android-owned files the host user cannot read, the script re-executes itself in a user namespace mapped through `/etc/subuid` and `/etc/subgid`; no sudo is required. Output must be a new path: the script stages in a hidden sibling, writes `system.img`, `vendor.img`, `manifest.json`, `build.json` (tool/config/tree hashes), `SHA256SUMS` and the resulting `config/`, runs `e2fsck -fy` and `e2fsck -fn`, zeroes superblock write/check times so repeated builds are byte-identical, then atomically renames the directory. It refuses existing paths and never touches prior generations. Two consecutive builds of the prepared tree produced identical generation `fb429a206a8414ab109bfc39ad890cc324e592e9682ad259f51156dcfbf96684` (system `990b00bf…`, vendor `7b326b54…`, both `e2fsck -fn` clean). This is a deterministic packer for an existing proprietary-derived tree, not yet a clean-room image recipe.
