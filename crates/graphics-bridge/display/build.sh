#!/bin/bash
set -eu
cd "$(dirname "$0")"
out=$PWD/../../../target/display
sdk=${ANDROID_HOME:?}
jar=$sdk/platforms/android-35/android.jar
mkdir -p "$out/classes"
javac --release 11 -cp "$jar" -d "$out/classes" DisplayHost.java ForegroundObserver.java PackageQuery.java
"$sdk/build-tools/35.0.0/d8" --min-api 33 --lib "$jar" --output "$out/display.jar" "$out"/classes/org/anr/*.class
cp "$out/display.jar" "$PWD/display.jar"

# Native fd exporter for the dmabuf path (optional; needs the NDK).
if [ -n "${ANDROID_NDK_HOME:-}" ]; then
    "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/x86_64-linux-android33-clang" \
        -shared -fPIC -O2 -o "$PWD/libanrfd.so" "$PWD/anrfd.c" -landroid
    "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/i686-linux-android33-clang" \
        -shared -fPIC -O2 -o "$PWD/libanrfd32.so" "$PWD/anrfd.c" -landroid
fi
