#!/bin/bash
# Installs the app on a running emulator and follows a steps file, one step a line:
#   tap X Y            tap at X, Y in dp, Y from the top of the app (below the status bar)
#   tapabs X Y         tap at X, Y in dp from the top of the screen
#   swipe X1 Y1 X2 Y2  drag (500 ms)
#   text WORDS         type (spaces allowed)
#   key NAME           a key, such as BACK or ENTER
#   wait SECONDS
#   shot NAME          a screenshot, numbered in order
#   dump NAME          the screen as text (uiautomator), if Android can read it
#   file NAME TEXT     write TEXT (\t for a tab) to the app's own file NAME
#   zip                put the timetable zip where Settings > Import zip looks
#   cache              put the ready-made timetable (CACHE) in the app's storage, with a
#                      note saying it's new and complete so the app doesn't update it
#   find TEXT          tap the middle of the first thing on screen whose text or description
#                      contains TEXT (from a uiautomator dump)
#   hold X Y           press and hold at X, Y in dp from the top of the screen
#   holdfind X Y TEXT  hold at X, Y (as hold), then tap TEXT (as find); up to 3 tries
#   drag X1 Y1 X2 Y2   press and hold at X1, Y1, drag to X2, Y2 and let go (dp from the top
#                      of the screen)
#   start / stop       start or stop the app
#   log NAME           the app's log so far
#   keyboard NAME      check the on-screen keyboard is up (a text box still has it); each
#                      check is written to keyboard.txt, and the run fails if any wasn't
# Comments start with #.
set -u
OUT=${OUT:-shots}
PKG=au.trainplanner.rust
mkdir -p "$OUT"
adb install -r -g "$APK"
DENSITY=$(adb shell wm density | tr -d '\r' | awk '{print $NF}' | tail -1)
echo "density $DENSITY"
adb shell wm size > "$OUT/screen.txt"
echo "density $DENSITY" >> "$OUT/screen.txt"
px() { awk -v v="$1" -v d="$DENSITY" 'BEGIN { printf "%d", v * d / 160 + 0.5 }'; }
# Where the app starts: below the status bar or the camera cutout, whichever reaches lower
# (the emulator has the cutout on some runs and not others).
TOP=$(adb shell dumpsys window | tr -d '\r' | grep -oE 'type=(statusBars|displayCutout),? frame=\[0,0\]\[[0-9]+,[0-9]+\]' \
  | grep -oE '[0-9]+\]$' | tr -d ']' | sort -n | tail -1)
