# Execution readiness

**Blocked at local Android startup.** Run the [public build steps](../README.md) and `python3 scripts/review_runtime.py`. A clean checkout reports scope `local_android`, running false, boot_backend false. Start exits 5. There is no supported game or FPS measurement. The [audit](EXECUTION_AUDIT.md) describes the original gap and [ADR 0006](adr/ADR-0006-local-runtime.md) records the correction.

## Shared runtime acceptance

Every row still needs direct evidence from ANR. The right column describes the evidence available now.

| Required demonstration | Current evidence |
|---|---|
| 1. Boot without a home screen and retain permission dialogs | Blocked. Pinned filesystem staging only. No Android init. |
| 2. Two simultaneous interactive applications | Lifecycle model only |
| 3. Same boot, Zygote and system_server across launches | Host policy socket only |
| 4. Distinct UIDs, private files, permissions and account sessions | Host library ownership and explicit sharing only |
| 5. Legitimately installed services shared across apps | Optional external file inventory only |
| 6. WebView login and authorized callback | No live authentication |
| 7. Signed install and update via Android PMS without OS rebuild | Host imports, signer checks and local updates only |
| 8. Changed libraries retranslated and asset-only cache retained | Host invalidation tests only |
| 9. Optional isolated root state survives app launches and updates | Host policy persistence and sandbox tests only |
| 10. Independent hardware accelerated Linux windows | Launcher window only |
| 11. Closing one app preserves other tasks and services | State transitions only |
| 12. Reliable shutdown, failed boot recovery and rollback | Host service and configuration recovery only |
| 13. Android cannot access host privileges or other profiles | Linux namespace tests only. Android confinement unverified. |

## Component evidence

The locked workspace run passed 104 tests with zero failures, ignored or filtered tests. Four executables (cli_contracts, module_validation, module_engine_tests and core_tests) used a network-disabled Debian Linux VM for mount tests. Other tests ran on the build host. No Android runtime ran in either environment.

At `6cf8cc3`, the locked Rust workspace check and build succeeded. The launcher smoke run rendered nine views in Xvfb. The [image test](../tests/package_and_cache.rs) used two empty ext4 filesystems, exercised incorrect pins, wrong architecture, partial update failure, symlink rejection and stored corruption. A separate regression fails if legacy device settings cause an external invocation. The CLI contract tests require Android to remain stopped even when the host policy socket is live.

The [compiler experiment](../scripts/test_android_leaf.sh) builds an AArch64 Android API 24 ELF with Clang and runs one constrained arithmetic function through [local lowering](../crates/binary-translator/src/leaf.rs) on Linux x86-64. For inputs 0, 5, 16384 and UINT64_MAX, results were 37, 42, 16421 and 36. No Android framework or native application was involved.

Next work is a pinned, licensed test image build and a local unrooted supervisor with private mounts, UID mapping, Binder isolation and live framework health checks. Follow the [ordered acceptance run](ROADMAP.md#ordered-acceptance-run). Do not switch to an external provider when a gate fails.
