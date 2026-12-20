# Project vision

Build a standalone Android application and gaming compatibility runtime for Linux x86-64. Develop openly in [ryanistr/android-native-runtime](https://github.com/ryanistr/android-native-runtime). Preserve history, upstream attribution and licensing. Publish reproducible builds and redacted evidence. Keep nonredistributable components outside the repository.

A user installs ANR, initializes its runtime, imports a signed package or uses a legitimately provisioned store, and presses Play. ANR starts its Android userspace on demand, translates ARM64 locally and presents separate accelerated desktop windows. Applications share framework services and preserve data across official updates. Ordinary profiles share one instance while keeping accounts separate. Android owns authentication. Optional root and modules stay isolated from the clean instance and Linux host.

Honkai: Star Rail is a compatibility target. General application support is the goal. A physical device, external emulator, separately managed Waydroid instance or manual ADB session cannot satisfy it. Performance relative to Proton is unknown. See [ADR 0006](adr/ADR-0006-local-runtime.md), [execution audit](EXECUTION_AUDIT.md) and [acceptance criteria](ROADMAP.md).

Preserve the approved frontend. Ship a purpose-built headless x86-64 image with embedded root infrastructure in every installation. Activation is optional per isolated profile. See [ADR 0008](adr/ADR-0008-minimal-image.md).
