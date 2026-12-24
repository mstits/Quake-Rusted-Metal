#!/bin/bash
# bench-timedemo — repeatable fps measurement for the renderer.
#
# Runs each demo N times through `timedemo` with -timedemoexit (the engine
# quits as soon as the result line prints, so the whole sweep is unattended)
# and reports per-demo mean/min/max/stdev fps. Use it to bracket any
# performance-affecting change: run before, run after, compare the means
# against the run-to-run spread.
#
# Fullscreen presentation can still be display-paced. For completed GPU
# frame rates without presentation, use tests/benchmark.py --offscreen.
#
# Usage: tests/bench_timedemo.sh [runs] [demo ...]
#   defaults: 3 runs each of demo1 demo2 demo3
# Extra engine args can be injected via MQ_BENCH_ARGS, e.g.
#   MQ_BENCH_ARGS="+r_rt_split_blas 0" tests/bench_timedemo.sh
#
# Results echo per-run and land in /tmp/mq_bench_timedemo/<demo>.txt
# (one fps value per line) for diffing across builds.
set -eo pipefail

cd "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" &> /dev/null && pwd)/.."

BIN="build/Quake.app/Contents/MacOS/Quake"
RUNS="${1:-3}"
shift 2>/dev/null || true
DEMOS=("${@:-demo1 demo2 demo3}")
# re-split the default string if no explicit demos were passed
if [ $# -eq 0 ]; then DEMOS=(demo1 demo2 demo3); fi
OUT="/tmp/mq_bench_timedemo"

if [ ! -x "$BIN" ]; then
    echo "bench-timedemo: $BIN not found — run ./build.sh first" >&2
    exit 1
fi

mkdir -p "$OUT"

for demo in "${DEMOS[@]}"; do
    : > "$OUT/$demo.txt"
    for i in $(seq 1 "$RUNS"); do
        # The result line is "NNN frames  SS.S seconds  FFF.F fps"
        if ! line=$("$BIN" -basedir . -nocdaudio -timedemoexit +vid_fullscreen 1 ${MQ_BENCH_ARGS:-} \
               +timedemo "$demo" 2>/dev/null \
               | grep -E '^[[:space:]]*[0-9]+ frames .* seconds .* fps$' | tail -1); then
            echo "bench-timedemo: $demo run $i failed or produced no fps line" >&2
            exit 1
        fi
        fps=$(echo "$line" | awk '{print $(NF-1)}')
        echo "$fps" >> "$OUT/$demo.txt"
        echo "  $demo run $i: $line"
    done
done

echo
echo "demo      runs   mean      min       max     stdev"
for demo in "${DEMOS[@]}"; do
    awk -v d="$demo" '
        { s += $1; ss += $1*$1; if (NR==1 || $1<min) min=$1; if ($1>max) max=$1 }
        END {
            m = s/NR; v = ss/NR - m*m; if (v < 0) v = 0;
            printf "%-8s %4d  %7.1f  %7.1f  %7.1f  %7.2f\n", d, NR, m, min, max, sqrt(v)
        }' "$OUT/$demo.txt"
done
