#!/bin/bash
# verify-sim — the byte-exact gate for the parallel simulation.
#
# Runs the same scripted headless (-dedicated) scenario twice — serial
# (sv_parallel 0) and parallel (sv_parallel 1) — with a fixed timestep and
# the deterministic statehash harness on, then diffs the per-frame
# STATEHASH streams. Any divergence between the two runs is a parallel-sim
# correctness bug by definition: parallelism must not change observable
# results (PIVOT.md).
#
# The scenario loads a map and fires `gibstorm` (fixed-seed LCG spawn of
# SOLID_NOT bounce gibs — exactly the entity class the parallel hybrid
# simulates across cores) so the parallel path is actually exercised, then
# self-terminates after sv_simframes hashed frames.
#
# Usage: tests/verify_sim.sh [map] [frames] [gibs]
#   defaults: e1m1, 600 frames, 800 gibs
#
# On divergence, rerun with sv_statehash 2 for the per-entity EDUMP dump
# that pinpoints which edict/field diverged first.
set -eo pipefail

cd "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" &> /dev/null && pwd)/.."

BIN="build/Quake.app/Contents/MacOS/Quake"
MAP="${1:-e1m1}"
FRAMES="${2:-600}"
GIBS="${3:-800}"
OUT="/tmp/mq_verify_sim"

if [ ! -x "$BIN" ]; then
    echo "verify-sim: $BIN not found — run ./build.sh first" >&2
    exit 1
fi

run_one() { # $1 = sv_parallel value, $2 = output file
    "$BIN" -dedicated -basedir . \
        +sv_statehash 1 +sv_simframes "$FRAMES" +sv_parallel "$1" \
        +host_framerate 0.0138889 \
        +map "$MAP" +gibstorm "$GIBS" \
        2>/dev/null | grep '^STATEHASH' > "$2" || true
    local n
    n=$(wc -l < "$2" | tr -d ' ')
    if [ "$n" -ne "$FRAMES" ]; then
        echo "verify-sim: expected $FRAMES STATEHASH lines, got $n (sv_parallel $1)" >&2
        exit 1
    fi
}

mkdir -p "$OUT"
echo "verify-sim: $MAP, $FRAMES frames, $GIBS gibs — serial run..."
run_one 0 "$OUT/serial.txt"
echo "verify-sim: parallel run..."
run_one 1 "$OUT/parallel.txt"

if diff -q "$OUT/serial.txt" "$OUT/parallel.txt" > /dev/null; then
    echo "verify-sim: OK — $FRAMES frames bit-identical (serial vs parallel)"
else
    first=$(diff "$OUT/serial.txt" "$OUT/parallel.txt" | head -4)
    echo "verify-sim: DIVERGENCE — serial and parallel STATEHASH streams differ:" >&2
    echo "$first" >&2
    echo "(streams in $OUT/; rerun the scenario with +sv_statehash 2 for EDUMP)" >&2
    exit 1
fi
