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
import re
# A plain numbered iPhone (with the notch or island and the home bar), newest iOS first.
phones = []
for rt, xs in d.items():
    if "iOS" not in rt:
        continue
    v = tuple(int(n) for n in re.findall(r"\d+", rt.split("iOS")[-1]))
    for x in xs:
        m = re.fullmatch(r"iPhone (\d+)", x["name"])
        phones.append((v, int(m.group(1)) if m else 0, x["udid"]))
phones.sort()
print(phones[-1][2] if phones else "")')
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
# Opened again with the timetable it fetched, home and work put off and a trip in the boxes,
# then each tab tapped (with idb, when it installs), as a person would.
xcrun simctl terminate "$DEVICE" "$BUNDLE" 2>/dev/null || true
DATA="$(xcrun simctl get_app_container "$DEVICE" "$BUNDLE" data)/Library/Application Support"
printf 'later' > "$DATA/home_later.txt"
printf 'Flinders Street\tRichmond' > "$DATA/last_trip.txt"
ls -la "$DATA" || true
xcrun simctl launch --stdout="$OUT/stdout-2.txt" --stderr="$OUT/app-log-2.txt" "$DEVICE" "$BUNDLE"
sleep 25
shot "reopened"
if command -v idb >/dev/null 2>&1 || { brew tap facebook/fb >/dev/null 2>&1 && brew install -q facebook/fb/idb-companion >/dev/null 2>&1 \
     && python3 -m pip install -q --break-system-packages fb-idb >/dev/null 2>&1; }; then
  # The screen in points, from the screenshot (3 pixels a point on these iPhones).
  SIZE=$(python3 -c "import struct; f=open('$OUT/reopened.png','rb'); f.read(16); w,h=struct.unpack('>II', f.read(8)); print(w//3, h//3)")
  W=${SIZE% *}; H=${SIZE#* }
  TAB_Y=$(( H - 34 - 30 ))
  N=0
  for NAME in now map saved settings plan; do
    case $NAME in plan) X=1 ;; now) X=3 ;; map) X=5 ;; saved) X=7 ;; settings) X=9 ;; esac
    idb ui tap --udid "$DEVICE" $(( W * X / 10 )) "$TAB_Y" || true
    sleep 6
    N=$((N + 1))
    shot "tab-$N-$NAME"
  done
else
  echo "idb didn't install: no taps"
fi
running || { echo "::error::ATP stopped after being opened again"; STATUS=1; }
tail -60 "$OUT/app-log-2.txt" || true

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
