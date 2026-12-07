#!/bin/bash
# A screenshot of one window on niri, for docs/media: the newest window of
# APP_ID, made floating at W x H logical px, saved as docs/media/NAME.png.
#   scripts/shoot.sh NAME APP_ID CMD...     (CMD starts the window; W, H, WAIT)
#   scripts/shoot.sh step io.github.rccnroll.tridi tridi --theme dark linkrods.step assembly.step
#   scripts/shoot.sh dolphin org.kde.dolphin dolphin ~/tridi-samples
# Without a CMD, the window is one already open. MONITOR=eDP-1 moves it to
# that output first: on a 2x output the PNG has twice the pixels.
set -eu
S=$(dirname "$0"); O=$S/../docs/media; name=$1 app=$2; shift 2
W=${W:-1200} H=${H:-700}
win() { niri msg -j windows | python3 -c "import json,sys;w=[x['id'] for x in json.load(sys.stdin) if x['app_id']=='$app'];print(max(w) if w else '')"; }
before=$(win)
if [ $# -gt 0 ]; then "$@" >/dev/null 2>&1 & P=$!; else P=; fi
for i in $(seq 60); do ID=$(win); [ -n "$ID" ] && [ "$ID" != "$before" -o -z "$P" ] && break; sleep 0.5; done
[ -z "${MONITOR:-}" ] || niri msg action move-window-to-monitor --id "$ID" "$MONITOR"
niri msg action toggle-window-floating --id "$ID"
niri msg action set-window-width --id "$ID" "$W"; niri msg action set-window-height --id "$ID" "$H"
niri msg action focus-window --id "$ID"
sleep "${WAIT:-4}"
shots=~/Pictures/Screenshots; last=$(ls -t "$shots" 2>/dev/null | head -1)
# a window that has gone would make niri shoot the focused one instead
niri msg -j windows | python3 -c "import json,sys;sys.exit(0 if any(w['id']==$ID for w in json.load(sys.stdin)) else 1)" || { echo "window $ID has closed"; exit 1; }
niri msg action screenshot-window --id "$ID" --show-pointer false
for i in $(seq 20); do new=$(ls -t "$shots" | head -1); [ "$new" != "$last" ] && break; sleep 0.3; done
sleep 0.5; mv "$shots/$new" "$O/$name.png"
[ -n "$P" ] && kill "$P" 2>/dev/null || true
echo "$O/$name.png $(du -h "$O/$name.png" | cut -f1)"
