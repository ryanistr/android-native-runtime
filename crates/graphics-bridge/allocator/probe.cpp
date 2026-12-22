#include <aidl/android/hardware/graphics/allocator/IAllocator.h>
#include <android/binder_manager.h>
#include <android/hardware/graphics/mapper/4.0/IMapper.h>
#include <unistd.h>
#include <cstdio>

using namespace aidl::android::hardware::graphics::allocator;
using namespace android::hardware::graphics::mapper::V4_0;

int main() {
    auto service = IAllocator::fromBinder(ndk::SpAIBinder(AServiceManager_checkService(
        "android.hardware.graphics.allocator.IAllocator/default")));
    if (!service) return puts("missing allocator"), 1;
    int32_t version = 0;
    std::string hash;
    if (!service->getInterfaceVersion(&version).isOk() || version != IAllocator::version ||
        !service->getInterfaceHash(&hash).isOk() || hash != IAllocator::hash) return 2;
    auto mapper = IMapper::getService();
    if (!mapper || mapper->isRemote()) return 3;
    IMapper::BufferDescriptorInfo info{};
    info.name = "anr-probe";
    info.width = 128;
    info.height = 64;
    info.layerCount = 1;
    info.format = decltype(info.format)::RGBA_8888;
    info.usage = 0x300; // GPU texture and render target
    std::vector<uint8_t> desc;
    auto created = mapper->createDescriptor(info, [&](Error error, const auto& data) {
        if (error == Error::NONE) desc.assign(data.begin(), data.end());
    });
    if (!created.isOk() || desc.empty()) return 4;
    AllocationResult result;
    auto bad = service->allocate(desc, 0, &result);
    if (bad.getExceptionCode() != EX_SERVICE_SPECIFIC) return 5;
    auto status = service->allocate(desc, 2, &result);
    if (!status.isOk() || result.buffers.size() != 2 || result.stride < 128)
        return fprintf(stderr, "allocate: %s\n", status.getDescription().c_str()), 6;
    for (auto& buffer : result.buffers) {
        if (buffer.fds.empty()) return 7;
        auto handle = native_handle_create(buffer.fds.size(), buffer.ints.size());
        if (!handle) return 8;
        int* out = handle->data;
        for (auto& fd : buffer.fds) *out++ = fd.get();
        std::copy(buffer.ints.begin(), buffer.ints.end(), out);
        void* imported = nullptr;
        auto tx = mapper->importBuffer(handle, [&](Error error, void* ptr) {
            if (error == Error::NONE) imported = ptr;
        });
        native_handle_delete(handle);
        if (!tx.isOk() || !imported) return 9;
        auto freed = mapper->freeBuffer(imported);
        if (!freed.isOk() || Error(freed) != Error::NONE) return 10;
    }
    printf("AIDL v%d hash=%s stride=%d imported+freed=2\n", version, hash.c_str(), result.stride);
}