TOP=${TOP:-63}
echo "app top $TOP px"
echo "app top $TOP px" >> "$OUT/screen.txt"
adb shell dumpsys window | tr -d '\r' | grep -E 'type=(statusBars|displayCutout)' | head -6 >> "$OUT/screen.txt"
y() { awk -v v="$1" -v d="$DENSITY" -v t="$TOP" 'BEGIN { printf "%d", t + v * d / 160 + 0.5 }'; }
# The middle of the first node whose text or description contains $1, in px ("X Y").
where() {
  adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1 < /dev/null
  adb pull /sdcard/ui.xml "$OUT/find.xml" > /dev/null 2>&1 < /dev/null
  python3 - "$OUT/find.xml" "$1" <<'PY'
import re, sys, xml.etree.ElementTree as ET
want = sys.argv[2].lower()
try:
    root = ET.parse(sys.argv[1]).getroot()
except Exception:
    sys.exit(0)
for n in root.iter("node"):
    if want in (n.get("text", "") + " " + n.get("content-desc", "")).lower():
        x1, y1, x2, y2 = map(int, re.findall(r"\d+", n.get("bounds", "")))
        print((x1 + x2) // 2, (y1 + y2) // 2)
        break
PY
}
n=0
keyboard_down=0
# Steps come in on descriptor 3, as adb reads standard input and would eat them.
while IFS= read -r -u 3 line || [ -n "$line" ]; do
  line="${line%%#*}"
  set -- $line
  [ $# -eq 0 ] && continue
  cmd=$1; shift
  echo "> $cmd $*"
  case "$cmd" in
    tap) adb shell input tap "$(px "$1")" "$(y "$2")" ;;
    tapabs) adb shell input tap "$(px "$1")" "$(px "$2")" ;;
    swipe) adb shell input swipe "$(px "$1")" "$(y "$2")" "$(px "$3")" "$(y "$4")" 500 ;;
    text) adb shell input text "$(printf '%s' "$*" | sed 's/ /%s/g')" ;;
    key) adb shell input keyevent "KEYCODE_$1" ;;
    wait) sleep "$1" ;;
    shot) n=$((n + 1)); f="$OUT/$(printf %02d "$n")-$1.png"
      for try in 1 2 3; do adb exec-out screencap -p > "$f" < /dev/null; [ -s "$f" ] && break; sleep 2; done
      # Through a file on the device, or the emulator's own screenshot, when that came out
      # empty (it does on the home screen).
      if [ ! -s "$f" ]; then adb shell screencap -p /sdcard/shot.png < /dev/null; adb pull /sdcard/shot.png "$f" > /dev/null 2>&1 < /dev/null; fi
      if [ ! -s "$f" ]; then d=$(mktemp -d); adb emu screenrecord screenshot "$d" < /dev/null; ls -l "$d"
        g=$(ls "$d"/*.png 2>/dev/null | head -1); [ -n "$g" ] && mv "$g" "$f"; rm -rf "$d"; fi
      ls -l "$f" ;;
    dump) adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1; adb pull /sdcard/ui.xml "$OUT/$1.xml" > /dev/null 2>&1 ;;
    file) name=$1; shift; printf "$*" | adb shell run-as "$PKG" sh -c "'mkdir -p files && cat > files/$name'"; adb shell run-as "$PKG" cat "files/$name" < /dev/null; echo ;;
    zip) adb shell mkdir -p "/sdcard/Android/data/$PKG/files"; adb push "$ZIP" "/sdcard/Android/data/$PKG/files/gtfs.zip" > /dev/null ;;
    cache) adb push "$CACHE" /data/local/tmp/feed.cache > /dev/null; adb shell chmod 644 /data/local/tmp/feed.cache
      adb shell run-as "$PKG" mkdir -p files; adb shell run-as "$PKG" cp /data/local/tmp/feed.cache files/feed.cache
      printf 'saved=%s\nfirst=2026-01-01\nlast=2027-12-31\nformat=2\ntrams_and_buses=true\n' "$(date +%s)" \
        | adb shell run-as "$PKG" sh -c "'cat > files/timetable_info.txt'"
      adb shell run-as "$PKG" ls -l files < /dev/null ;;
    find) at=$(where "$*"); echo "  at $at"; [ -n "$at" ] && adb shell input tap $at ;;
    hold) adb shell input swipe "$(px "$1")" "$(px "$2")" "$(px "$1")" "$(px "$2")" 1500 ;;
    holdfind) hx=$(px "$1"); hy=$(px "$2"); shift 2
      for try in 1 2 3; do adb shell input swipe "$hx" "$hy" "$hx" "$hy" 1500 < /dev/null; sleep 2
        at=$(where "$*"); echo "  try $try at $at"; [ -n "$at" ] && { adb shell input tap $at < /dev/null; break; }
        adb shell input keyevent KEYCODE_BACK < /dev/null; sleep 3; done ;;
    drag) adb shell input draganddrop "$(px "$1")" "$(px "$2")" "$(px "$3")" "$(px "$4")" 2500 ;;
    start) adb shell monkey -p "$PKG" -c android.intent.category.LAUNCHER 1 > /dev/null 2>&1 ;;
    stop) adb shell am force-stop "$PKG" ;;
    log) adb logcat -d > "$OUT/$1.log" ;;
    keyboard) if adb shell dumpsys input_method < /dev/null | tr -d '\r' | tee "$OUT/ime-$1.txt" | grep -qE 'mInputShown=true|mIsInputViewShown=true|isInputViewShown=true'; then
        echo "$1 up" | tee -a "$OUT/keyboard.txt"
      else
        echo "$1 DOWN" | tee -a "$OUT/keyboard.txt"; keyboard_down=1
      fi ;;
    *) echo "unknown step $cmd" ;;
  esac
  sleep 1
done 3< "$1"
adb logcat -d > "$OUT/logcat.txt"
if [ "$keyboard_down" = 1 ]; then
  echo "A text box lost the keyboard: see $OUT/keyboard.txt"
  exit 1
fi
