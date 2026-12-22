#include <aidl/android/hardware/graphics/allocator/AllocationResult.h>
#include <android/hardware/graphics/allocator/4.0/IAllocator.h>
#include <android/binder_parcel_utils.h>
#include <fcntl.h>

using android::hardware::graphics::allocator::V4_0::IAllocator;
using android::hardware::graphics::mapper::V4_0::Error;
using aidl::android::hardware::graphics::allocator::AllocationResult;

// Positive returns encode AllocationError + 1; negative values are Binder transport errors.
extern "C" int32_t allocate_hidl(const uint8_t* data, size_t len, uint32_t count,
                                 AParcel* reply) noexcept {
    auto allocator = IAllocator::tryGetService();
    if (!allocator) return 2;
    android::hardware::hidl_vec<uint8_t> descriptor(data, data + len);
    AllocationResult result;
    int error = 2;
    auto tx = allocator->allocate(descriptor, count, [&](Error status, uint32_t stride,
                                                         const auto& handles) {
        if (status == Error::BAD_DESCRIPTOR) { error = 1; return; }
        if (status == Error::UNSUPPORTED) { error = 3; return; }
        if (status != Error::NONE || handles.size() != count || stride > INT32_MAX) return;
        result.stride = stride;
        result.buffers.resize(count);
        for (size_t i = 0; i < count; ++i) {
            auto h = handles[i].getNativeHandle();
            if (!h || h->numFds < 0 || h->numFds > 1024 ||
                h->numInts < 0 || h->numInts > 1024) return;
            auto& buffer = result.buffers[i];
            for (int j = 0; j < h->numFds; ++j) {
                // HIDL owns the original descriptors only until this callback returns.
                int fd = fcntl(h->data[j], F_DUPFD_CLOEXEC, 0);
                if (fd < 0) return;
                buffer.fds.emplace_back(fd);
            }
            auto ints = h->data + h->numFds;
            buffer.ints.assign(ints, ints + h->numInts);
        }
        error = 0;
    });
    if (!tx.isOk()) return 2;
    if (error) return error;
    auto ok = ndk::ScopedAStatus::ok();
    auto rc = AParcel_writeStatusHeader(reply, ok.get());
    return rc == STATUS_OK ? ndk::AParcel_writeParcelable(reply, result) : rc;
}
