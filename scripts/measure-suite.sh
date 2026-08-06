#!/usr/bin/env bash
# measure-suite.sh — one CSV row per measured test-suite run.
#
# Appends to .metrics/suite.csv (gitignored): date, git rev, mode, wall
# time in seconds, tests selected, tests passed, notes. Prints the latest
# row after every invocation.
#
# Modes:
#   nextest-fast          cargo nextest run --release (default profile)
#   nextest-full          cargo nextest run --release --profile full
#   affected-selection    cargo affected run over a probe change, 3 runs;
#                         row = median wall time and median selected count
#   coverage-collection   cargo llvm-cov test if available; otherwise the
#                         configured in-repo collection (cargo affected
#                         collect), with llvm-cov availability noted
#
# Usage:
#   scripts/measure-suite.sh            run all four modes
#   scripts/measure-suite.sh --all      same as above (week-style run)
#   scripts/measure-suite.sh nextest-fast affected-selection
#   scripts/measure-suite.sh --last     print the latest row only
#
# Idempotent: rows are appended, never truncated. The affected-selection
# probe is marker-based and trap-restored, so an interrupted run leaves the
# tree dirty only until the next invocation.

set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CSV_DIR="$ROOT/.metrics"
CSV="$CSV_DIR/suite.csv"
PROBE_FILE="$ROOT/crates/gd-data/src/arc.rs"
PROBE_MARKER="// affected-probe: measurement-only change"
MODE_LIST="nextest-fast nextest-full affected-selection coverage-collection"

now_s() {
    python3 -c 'import time; print("%.3f" % time.monotonic())'
}

elapsed() {
    # elapsed <start> -> seconds since the start timestamp
    python3 -c "import sys; print('%.3f' % ($(now_s) - $1))"
}

