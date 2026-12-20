# Comparative Upstream Research (`F-01`)

This document evaluates upstream Android runtime, binary translation, graphics, Google services, and root management projects to inform the architecture of `android-native-runtime`.

## 1. Runtime & Virtualization Foundations

| Project | Mechanism | Graphics / ABI | Pros | Cons / Limitations | Assessment |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Waydroid** | LXC container sharing host Linux kernel; runs LineageOS/AOSP userspace | Native Mesa/DRM/Wayland via binder & gralloc; `libndk_translation` / `libhoudini` | Near-native GPU & IPC performance; low memory overhead | Requires binder/ashmem kernel support; LXC root scripts lack strict host boundary | **Selected foundation pattern** (containerized namespaces + Mesa) |
| **Android-x86** | Full OS distribution for x86 hardware / VMs | Direct DRM/Mesa or virtio-gpu in VM | Mature x86 AOSP patches | Heavy VM overhead if virtualized; awkward desktop app integration | Reference for x86 AOSP patches |
| **AOSP** | Official Android Open Source Project | Standard Android HALs, ART, Bionic, Binder | Authoritative upstream source | Requires container/desktop HAL adaptation | Upstream userspace base |
| **QEMU** | Full-system or user-mode emulation | `virtio-gpu` / `virgl` / Venus | Strong isolation; runs unmodified ARM64 kernels | High CPU overhead for full-system ARM64; user-mode useful for standalone tools | Secondary tool (standalone CLI/module tool fallback) |

## 2. ARM64-to-x86-64 Binary Translation & Lifting

| Project | Approach | Use Case | Assessment |
| :--- | :--- | :--- | :--- |
| **FEX-Emu** | Dynamic JIT + AOT/thunks for `aarch64` -> `x86_64` Linux | High-performance ARM64 Linux gaming | Strong reference for thunking & JIT/AOT caching |
| **Box64** | Dynamic recompiler + host library wrapping | Running `aarch64` binaries with native `x86_64` libs | Excellent native-bridge wrapping pattern |
| **Remill / rev.ng / McSema** | Static lifting to LLVM IR | Offline AOT binary analysis/recompilation | Useful for offline AOT optimization passes; too heavy for cold JIT |
| **`libndk_translation` / `libhoudini`** | Android NDK-level ARM64-to-x86-64 native bridge | Direct ART/JNI integration inside Android | Standard in-container native bridge target |

## 3. Graphics & Google Services

- **Mesa (Vulkan/GLES, DMA-BUF, Gralloc):** Essential for zero-copy hardware-accelerated rendering on Linux `x86_64` via Wayland/X11.
- **microG:** Open-source reimplementation of Google Play Services APIs. Useful for compatibility with apps requiring GMS APIs without proprietary Google apps, though it cannot satisfy hardware-backed Play Integrity (`MEETS_STRONG_INTEGRITY`).

## 4. Root & Module Management Research (Section 20.1)

| Framework | License | Core Mechanism | Container Suitability |
| :--- | :--- | :--- | :--- |
| **Magisk** | GPL-3.0 | `magiskinit`, `magiskd`, Magic Mount / OverlayFS, Zygisk | `boot.img` patching inapplicable; GPL-3.0 incompatible with clean-room host crates |
| **KernelSU** | GPL-3.0 | In-kernel `su` & OverlayFS hooks via GKI/Kprobes/LKM + `ksud` | **Unsuitable:** loads hooks into shared host Linux kernel, breaking host isolation |
| **APatch** | GPL-3.0 | `KernelPatch` binary kernel patching (ARM64 only) | **Unsuitable:** ARM64-only and patches physical kernel/boot images |
| **Waydroid Root Scripts** | MIT / GPL-3.0 | Injects Magisk binaries & `init.rc` hooks into LXC images | Demonstrates container `init` injection, but lacks strict host policy & namespace isolation |

**Conclusion:** Implement a **clean-room, container-native root and OverlayFS orchestrator** in Rust (`runtime-core`, `root-manager`, `module-engine`, `anr-su`) that supports conventional Magisk/KernelSU module structures (`module.prop`, `system/`, `customize.sh`, `post-fs-data.sh`, `service.sh`, `system.prop`) without linking GPL-3.0 code or loading kernel modules into the host.
