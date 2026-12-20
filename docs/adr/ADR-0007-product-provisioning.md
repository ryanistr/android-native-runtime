# ADR 0007 — Separate host installation, Android readiness and account identity

Accepted design. Extends [ADR 0006](ADR-0006-local-runtime.md). See [acceptance evidence](../INTEGRATION.md).

A user-scoped installer can deliver host tools without privileges. A pinned source checkout and locked dependencies offer an inspectable interim build. Compiling locally is expensive. Production needs verified release binaries, signed metadata, supported dependency resolution and an on-demand supervisor. Never register the host policy service as the Android runtime.

The future setup coordinator selects compatible generations by architecture, kernel, graphics and license. Authenticate metadata before transfer, enforce transfer limits, verify each artifact and retain the prior healthy generation. Resume only from verified boundaries. Never expose a mounted image to host scripts. Start unrooted in private namespaces. Readiness requires authenticated live probes for the selected features. A missing optional service must be visible separately. A requested Play-enabled setup cannot succeed without confirmed service readiness. Revocation, disk preflight, quality checks and rollback are required before release.

## Profile boundary

Android multi-user reduces startup and storage cost and permits ordinary profiles to share one boot. It cannot isolate system-wide overlays. One instance per profile would duplicate services and increase memory use. Choose a hybrid. Map each ordinary profile to a persistent Android user of the shared clean instance. Run incompatible development profiles in distinct instances. Validate the build's multi-user limits, service behavior and simultaneous foreground window support before committing to a provider.

Bind every operation and response to the instance generation, Android user serial and package UID. Discard stale results on switches. Separate data, permissions, downloads and account sessions. Share immutable images and compatible translation entries only after validating identity and access. A profile can have zero, one or multiple accounts. Query Android AccountManager inside that user and open official authentication activities. Never ask for passwords in egui. Removal detaches one account from that Android user only. Profile deletion must inventory affected apps, accounts, saves and resources and require confirmation. No release until switch, reboot, removal and cross-profile negative tests pass.
