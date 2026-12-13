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
#   start / stop       start or stop the app
#   log NAME           the app's log so far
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
# No emulated display cutout, so the status bar is the same height every run; then where the
# app starts, from the status bar's height.
for o in $(adb shell cmd overlay list | tr -d '\r' | grep -o 'com.android.internal.display.cutout.emulation[a-z_.]*'); do
  adb shell cmd overlay disable "$o" < /dev/null
done
sleep 2
TOP=$(adb shell dumpsys window | tr -d '\r' | grep -oE 'type=statusBars, frame=\[0,0\]\[[0-9]+,[0-9]+\]' | head -1 | grep -oE '[0-9]+\]$' | tr -d ']')
TOP=${TOP:-63}
echo "app top $TOP px"
echo "app top $TOP px" >> "$OUT/screen.txt"
adb shell dumpsys window | tr -d '\r' | grep -E 'statusBars|Cutout' | head -8 >> "$OUT/screen.txt"
y() { awk -v v="$1" -v d="$DENSITY" -v t="$TOP" 'BEGIN { printf "%d", t + v * d / 160 + 0.5 }'; }
n=0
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
    shot) n=$((n + 1)); adb exec-out screencap -p > "$OUT/$(printf %02d "$n")-$1.png" < /dev/null ;;
    dump) adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1; adb pull /sdcard/ui.xml "$OUT/$1.xml" > /dev/null 2>&1 ;;
    file) name=$1; shift; printf "$*" | adb shell run-as "$PKG" sh -c "'mkdir -p files && cat > files/$name'"; adb shell run-as "$PKG" cat "files/$name" < /dev/null; echo ;;
    zip) adb shell mkdir -p "/sdcard/Android/data/$PKG/files"; adb push "$ZIP" "/sdcard/Android/data/$PKG/files/gtfs.zip" > /dev/null ;;
    cache) adb push "$CACHE" /data/local/tmp/feed.cache > /dev/null; adb shell chmod 644 /data/local/tmp/feed.cache
      adb shell run-as "$PKG" mkdir -p files; adb shell run-as "$PKG" cp /data/local/tmp/feed.cache files/feed.cache
      printf 'saved=%s\nfirst=2026-01-01\nlast=2027-12-31\nformat=2\ntrams_and_buses=true\n' "$(date +%s)" \
        | adb shell run-as "$PKG" sh -c "'cat > files/timetable_info.txt'"
      adb shell run-as "$PKG" ls -l files < /dev/null ;;
    start) adb shell monkey -p "$PKG" -c android.intent.category.LAUNCHER 1 > /dev/null 2>&1 ;;
    stop) adb shell am force-stop "$PKG" ;;
    log) adb logcat -d > "$OUT/$1.log" ;;
    *) echo "unknown step $cmd" ;;
  esac
  sleep 1
done 3< "$1"
adb logcat -d > "$OUT/logcat.txt"
