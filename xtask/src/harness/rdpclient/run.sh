#!/bin/sh
# Automatic RDP client for FossAi tests.
# usage: run.sh HOST PORT USER PASS WIDTH HEIGHT [extra xfreerdp args...]
# Actions are read from /out/actions.txt (one per line):
#   sleep SECONDS | shot NAME | click X Y | move X Y | type TEXT | key KEYSYM | wheel up|down
#   clip-set TEXT (the X clipboard of the client) | clip-get (into /out/events.log)
#   clip-set-long N TEXT (N lines of TEXT, UTF-8) | clip-bytes (size and first line into /out/events.log)
#   resize W H (the client's window; with /dynamic-resolution the session follows)
#   drag X1 Y1 X2 Y2 (left button held, in 8 steps)
# Screenshots go to /out/NAME.png, the client log to /out/client.log.
HOST=$1; PORT=$2; USER=$3; PASS=$4; W=$5; H=$6; shift 6
# The display number comes from the harness (one per client): with
# `--network host` (CI) every container shares the abstract socket
# @/tmp/.X11-unix/X<n>, and two clients on one runner on :1 drove and killed
# each other's X server (18.12, runs 50237448549 / 50254064790).
D=${FOSSAI_X_DISPLAY:-1}
Xvfb :$D -screen 0 ${W}x${H}x24 -nolisten tcp >/dev/null 2>&1 &
export DISPLAY=:$D
sleep 1
xfreerdp3 /v:$HOST:$PORT /u:$USER /p:"$PASS" /cert:ignore /size:${W}x${H} /bpp:32 \
    -decorations /window-position:0x0 /log-level:INFO "$@" >/out/client.log 2>&1 &
PID=$!
if [ -f /out/actions.txt ]; then
  while IFS= read -r line || [ -n "$line" ]; do
    set -- $line
    case "$1" in
      sleep) sleep "$2" ;;
      shot) import -window root "/out/$2.png"; echo "shot $2" ;;
      click) xdotool mousemove "$2" "$3" click 1 ;;
      move) xdotool mousemove "$2" "$3" ;;
      type) shift; xdotool type --delay 80 "$*" ;;
      key) xdotool key "$2" ;;
      drag) xdotool mousemove "$2" "$3" mousedown 1; i=1; while [ $i -le 8 ]; do xdotool mousemove $(( $2 + ($4 - $2) * i / 8 )) $(( $3 + ($5 - $3) * i / 8 )); sleep 0.05; i=$((i+1)); done; xdotool mouseup 1 ;;
      wheel) if [ "$2" = up ]; then xdotool click 4; else xdotool click 5; fi ;;
      clip-set) shift; printf '%s' "$*" | xclip -selection clipboard -i ;;
      clip-set-long) shift; n=$1; shift; i=0; while [ $i -lt $n ]; do printf '%s\n' "$*"; i=$((i+1)); done | xclip -selection clipboard -t UTF8_STRING -i ;;
      clip-bytes) echo "CLIPBYTES=$(timeout 10 xclip -selection clipboard -t UTF8_STRING -o | wc -c) CLIPHEAD=[$(timeout 10 xclip -selection clipboard -t UTF8_STRING -o | head -n 1)]" >> /out/events.log ;;
      clip-get) echo "CLIPBOARD=[$(timeout 10 xclip -selection clipboard -o 2>&1)]" >> /out/events.log ;;
      resize) xdotool search --name FreeRDP windowsize %@ "$2" "$3"; echo "resize $2 $3" >> /out/events.log ;;
    esac
    if ! kill -0 $PID 2>/dev/null; then echo "client exited"; break; fi
  done < /out/actions.txt
else
  sleep 15; import -window root /out/shot.png
fi
kill $PID 2>/dev/null
sleep 1
tail -n 40 /out/client.log
