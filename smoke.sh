#!/bin/bash
set -eu
export GDK_BACKEND=x11 GDK_SCALE=1 GDK_DPI_SCALE=1
d=$(mktemp -d)
export XDG_CONFIG_HOME="$d/config"
echo '<title>Glacier Test</title><style>h1{color:red}</style><h1 id="x">Hello</h1><p>paragraph <a href="/">Link</a></p><div style="display:flex"><img width="40" height="40" src="pic.png"><input value="Поиск"></div><script>document.getElementById("x").textContent="JS works";console.log("Hello Frost")</script>' > "$d/index.html"
magick -size 40x40 xc:blue "$d/pic.png"
python3 -m http.server 18743 --bind 127.0.0.1 --directory "$d" 2>"$d/http.log" &
s=$!
target/release/frost &
p=$!
python3 tests/memory.py "$p" "$d" &
monitor=$!
trap 'kill "$s" "$p" "$monitor" 2>/dev/null || true' EXIT
measure(){
 sleep 1
 echo "$1" >"$d/next"
 mv "$d/next" "$d/phase"
 while test -e "$d/phase"; do
   kill -0 "$monitor"
   sleep 0.05
 done
}
measure startup
xdotool search --onlyvisible --name Frost windowfocus --sync
sleep 0.4
xdotool key --delay 100 ctrl+t
measure tab
xdotool key --delay 100 ctrl+l
xdotool type http://127.0.0.1:18743/
xdotool key --delay 100 Return
sleep 0.5
# Run under a window manager to exercise reflow with a live image and entry.
for i in {1..8}; do
  xdotool key F11
  sleep 0.35
  kill -0 "$p"
done
measure page
magick import -window root -crop 1060x700+0+0 -resize 640 "$d/glacier.png"
echo "$d"
xdotool key --delay 100 F12
sleep 0.4
measure tools
magick import -window root -crop 1060x700+0+0 -resize 640 "$d/advanced.png"
xdotool key --delay 100 Escape
sleep 0.3
xdotool search --onlyvisible --name Frost windowfocus --sync
xdotool key --delay 100 ctrl+w
measure warmup

for cycle in {1..5}; do
 xdotool key ctrl+t
 xdotool key ctrl+l
 xdotool type --delay 2 http://127.0.0.1:18743/
 xdotool key Return
 measure loaded
 kill -0 "$s"
 test "$(grep -c 'GET / HTTP.* 200 ' "$d/http.log")" -ge "$((cycle + 1))"
 xdotool key ctrl+w
 measure closed
done
measure done
wait "$monitor"
