#!/bin/bash
set -eu
cd "$(dirname "$0")"
out=$PWD/../../../target/display
sdk=${ANDROID_HOME:?}
jar=$sdk/platforms/android-35/android.jar
mkdir -p "$out/classes"
javac --release 11 -cp "$jar" -d "$out/classes" DisplayHost.java
"$sdk/build-tools/35.0.0/d8" --min-api 33 --lib "$jar" --output "$out/display.jar" "$out"/classes/org/anr/*.class
cp "$out/display.jar" "$PWD/display.jar"
