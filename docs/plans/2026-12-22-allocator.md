# Graphics allocator implementation plan

**Goal:** Return mapper-importable handles from `android.hardware.graphics.allocator.IAllocator/default`.

**Architecture:** ANR supplies a Rust Binder service to the private Android instance. Use its own binderfs and forward opaque descriptors over hwbinder to minigbm, which owns the render node and handle layout. A separate global host Binder would expose unrelated services. A generic GBM allocation would lack mapper-specific metadata.

**Tech stack:** Rust x86_64-linux-android, libbinder_ndk, VNDK 33 HIDL and AIDL headers.

1. In `crates/graphics-bridge/allocator/probe.cpp`, exercise service discovery, version, hash, rejected count, multi-buffer allocation and mapper import/free. Establish the missing-service failure.
2. Build `allocator/main.rs` and `allocator/adapter.cpp` with `allocator/build.sh`. Test request bounds on Linux and check Android linking against the image.
3. Stage the binary, init service and VINTF fragment in a disposable overlay. Run the probe and compare the original WebView page with correctly encoded HTML. Record observations separately from production image readiness.

**Outcome (observed 2026-12-22).** The AIDL v1 allocator service passes in the production guest: `service check android.hardware.graphics.allocator.IAllocator/default` reports found, probe reports AIDL v1 hash `0dab5f7fc46756d126ac127cd6033fc242eff0aa` stride 128 imported+freed=2, `init.svc.anr-allocator=running`, and re-packed images are `e2fsck -fn` clean. WebView content now renders with `loadDataWithBaseURL()`; the blank page used `loadData()` with CSS `#`. This verifies the allocator and WebView path on the prepared baseline, not the reproducible minimal ANR product image.
