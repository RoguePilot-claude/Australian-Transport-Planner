#!/bin/sh
# Runs the simulator build (build-ios.sh sim) in an iPhone simulator: installs it, opens it,
# and takes screenshots as the app starts and fetches its timetable. Fails if the app stops.
# Leaves the screenshots, the app's log and any crash report in rust/target/ios/sim-test/.
set -eu
cd "$(dirname "$0")/../.."
APP="$(pwd)/target/ios/sim/ATP.app"
OUT="$(pwd)/target/ios/sim-test"
BUNDLE=au.trainplanner.rust
rm -rf "$OUT"
mkdir -p "$OUT"
[ -d "$APP" ] || { echo "No $APP: run build-ios.sh sim first"; exit 1; }

# The newest iPhone simulator there is.
DEVICE=$(xcrun simctl list devices available -j | python3 -c '
import json, sys
d = json.load(sys.stdin)["devices"]
phones = [(rt, x) for rt, xs in d.items() if "iOS" in rt for x in xs if x["name"].startswith("iPhone")]
phones.sort(key=lambda p: (p[0], p[1]["name"]))
print(phones[-1][1]["udid"] if phones else "")')
[ -n "$DEVICE" ] || { echo "No iPhone simulator"; xcrun simctl list devices available; exit 1; }
xcrun simctl list devices available | grep "$DEVICE" || true
xcrun simctl boot "$DEVICE" 2>/dev/null || true
xcrun simctl bootstatus "$DEVICE" -b
xcrun simctl install "$DEVICE" "$APP"
# Melbourne's middle, for the map's blue dot.
xcrun simctl location "$DEVICE" set -37.8183,144.9671 2>/dev/null || true
xcrun simctl privacy "$DEVICE" grant location "$BUNDLE" 2>/dev/null || true

running() {
  xcrun simctl spawn "$DEVICE" launchctl list 2>/dev/null | grep -q "$BUNDLE"
}
shot() {
  xcrun simctl io "$DEVICE" screenshot "$OUT/$1.png" >/dev/null 2>&1 || true
  echo "screenshot $1"
  # A small copy in the log too, between SHOT lines (base64 JPEG), for reading it without
  # downloading the artifact.
  if sips -Z 640 -s format jpeg -s formatOptions 55 "$OUT/$1.png" --out "$OUT/$1.jpg" >/dev/null 2>&1; then
    echo "SHOT-BEGIN $1"
    base64 -i "$OUT/$1.jpg" | fold -w 900
    echo "SHOT-END $1"
    rm -f "$OUT/$1.jpg"
  fi
}

xcrun simctl launch --terminate-running-process --stdout="$OUT/stdout.txt" --stderr="$OUT/app-log.txt" "$DEVICE" "$BUNDLE"
STATUS=0
for T in 10 30 60 120 180; do
  sleep $(( T - ${LAST:-0} ))
  LAST=$T
  shot "after-${T}s"
  if ! running; then
    echo "::error::ATP stopped within ${T}s"
    STATUS=1
    break
  fi
done
# Dark mode as the phone sets it, for the looks that follow it.
xcrun simctl ui "$DEVICE" appearance dark 2>/dev/null && sleep 5 && shot "phone-dark" || true
xcrun simctl ui "$DEVICE" appearance light 2>/dev/null || true
# Away and back, as when the phone is locked: the app must come back.
xcrun simctl launch "$DEVICE" com.apple.Preferences >/dev/null 2>&1 || true
sleep 5
xcrun simctl launch "$DEVICE" "$BUNDLE" >/dev/null 2>&1 || true
sleep 8
shot "back"
running || { echo "::error::ATP didn't come back from the background"; STATUS=1; }

cp ~/Library/Logs/DiagnosticReports/ATP* "$OUT/" 2>/dev/null || true
echo "--- the app's log (last 150 lines) ---"
tail -150 "$OUT/app-log.txt" || true
ls -la "$OUT"
exit $STATUS
