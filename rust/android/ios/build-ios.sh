#!/bin/sh
# Builds the iPhone app on a Mac with Xcode (or its command line tools) and rustup's iOS
# targets (rustup target add aarch64-apple-ios aarch64-apple-ios-sim).
#   ./build-ios.sh sim       for the iOS simulator:  rust/target/ios/sim/ATP.app
#   ./build-ios.sh device    for an iPhone, unsigned: rust/target/ios/device/ATP.app and ATP.ipa
# The Rust app (the same crate as Android's, src/ios.rs is its iOS side) is built as a static
# library whose `main` clang links into the app's executable; Info.plist and the app icons
# (icons/, made by ../icons/make_icons.py) go around it. ATP.ipa is unsigned: a sideloading
# tool such as Sideloadly signs it with the tester's own Apple ID as it installs it.
# TRAINPLANNER_BUILD (the release workflow's run number) is baked in as on Android.
set -eu
cd "$(dirname "$0")/.."
MODE="${1:-sim}"
MIN=16.0
case "$MODE" in
  sim)    TARGET=aarch64-apple-ios-sim; SDK=iphonesimulator; CLANG_TARGET="arm64-apple-ios$MIN-simulator"; PLATFORM=iPhoneSimulator ;;
  device) TARGET=aarch64-apple-ios;     SDK=iphoneos;        CLANG_TARGET="arm64-apple-ios$MIN";           PLATFORM=iPhoneOS ;;
  *) echo "Usage: $0 [sim|device]"; exit 2 ;;
esac
export IPHONEOS_DEPLOYMENT_TARGET="$MIN"
ROOT="$(cd .. && pwd)"
OUT="$ROOT/target/ios/$MODE"
APP="$OUT/ATP.app"
rm -rf "$OUT"
mkdir -p "$APP"

# The app as a static library (Cargo.toml makes it a cdylib, for Android).
cargo --color never rustc --release --lib --crate-type staticlib --target "$TARGET" -p trainplanner-android \
  -- --print native-static-libs 2> "$OUT/cargo.log" || { cat "$OUT/cargo.log"; exit 1; }
grep -E "^(warning|error)" "$OUT/cargo.log" || true
LIB="$ROOT/target/$TARGET/release/libtrainplanner_android.a"
# The system libraries it needs, as rustc lists them, plus the frameworks src/ios.rs and
# Slint use (rustc only lists them when it built the library just now).
NATIVE=$(sed -n 's/.*native-static-libs: //p' "$OUT/cargo.log" | tail -1 | perl -pe 's/\e\[[0-9;]*m//g')
FRAMEWORKS="-framework Foundation -framework UIKit -framework CoreFoundation -framework CoreGraphics -framework CoreText \
  -framework QuartzCore -framework Metal -framework CoreLocation -framework UserNotifications -framework EventKit \
  -framework EventKitUI -framework Network -framework Security -framework SystemConfiguration -lobjc -lc++ -liconv"
SYSROOT=$(xcrun --sdk "$SDK" --show-sdk-path)
# shellcheck disable=SC2086
xcrun --sdk "$SDK" clang -target "$CLANG_TARGET" -isysroot "$SYSROOT" -o "$APP/ATP" "$LIB" $NATIVE $FRAMEWORKS \
  -Wl,-u,_main -Wl,-dead_strip