median() {
    python3 -c '
import sys
vals = sorted(float(x) for x in sys.stdin.read().split())
n = len(vals)
print(vals[n // 2] if n % 2 else (vals[n // 2 - 1] + vals[n // 2]) / 2)
'
}

median_int() {
    python3 -c '
import sys
vals = sorted(float(x) for x in sys.stdin.read().split())
n = len(vals)
m = vals[n // 2] if n % 2 else (vals[n // 2 - 1] + vals[n // 2]) / 2
print(int(round(m)))
'
}

csv_quote() {
    python3 -c '
import sys
s = sys.stdin.read()
if any(c in s for c in ",\"\n"):
    sys.stdout.write("\"" + s.replace("\"", "\"\"") + "\"")
else:
    sys.stdout.write(s)
'
}

append_row() {
    local mode="$1" wall="$2" selected="$3" passed="$4" notes="$5"
    local rev date
    rev="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"
    date="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    mkdir -p "$CSV_DIR"
    if [ ! -f "$CSV" ]; then
        echo "date,git_rev,mode,wall_time_s,tests_selected,tests_passed,notes" >"$CSV"
    fi
    {
        printf '%s,%s,%s,%.3f,%s,%s,' "$date" "$rev" "$mode" "$wall" "$selected" "$passed"
        printf '%s' "$notes" | csv_quote
        printf '\n'
    } >>"$CSV"
}

parse_nextest_summary() {
    # Read combined output on stdin; print "selected passed" from the
    # final summary line ("N test run:" / "N tests run:" in nextest
    # 0.9.143; "ran N tests:" in older releases).
    sed -nE 's/.* ([0-9]+) tests? run: ([0-9]+) passed.*/\1 \2/p; s/.* ran ([0-9]+) tests: ([0-9]+) passed.*/\1 \2/p' | tail -1
}

measure_nextest_fast() {
    echo "== nextest-fast =="
    local start parsed selected passed wall
    start="$(now_s)"
    parsed="$(cargo nextest run --release --no-fail-fast 2>&1 | parse_nextest_summary)"
    wall="$(elapsed "$start")"
    if [ -z "$parsed" ]; then
        echo "no nextest summary (did the run fail?)" >&2
        selected=0; passed=0
    else
        selected="${parsed%% *}"; passed="${parsed##* }"
    fi
    append_row nextest-fast "$wall" "$selected" "$passed" "cargo nextest run --release (default profile)"
}

measure_nextest_full() {
    echo "== nextest-full =="
    local start parsed selected passed wall
    start="$(now_s)"
    parsed="$(cargo nextest run --release --profile full --no-fail-fast 2>&1 | parse_nextest_summary)"
    wall="$(elapsed "$start")"
    if [ -z "$parsed" ]; then
        echo "no nextest summary (did the run fail?)" >&2
        selected=0; passed=0
    else
        selected="${parsed%% *}"; passed="${parsed##* }"
    fi
    append_row nextest-full "$wall" "$selected" "$passed" "cargo nextest run --release --profile full"
}

measure_affected_selection() {
    echo "== affected-selection =="
    if ! cargo affected --version >/dev/null 2>&1; then
        append_row affected-selection 0 0 0 "cargo-affected not installed; see TESTING.md"
        return 0
    fi
    if [ ! -f "$ROOT/target/affected/coverage.db" ]; then
        echo "no coverage DB; running cargo affected collect first"
        local cstart
        cstart="$(now_s)"
        if ! cargo affected collect --allow-dirty -- --no-fail-fast >/dev/null 2>&1; then
            echo "cargo affected collect failed; see TESTING.md for setup" >&2
            append_row affected-selection 0 0 0 "cargo affected collect failed"
            return 1
        fi
        echo "collect took $(elapsed "$cstart")s"
    fi
    probe_add || return 1
    local i start selected wall selected_tmp time_tmp
    selected_tmp=""; time_tmp=""
    for i in 1 2 3; do
        start="$(now_s)"
        local out
        out="$(cargo affected run -- --no-fail-fast 2>&1)"
        wall="$(elapsed "$start")"
        selected="$(printf '%s' "$out" | parse_nextest_summary)"
        if [ -z "$selected" ]; then
            selected=0
            printf '%s\n' "$out" | tail -3 >&2
        fi
        selected="${selected%% *}"
        echo "  run $i: selected=$selected time=${wall}s"
        selected_tmp="$selected_tmp
$selected"
        time_tmp="$time_tmp
$wall"
    done
    probe_remove
    local selected_median time_median
    selected_median="$(printf '%s\n' "$selected_tmp" | median_int)"
    time_median="$(printf '%s\n' "$time_tmp" | median)"
    append_row affected-selection "$time_median" "$selected_median" "$selected_median" \
        "median of 3 cargo affected run (probe: +1 comment line in crates/gd-data/src/arc.rs)"
}

measure_coverage_collection() {
    echo "== coverage-collection =="
    local start wall
    if cargo llvm-cov --version >/dev/null 2>&1; then
        start="$(now_s)"
        cargo llvm-cov test --workspace --release >/dev/null 2>&1
        wall="$(elapsed "$start")"
        append_row coverage-collection "$wall" 0 0 "cargo llvm-cov test --workspace --release"
    else
        start="$(now_s)"
        cargo affected collect --allow-dirty -- --no-fail-fast >/dev/null 2>&1
        wall="$(elapsed "$start")"
        append_row coverage-collection "$wall" 0 0 \
            "cargo-llvm-cov not installed; configured collection: cargo affected collect --allow-dirty -- --no-fail-fast (llvm-tools rustup component present)"
    fi
}

probe_add() {
    python3 - "$PROBE_FILE" "$PROBE_MARKER" <<'PYEOF'
import re, sys
path, marker = sys.argv[1], sys.argv[2]
src = open(path).read()
if marker in src:
    sys.exit(0)
m = re.search(r'^    fn [a-z_0-9]+\(\) \{$', src, re.M)
if not m:
    print("measure-suite: probe anchor not found in " + path, file=sys.stderr)
    sys.exit(1)
src = src[:m.end()] + "\n        " + marker + src[m.end():]
open(path, "w").write(src)
PYEOF
}

probe_remove() {
    python3 - "$PROBE_FILE" "$PROBE_MARKER" <<'PYEOF'
import sys
path, marker = sys.argv[1], sys.argv[2]
src = open(path).read()
open(path, "w").write(src.replace("\n        " + marker, ""))
PYEOF
}

print_last_row() {
    if [ -f "$CSV" ]; then
        tail -1 "$CSV"
    else
        echo "no rows yet"
    fi
}

run_mode() {
    # Map a mode name to its function (mode names contain hyphens).
    case "$1" in
        nextest-fast) measure_nextest_fast ;;
        nextest-full) measure_nextest_full ;;
        affected-selection) measure_affected_selection ;;
        coverage-collection) measure_coverage_collection ;;
        *) echo "unknown mode: $1 (expected one of: $MODE_LIST)" >&2; return 1 ;;
    esac
}

main() {
    local mode
    if [ $# -eq 0 ]; then
        set -- --all
    fi
    case "$1" in
        --last)
            print_last_row
            ;;
        --all)
            for mode in $MODE_LIST; do
                run_mode "$mode"
            done
            print_last_row
            ;;
        *)
            for mode in "$@"; do
                run_mode "$mode" || return 1
            done
            print_last_row
            ;;
    esac
}

trap 'probe_remove 2>/dev/null || true' EXIT INT TERM

main "$@"
