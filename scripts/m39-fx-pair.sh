#!/bin/zsh
# One paired fixture run: baseline vs candidate example binaries, alternating.
set -eu
BASE=$1
CAND=$2
OUT=$3
IDX=$4
mkdir -p "$OUT"
run_one() {
  local bin=$1 tag=$2 i=$3
  local tmp="$OUT/.tmp-$i-$tag"
  /usr/bin/time -p "$bin" > "$tmp.stdout" 2> "$tmp.time" || exit 9
  head -n 10 "$tmp.stdout" > "$tmp.stable"
  local sha=$(shasum -a 256 "$tmp.stable" | cut -d' ' -f1)
  if [ -f "$OUT/stable.sha" ] && [ "$(cat "$OUT/stable.sha")" != "$sha" ]; then
    echo "PARITY MISMATCH at $i-$tag: $sha vs $(cat "$OUT/stable.sha")" >&2
    exit 8
  fi
  echo "$sha" > "$OUT/stable.sha"
  mv "$tmp.stdout" "$OUT/fx-$i-$tag.stdout"
  mv "$tmp.stable" "$OUT/fx-$i-$tag.stable"
  mv "$tmp.time" "$OUT/fx-$i-$tag.time"
  grep search_seconds "$OUT/fx-$i-$tag.stdout"
}
run_one "$BASE" baseline "$IDX"
run_one "$CAND" candidate "$IDX"
