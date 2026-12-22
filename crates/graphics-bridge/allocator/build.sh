#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
h=${VNDK_HEADERS:?point to extracted VNDK 33 x86_64 include archive}
lib=${ANDROID_LIB64:?point to guest system/lib64}
bin=${ANDROID_NDK_HOME:?}/toolchains/llvm/prebuilt/linux-x86_64/bin
out=${OUT:-$PWD/../../../target/allocator}
mkdir -p "$out"
g=$h/generated-headers
inc=("$h/system/libfmq/base" "$h"/system/{libhidl/{base,transport},libbase,logging/liblog,core/{libcutils,libutils,libsystem}}/include
     "$h"/frameworks/native/libs/binder/ndk/include_{cpp,ndk,platform}
     "$g"/system/libhidl/transport/{base,manager}/1.0/*/gen
     "$g"/hardware/interfaces/{graphics/{allocator,mapper}/4.0,graphics/common/*.*}/*/gen
     "$g"/hardware/interfaces/{graphics/allocator,common}/aidl/*-ndk-source/gen/include)
cxx=("$bin/x86_64-linux-android33-clang++" -std=c++17 -O2 -nostdinc++ -D_LIBCPP_SUPPORT_XLOCALE_POSIX_L_FALLBACK_H -isystem "$h/external/libcxx/include" "${inc[@]/#/-I}")
libs=(-L"$lib" -l:android.hardware.graphics.allocator-V1-ndk.so -l:android.hardware.common-V2-ndk.so
      -l:android.hardware.graphics.mapper@4.0.so -l:android.hardware.graphics.allocator@4.0.so
      -lhidlbase -lutils -lcutils -lbinder_ndk -lc++)
"${cxx[@]}" probe.cpp -nostdlib++ "${libs[@]}" -o "$out/anr-allocator-probe"
if [[ ${1:-} == probe ]]; then exit 0; fi
"${cxx[@]}" -c adapter.cpp -o "$out/adapter.o"
rustc --edition 2021 --target x86_64-linux-android -O -C panic=abort \
    -C linker="$bin/x86_64-linux-android33-clang" -C link-arg="$out/adapter.o" \
    "${libs[@]/#/-Clink-arg=}" main.rs -o "$out/anr-allocator"
