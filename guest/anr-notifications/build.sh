#!/bin/sh
# Builds the guest notification listener APK. Requires /opt/android-sdk.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
sdk=${ANDROID_SDK:-/opt/android-sdk}
bt=$sdk/build-tools/36.0.0
platform=$sdk/platforms/android-33/android.jar
out=$here/build
keystore=${ANR_WEBUI_KEYSTORE:-$HOME/.android/debug.keystore}

rm -rf "$out"
mkdir -p "$out/classes" "$out/dex"

javac --release 17 -classpath "$platform" -d "$out/classes" $(find "$here/src" -name '*.java')
"$bt/d8" --lib "$platform" --output "$out/dex" $(find "$out/classes" -name '*.class')

"$bt/aapt2" link -o "$out/base.apk" -I "$platform" \
    --manifest "$here/AndroidManifest.xml" \
    --min-sdk-version 33 --target-sdk-version 33
(cd "$out/dex" && zip -q "$out/base.apk" classes.dex)

"$bt/zipalign" -f 4 "$out/base.apk" "$out/aligned.apk"
"$bt/apksigner" sign \
    --ks "$keystore" --ks-pass pass:android --key-pass pass:android \
    --ks-key-alias androiddebugkey \
    --out "$here/anr-notifications.apk" "$out/aligned.apk"
echo "built $here/anr-notifications.apk"
