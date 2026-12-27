#!/bin/sh
# Fuzzes every target (§16 A10). Needs a nightly toolchain with cargo-fuzz.
#   fuzz/run.sh [seconds] [work folder]
# Six parser workers run at once (four on plain G-code, one on each .gcode.3mf way in), then the config for a short while.
set -u
cd "$(dirname "$0")/.."
seconds=${1:-660}
work=${2:-fuzz/target/work}
for t in gcode threemf assembly config; do
    mkdir -p "$work/corpus/$t" "$work/artifacts/$t" "$work/logs"
    [ -d "fuzz/seeds/$t" ] && cp fuzz/seeds/$t/* "$work/corpus/$t/"
done
[ -f demo_assets/cube-simple.gcode.3mf ] && cp demo_assets/cube-simple.gcode.3mf "$work/corpus/threemf/"
cargo fuzz build || exit 1
bin=${CARGO_TARGET_DIR:-fuzz/target}/$(rustc -vV | sed -n 's/^host: //p')/release
# One core per worker.
export RAYON_NUM_THREADS=1
run() { # target, log name, extra libFuzzer options
    target=$1 log=$2
    shift 2
    # A time-out or an allocation beyond these is a hang or a runaway, not a slow input.
    "$bin/$target" "$work/corpus/$target" -artifact_prefix="$work/artifacts/$target/" -timeout=10 -rss_limit_mb=2048 -print_final_stats=1 "$@" \
        >"$work/logs/$log.log" 2>&1
    echo "$log: exit $?"
}
for i in 1 2 3 4; do
    run gcode gcode$i -max_total_time="$seconds" -max_len=16384 -dict=fuzz/dict/gcode.dict -reload=1 &
done
run threemf threemf -max_total_time="$seconds" -max_len=600000 &
run assembly assembly -max_total_time="$seconds" -max_len=16384 -dict=fuzz/dict/assembly.dict &
wait
run config config -max_total_time=$((seconds / 6)) -max_len=8192
