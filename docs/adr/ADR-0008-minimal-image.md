# ADR 0008 — Minimal x86-64 image and embedded root

Accepted target. Supersedes any assumption in ADRs 0003–0007 that root infrastructure can be absent from a product image. Activation remains optional. No ANR Android image or live root service has passed acceptance.

## Image construction

Prefer a container sharing the Linux host kernel. Use AOSP x86-64 init, framework, ART, Bionic and native system services. Reuse audited Waydroid integration where appropriate. A conventional image is permitted only as a measured development baseline. Hiding its desktop cannot meet the product gate. Release a reproducible product configuration with pinned source manifests, build toolchain, device and vendor revisions, package lists, partition digests, SBOM, notices and signed compatibility metadata. Rebuild independently and explain any differences before activation.

Retain Binder, Zygote, execution and package services, graphics and windows, networking, storage, audio, input, WebView, security, permissions, profiles, authentication UI, legitimate Google dependencies and the embedded root components. Android owns Google process lifetimes. Test an authorized Android Native Bridge for ARM64 libraries on x86-64. Houdini and libndk_translation require compatibility and redistribution review. FEX targets the reverse direction. Never ship restricted libraries without rights.

## Removal review

Use the product build's [AOSP module index](https://android.googlesource.com/platform/build/+/refs/heads/main/core/tasks/module-info.mk). Run the read-only audit with exact module IDs from that product. Repeat --keep for every required package, service, dialog, bridge and embedded root component. Repeat --candidate per proposed removal. For example, after resolving IDs from the selected build:

```sh
python3 scripts/audit_image.py "$PRODUCT_OUT/module-info.json" --keep "$FRAMEWORK_MODULE" --keep "$ROOT_MODULE" --candidate "$HOME_MODULE"
```

Exit 1 reports a reachable candidate or unresolved reference. Exit 2 indicates malformed input. Exit 0 only means the supplied graph revealed no conflict. This conservative walk includes build edges, which can overestimate runtime requirements. It cannot discover all resource, init, property, intent, Binder and dynamic loading dependencies. Inspect manifests, permission grants, SELinux domains, hardware interfaces and dynamic traces separately. No automatic pruning is permitted.

Evaluate home launcher, wallpaper, boot animation, stock apps, redundant daemons and individual SystemUI functions one change at a time. Preserve security prompts and system dialogs. Rebuild and rerun [live integration](../INTEGRATION.md), then [measure resource deltas](../BENCHMARKS.md). Revert any compatibility regression. No image was trimmed during this audit.

## Embedded root boundary

Every product generation must carry a disabled-by-default Android-side broker, authorization client, init and SELinux policy, module and overlay support and recovery metadata. Require signed inventory and independent installed-file verification even with root off. The current distribution model requires the capability by name only. Filesystem staging does not confer activation eligibility.

Use a clean-room Android userspace architecture. Magisk's systemless layout informs module metadata. Phone boot image patching does not fit this container. KernelSU and APatch would affect the shared kernel. Reject host hooks, patching and unrestricted host execution. The host policy service cannot act as Android su. Use unprivileged UID mapping, separate mount domains, restricted capabilities and audited guest caller identity. Keep service activation separate from image membership.

The existing launcher must eventually send one profile-scoped request. The supervisor must inform the user, isolate incompatible changes in a separate instance, snapshot settings, drain affected tasks and restart that instance automatically when necessary. Enabling restores the permitted module set and private overlays. Disabling revokes grants, stops service and hooks, detaches overlays and keeps packages and configuration. Reconcile actual guest service, denial or grant probes and mount state before reporting a result. On failure return to a verified clean state or fail closed. Never infer certification or integrity from root state.