# Info.plist. The scene manifest names Slint's scene delegate, which iOS needs to show the
# window (see Slint's ios/scene.rs).
BUILD="${TRAINPLANNER_BUILD:-0}"
cat > "$APP/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>au.trainplanner.rust</string>
  <key>CFBundleExecutable</key><string>ATP</string>
  <key>CFBundleName</key><string>ATP</string>
  <key>CFBundleDisplayName</key><string>ATP</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleShortVersionString</key><string>0.1.$BUILD</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  <key>CFBundleSupportedPlatforms</key><array><string>$PLATFORM</string></array>
  <key>MinimumOSVersion</key><string>$MIN</string>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>
  <key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationPortrait</string></array>
  <key>UISupportedInterfaceOrientations~ipad</key><array><string>UIInterfaceOrientationPortrait</string><string>UIInterfaceOrientationPortraitUpsideDown</string><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
  <key>UILaunchScreen</key><dict/>
  <key>UIViewControllerBasedStatusBarAppearance</key><false/>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key>
    <dict>
      <key>UIWindowSceneSessionRoleApplication</key>
      <array>
        <dict>
          <key>UISceneConfigurationName</key><string>Default Configuration</string>
          <key>UISceneDelegateClassName</key><string>SlintWindowSceneDelegate</string>
        </dict>
      </array>
    </dict>
  </dict>
  <key>NSLocationWhenInUseUsageDescription</key><string>ATP shows where you are on the map and finds the stops near you.</string>
  <key>NSCalendarsUsageDescription</key><string>ATP adds a trip you choose to your calendar.</string>
  <key>NSCalendarsWriteOnlyAccessUsageDescription</key><string>ATP adds a trip you choose to your calendar.</string>
  <key>UIFileSharingEnabled</key><true/>
  <key>LSSupportsOpeningDocumentsInPlace</key><true/>
  <key>ITSAppUsesNonExemptEncryption</key><false/>
</dict>
</plist>
PLIST

# App icons: the first in icons.txt is the app's own, the others alternate icons that
# Settings > App icon switches to (src/ios.rs).
XC="$OUT/Assets.xcassets"
mkdir -p "$XC"
printf '{"info":{"author":"xcode","version":1}}\n' > "$XC/Contents.json"
ALTS=""
FIRST=1
grep -v '^[[:space:]]*#' icons/icons.txt | cut -d'|' -f1 | tr -d ' \t' | while read -r ID; do
  [ -n "$ID" ] || continue
  if [ "$FIRST" = 1 ]; then SET=AppIcon; FIRST=0; else SET="AppIcon-$ID"; fi
  mkdir -p "$XC/$SET.appiconset"
  cp "ios/icons/$ID.png" "$XC/$SET.appiconset/icon.png"
  printf '{"images":[{"filename":"icon.png","idiom":"universal","platform":"ios","size":"1024x1024"}],"info":{"author":"xcode","version":1}}\n' \
    > "$XC/$SET.appiconset/Contents.json"
  echo "$SET" >> "$OUT/iconsets.txt"
done
for SET in $(tail -n +2 "$OUT/iconsets.txt"); do ALTS="$ALTS --alternate-app-icon $SET"; done
# shellcheck disable=SC2086
if ! xcrun actool "$XC" --compile "$APP" --platform "$SDK" --minimum-deployment-target "$MIN" \
    --target-device iphone --target-device ipad --app-icon AppIcon $ALTS \
    --output-partial-info-plist "$OUT/icons.plist" --output-format human-readable-text > "$OUT/actool.log" 2>&1; then
  cat "$OUT/actool.log"
  echo "actool couldn't take the alternate icons; trying --include-all-app-icons"
  xcrun actool "$XC" --compile "$APP" --platform "$SDK" --minimum-deployment-target "$MIN" \
    --target-device iphone --target-device ipad --app-icon AppIcon --include-all-app-icons \
    --output-partial-info-plist "$OUT/icons.plist" --output-format human-readable-text
fi
/usr/libexec/PlistBuddy -c "Merge $OUT/icons.plist" "$APP/Info.plist"
plutil -lint "$APP/Info.plist"

if [ "$MODE" = sim ]; then
  # The simulator runs only signed code; an ad-hoc signature does.
  codesign --force --sign - --timestamp=none "$APP"
else
  # Unsigned: the sideloading tool signs it for the tester's phone.
  rm -rf "$OUT/Payload"
  mkdir "$OUT/Payload"
  cp -R "$APP" "$OUT/Payload/"
  (cd "$OUT" && zip -qry ATP.ipa Payload)
  rm -rf "$OUT/Payload"
  echo "$OUT/ATP.ipa"
fi
ls -la "$APP"
