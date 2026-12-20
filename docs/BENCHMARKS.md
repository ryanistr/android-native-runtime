# Benchmarks & Performance Methodology (`F-45`)

> [!NOTE]
> **Status:** Benchmark harness implementation is **Proposed / Planned (M2)**. No benchmark numbers are claimed or fabricated in M1.

## 1. Planned Metrics

When the M2 benchmark harness (`binary-translator` + `graphics-bridge`) is implemented, all measurements will record:
- **Frame Rate & Frame Time:** Average FPS, 1% low FPS, and P99 frame time (ms).
- **Translation Overhead:** Cold JIT translation time vs. warm `translation-cache` load time.
- **Cache Hit Rate:** Percentage of translated basic blocks / ELF libraries served from `translation-cache`.
- **Container Boot Latency:** Time from `StartingInit` to `BootCompleted` (`sys.boot_completed=1`) across `default` and `rooted` profiles.
- **Memory Footprint:** Host RSS for runtime orchestrator and container processes.

## 2. Reproducibility Requirements

Every recorded benchmark run must capture:
- Host CPU model, kernel version, Mesa version, and GPU/driver (or software fallback `Xvfb`/llvmpipe when `/dev/dri` is absent).
- Active profile (`default`, `rooted`, `custom`) and enabled module list.
- Exact `anr bench --json` invocation and git commit hash.

## 3. DevBox Baseline Environment Notes (Verified M1)

- **Architecture:** Linux `x86_64`
- **Rust Toolchain:** `rustc 1.100.0`, `cargo 1.100.0`
- **SQLite:** `3.45.1` (`libsqlite3-dev`)
- **Container Capabilities on Host:** `/` is `overlay`; `unshare -Umr` + `tmpfs` + `mount -t overlay` verified functional. `/dev/dri`, `/dev/kvm`, and `/dev/binder*` are absent in the DevBox environment, so M2 GPU/translator tests will support deterministic software/mock backends alongside hardware backends.
