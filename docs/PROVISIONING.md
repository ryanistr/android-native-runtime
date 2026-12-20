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
