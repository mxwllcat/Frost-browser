#!/bin/bash
set -eu
export GDK_BACKEND=x11 GDK_SCALE=1 GDK_DPI_SCALE=1
d=$(mktemp -d)
export XDG_CONFIG_HOME="$d/config"
echo '<title>Lite Test</title><style>h1{color:red}</style><h1 id="x">Hello</h1><p>paragraph <a href="/">Link</a></p><img src="pic.png"><script>document.getElementById("x").textContent="JS works";console.log("Hello Frost")</script>' > "$d/index.html"
magick -size 40x40 xc:blue "$d/pic.png"
python3 -m http.server 18743 --bind 127.0.0.1 --directory "$d" &
s=$!
target/release/frost &
p=$!
trap 'kill "$s" "$p" || true' EXIT
measure(){
 sleep 1
 python3 - "$p" <<'PY'
import sys,pathlib
def mem(p):
 root=pathlib.Path('/proc')/p
 try:
  size=int(next(l for l in (root/'smaps_rollup').read_text().splitlines() if l.startswith('Pss:')).split()[1])
  return size+sum(mem(c) for f in root.glob('task/*/children') for c in f.read_text().split())
 except OSError:return 0
print('PSS MiB',round(mem(sys.argv[1])/1024,1))
PY
}
measure
xdotool search --onlyvisible --name Frost windowfocus --sync
sleep 0.4
xdotool key --delay 100 ctrl+t
measure
xdotool key --delay 100 ctrl+l
xdotool type http://127.0.0.1:18743/
xdotool key --delay 100 Return
sleep 0.5
measure
magick import -window root -crop 1060x700+0+0 -resize 640 "$d/lite.png"
echo "$d"
xdotool key --delay 100 F12
sleep 0.4
measure
magick import -window root -crop 1060x700+0+0 -resize 640 "$d/advanced.png"
xdotool key --delay 100 Escape
sleep 0.3
xdotool search --onlyvisible --name Frost windowfocus --sync
xdotool key --delay 100 ctrl+w
measure
