#!/bin/zsh
# rec.sh WID NAME : capture window frames until NAME.stop exists, then stitch to videos/NAME.mp4
W=$1; N=$2; D=/tmp/capi-mux-r0/rec-$N; rm -rf $D; mkdir -p $D
OUT=~/repos/captain-mux-r0-reports/2026-12-18/videos
i=0; t0=$(date +%s.%N 2>/dev/null || python3 -c 'import time;print(time.time())')
start=$(python3 -c 'import time;print(time.time())')
while [[ ! -e $D.stop ]]; do
  screencapture -x -o -l$W $D/$(printf %05d $i).png 2>/dev/null && i=$((i+1))
  sleep 0.15
done
end=$(python3 -c 'import time;print(time.time())')
fps=$(python3 -c "print(round($i/($end-$start),3))")
echo "$i frames, fps $fps" > $D.info
/opt/homebrew/bin/ffmpeg -y -loglevel error -framerate $fps -i $D/%05d.png -vf "scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p" -c:v libx264 -crf 28 -preset slow -r 10 $OUT/$N.mp4
ls -la $OUT/$N.mp4 >> $D.info
