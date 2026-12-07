#!/bin/bash
# Records a viewer GIF on niri: scripts/record.sh NAME "KEYS" FILE...
# KEYS: space-separated; a number with a dot (0.8) sleeps, anything else is
# typed with wtype. Needs gpu-screen-recorder, wtype, ffmpeg. The GIF lands
# in docs/media/. The README's were made on a 900x560 window open on the 2x
# laptop output, in the samples dir of scripts/samples.py, someone at the
# mouse and keys (on niri wtype's first key sometimes reads as Esc and
# closes the viewer, so the GIFs only record):
#   tridi tile_*.pcd, then move it to eDP-1, float it, 900x560, press R
#   CROP=1 GW=900 scripts/record.sh files "12.0"             (1 2 3 4, 4 3 2 1)
#   CROP=1 CURSOR=yes GW=900 scripts/record.sh legend "15.0" (wheel, clicks)
#   CROP=1 CURSOR=yes GW=900 scripts/record.sh picks "15.0"  (Shift + clicks)
# With FILE..., it opens tridi itself (TRIDI: the binary, by default the
# repository's release build), floats it at W x H, presses R (RESET=no:
# not) and then types KEYS. Without FILE, it records the tridi window
# already open, as it is. MONITOR=eDP-1 moves a new window to that output
# first. CROP=1 keeps the whole window, else its middle; CURSOR=yes shows
# the pointer; GW is the GIF's width.
set -eu
S=$(dirname "$0"); O=$S/../docs/media; name=$1 keys=$2; shift 2
W=1200 H=700 X=360 Y=250   # logical px
P=
[ $# -gt 0 ] && { "${TRIDI:-$S/../target/release/tridi}" "$@" >/dev/null 2>&1 & P=$!; }
for i in $(seq 40); do
  ID=$(niri msg -j windows | python3 -c 'import json,sys;w=[x["id"] for x in json.load(sys.stdin) if x["app_id"]=="io.github.rccnroll.tridi"];print(max(w) if w else "")')
  [ -n "$ID" ] && break; sleep 0.5
done
if [ -n "$P" ]; then
  [ -z "${MONITOR:-}" ] || niri msg action move-window-to-monitor --id "$ID" "$MONITOR"
  niri msg action toggle-window-floating --id $ID
  niri msg action set-window-width --id $ID $W; niri msg action set-window-height --id $ID $H
  niri msg action move-floating-window --id $ID -x $X -y $Y
  sleep 1; niri msg action focus-window --id $ID; [ "${RESET:-yes}" = no ] || wtype r; sleep 1
fi
read -r PX PY W H < <(niri msg -j windows | python3 -c "import json,sys;w=[x for x in json.load(sys.stdin) if x['id']==$ID][0]['layout'];p=w['tile_pos_in_workspace_view'];t=w['tile_size'];print(int(p[0]),int(p[1]),int(t[0]),int(t[1]))")
# the output the window is on, and its scale: physical px = logical x scale
read -r OUT SC < <(python3 -c "
import json,subprocess as s
q=lambda *a: json.loads(s.check_output(['niri','msg','-j',*a]))
w=[x for x in q('windows') if x['id']==$ID][0]
o=[x['output'] for x in q('workspaces') if x['id']==w['workspace_id']][0]
print(o, q('outputs')[o]['logical']['scale'])")
SC=${SC%.0}
gpu-screen-recorder -w $OUT -f 30 -cursor ${CURSOR:-no} -o $O/$name.raw.mp4 >/dev/null 2>&1 & R=$!
sleep 1.5
for k in $keys; do
  if [[ $k == *.* ]]; then sleep $k; else niri msg action focus-window --id $ID; wtype "$k"; fi
done
sleep 1; kill -INT $R; wait $R || true; [ -z "$P" ] || kill $P || true
# crop the window, then (unless CROP=1) its middle, and make a palette GIF
ffmpeg -loglevel error -y -i $O/$name.raw.mp4 -vf "crop=$((W*SC)):$((H*SC)):$((PX*SC)):$((PY*SC)),crop=iw*${CROP:-0.72}:min(ih\,ih*(${CROP:-0.72}+0.12)):(iw-ow)/2:(ih-oh)/2,fps=15,scale=${GW:-800}:-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4" $O/$name.gif
rm -f $O/$name.raw.mp4
echo "$name.gif pos=$PX,$PY $(du -h $O/$name.gif | cut -f1)"
