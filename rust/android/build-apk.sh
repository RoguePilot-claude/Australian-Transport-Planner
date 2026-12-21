#!/bin/sh
# Builds the Rust Android app.
#   ./build-apk.sh            phone (arm64) release APK
#   ./build-apk.sh x86_64     emulator APK
#   ATP_TALKBACK=1 ./build-apk.sh   with TalkBack's bridge (java-talkback/), off by default
# Needs: rustup targets, cargo-apk, ANDROID_HOME (SDK with build-tools and a platform), an NDK
# under $ANDROID_HOME/ndk, a JDK (javac) and zip/unzip.
# Release builds are signed with ~/.android/debug.keystore (made by Android Studio or keytool)
# unless CARGO_APK_RELEASE_KEYSTORE is already set.
set -eu
cd "$(dirname "$0")"
ARCH="${1:-arm64}"
case "$ARCH" in
  arm64|aarch64) TARGET=aarch64-linux-android; ABI=arm64-v8a; TRIPLE=aarch64-linux-android ;;
  x86_64)        TARGET=x86_64-linux-android;  ABI=x86_64;    TRIPLE=x86_64-linux-android ;;
  *) echo "Usage: $0 [arm64|x86_64]"; exit 2 ;;
esac
: "${ANDROID_HOME:?Set ANDROID_HOME to your Android SDK}"
if [ -z "${ANDROID_NDK_ROOT:-}" ]; then
  ANDROID_NDK_ROOT=$(ls -d "$ANDROID_HOME"/ndk/* 2>/dev/null | sort -V | tail -1)
  export ANDROID_NDK_ROOT
fi
[ -d "$ANDROID_NDK_ROOT" ] || { echo "No NDK found; install one with the SDK Manager"; exit 1; }
LIBCXX="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/$TRIPLE/libc++_shared.so"
mkdir -p "runtime_libs/$ABI"
cp "$LIBCXX" "runtime_libs/$ABI/"
# The app's id on the phone. The Java code stays in package au.trainplanner.rust (Rust calls
# its classes by that name), and aapt2 gives the app this id. It was au.trainplanner.rust up
# to build 130; Play Protect kept flagging that id and key after the cause was gone, so from
# build 131 ATP is a new app with a new id and a new release key (Cargo.toml matches).
APP_ID=au.roguesoftware.atp
if [ -z "${CARGO_APK_RELEASE_KEYSTORE:-}" ]; then
  export CARGO_APK_RELEASE_KEYSTORE="$HOME/.android/debug.keystore" CARGO_APK_RELEASE_KEYSTORE_PASSWORD=android
fi
cargo apk build --release --target "$TARGET"
APK="$(cd .. && pwd)/target/release/apk/AustralianTransportPlanner.apk"

# cargo-apk can't add Java code or a widget, so rebuild the APK around its native libraries
# with the SDK's own tools: our manifest and widget resources (aapt2), the widget class
# (javac and d8), then the libraries, aligned and signed with the same key.
# The released Android 15 SDK the app targets, when it's there: the newest one on a machine
# can be a preview ("DEV"), and an app built against a preview isn't a normal release build.
BT="$ANDROID_HOME/build-tools/35.0.0"
[ -x "$BT/aapt2" ] || BT=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
PLATFORM="$ANDROID_HOME/platforms/android-35/android.jar"
[ -f "$PLATFORM" ] || PLATFORM="$(ls -d "$ANDROID_HOME"/platforms/android-* | sort -V | tail -1)/android.jar"
[ -x "$BT/aapt2" ] && [ -f "$PLATFORM" ] || { echo "Need SDK build-tools and a platform (sdkmanager \"build-tools;35.0.0\" \"platforms;android-35\")"; exit 1; }
W="$(cd .. && pwd)/target/widget-apk"
rm -rf "$W" && mkdir -p "$W/gen" "$W/classes" "$W/dex" "$W/native"
BADGING=$("$BT/aapt2" dump badging "$APK")
VERSION_CODE=$(printf '%s\n' "$BADGING" | sed -n "s/.*versionCode='\([0-9]*\)'.*/\1/p" | head -1)
VERSION_NAME=$(printf '%s\n' "$BADGING" | sed -n "s/.*versionName='\([^']*\)'.*/\1/p" | head -1)
# Every build a higher version code, so it installs over the one before (and app stores
# take it): cargo-apk's code for the workspace version, plus the release workflow's build
# number. Bumping the workspace version later only raises it further.
if [ -n "${TRAINPLANNER_BUILD:-}" ]; then
  VERSION_CODE=$(( ${VERSION_CODE:-1} + TRAINPLANNER_BUILD ))
  VERSION_NAME="${VERSION_NAME:-0.1.0} build $TRAINPLANNER_BUILD"
fi
# One launcher alias for each app icon in icons/icons.txt (id | name); the first is on.
ALIASES="$W/icon-aliases.xml"
: > "$ALIASES"
DEFAULT_ICON=""
grep -v '^[[:space:]]*#' icons/icons.txt | while IFS='|' read -r ID NAME; do
  ID=$(printf '%s' "$ID" | tr -d '[:space:]')
  [ -n "$ID" ] || continue
  [ -f "res/mipmap-anydpi-v26/ic_mtp_$ID.xml" ] || { echo "Icon $ID has no res files: run python3 icons/make_icons.py" >&2; exit 1; }
  if [ -s "$ALIASES" ]; then ON=false; else ON=true; fi
  cat >> "$ALIASES" <<ALIAS
        <activity-alias
            android:name=".Icon_$ID"
            android:enabled="$ON"
            android:exported="true"
            android:icon="@mipmap/ic_mtp_$ID"
            android:roundIcon="@mipmap/ic_mtp_$ID"
            android:targetActivity="android.app.NativeActivity">
            <!-- NativeActivity reads the library's name from the component it was started as. -->
            <meta-data android:name="android.app.lib_name" android:value="trainplanner_android" />
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity-alias>
ALIAS
done
DEFAULT_ICON=$(grep -v '^[[:space:]]*#' icons/icons.txt | grep '|' | head -1 | cut -d'|' -f1 | tr -d '[:space:]')
[ -n "$DEFAULT_ICON" ] && [ -s "$ALIASES" ] || { echo "icons/icons.txt lists no icons" >&2; exit 1; }
sed -e "s/@APP_ID@/$APP_ID/g" -e "s/@VERSION_CODE@/${VERSION_CODE:-1}/" -e "s/@VERSION_NAME@/${VERSION_NAME:-0.1.0}/" \
  -e "s/@DEFAULT_ICON@/$DEFAULT_ICON/g" -e "/@ICON_ALIASES@/{
r $ALIASES
d
}" AndroidManifest.xml.in > "$W/AndroidManifest.xml"
"$BT/aapt2" compile --dir res -o "$W/res.zip"
"$BT/aapt2" link --rename-manifest-package "$APP_ID" -I "$PLATFORM" --manifest "$W/AndroidManifest.xml" --java "$W/gen" -o "$W/base.apk" "$W/res.zip"
# TalkBack's bridge (java-talkback/) is left out unless ATP_TALKBACK=1: Play Protect flags
# builds with it, so java/ has a stand-in that does nothing (see java/.../AccessBridge.java).
JAVA_SRC=$(find java "$W/gen" -name '*.java')
if [ "${ATP_TALKBACK:-0}" = 1 ]; then
  JAVA_SRC="$(printf '%s\n' $JAVA_SRC | grep -v '/AccessBridge\.java$') $(find java-talkback -name '*.java')"
fi
javac -nowarn --release 11 -encoding UTF-8 -cp "$PLATFORM" -d "$W/classes" $JAVA_SRC
"$BT/d8" --release --min-api 26 --lib "$PLATFORM" --output "$W/dex" $(find "$W/classes" -name '*.class')
(cd "$W/native" && unzip -q "$APK" 'lib/*')
cp "$W/base.apk" "$W/unaligned.apk"
(cd "$W/dex" && zip -q "$W/unaligned.apk" classes.dex)
(cd "$W/native" && zip -q -r "$W/unaligned.apk" lib)
"$BT/zipalign" -p -f 4 "$W/unaligned.apk" "$W/aligned.apk"
"$BT/apksigner" sign --ks "$CARGO_APK_RELEASE_KEYSTORE" --ks-pass "pass:$CARGO_APK_RELEASE_KEYSTORE_PASSWORD" \
  --key-pass "pass:$CARGO_APK_RELEASE_KEYSTORE_PASSWORD" --out "$APK" "$W/aligned.apk"
"$BT/apksigner" verify "$APK"
echo "APK: $APK"
