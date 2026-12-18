#!/usr/bin/env bash
# Runs the standard radio-sim scenarios and writes the result tables into docs/wireless-sim-report.md (between the
# radio-sim markers; the text around them is kept). Same command, same seeds: same numbers.
#
#   tools/radio-sim-report.sh            tables only (about 5 s once built)
#   tools/radio-sim-report.sh --fuzz     also the heavy parser fuzz and the long sweeps (about 1 minute)
#
# Heavy builds: run `bus acquire build` first (and `bus release build` after) when other agents are working.
set -euo pipefail

cd "$(dirname "$0")/.."
REPORT=../docs/wireless-sim-report.md
FUZZ=0
[ "${1:-}" = "--fuzz" ] && FUZZ=1

: "${CARGO_BUILD_JOBS:=4}"
export CARGO_BUILD_JOBS
nice -n 10 cargo build --release --locked -p lykboard-radio-sim >&2
BIN="${CARGO_TARGET_DIR:-target}/release/radio-sim"

NOW=$(date -u +%Y-%m-%d)
TMP=$(mktemp)
trap 'rm -f "$TMP"' EXIT

{
  echo '<!-- radio-sim:begin -->'
  echo "Generated $NOW by \`firmware/tools/radio-sim-report.sh\` (the numbers do not depend on the date or the machine; \`git log -1 -- docs/wireless-sim-report.md\` says which commit)."
  echo
  echo '### Standard scenarios'
  echo
  echo '`radio-sim run all` (each scenario with its own seed, 60 s of virtual time unless the name says otherwise; latency is scan-to-host: the F723 hands a report over to the host receiving it):'
  echo
  "$BIN" run all --markdown || true   # known misses are marked in the table; unknown ones are caught by the tests
  echo
  BEFORE=../docs/wireless-sim-before.md
  if [ -f "$BEFORE" ]; then
    echo '### Before and after channel adaptation (same scenarios, same seeds)'
    echo
    echo '"Before" is `docs/wireless-sim-before.md` (commit 99ee238, the firmware logic of 2153c66); "after" is this run. Each cell is before to after.'
    echo
    echo '| scenario | p50 ms | p99 ms | p99.9 ms | max ms | states lost | air retransmits % | radio mA |'
    echo '|---|---|---|---|---|---|---|---|'
    "$BIN" run all --markdown > "$TMP.after" || true
    awk -F'|' '
      function t(x) { gsub(/^ +| +$/, "", x); return x }
      function lost(x) { split(t(x), a, " "); return a[1] }
      function pct(x) { x = t(x); sub(/ %$/, "", x); return x }
      FNR == NR { if (NF > 12 && t($2) != "scenario" && t($2) !~ /^-/) b[t($2)] = $0; next }
      NF > 12 && t($2) != "scenario" && t($2) !~ /^-/ {
        n = t($2)
        if (!(n in b)) next
        split(b[n], x, "|")
        printf "| %s | %s to %s | %s to %s | %s to %s | %s to %s | %s to %s | %s to %s | %s to %s |\n", n,
          t(x[4]), t($4), t(x[5]), t($5), t(x[6]), t($6), t(x[7]), t($7), lost(x[8]), lost($8), pct(x[9]), pct($9), t(x[12]), t($12)
      }' "$BEFORE" "$TMP.after"
    rm -f "$TMP.after"
    echo
  fi
  echo '### Seed sweep (10 seeds each, worst case across them)'
  echo
  echo 'Command: `radio-sim run <scenario> --seed N` for N = 1 to 10.'
  echo
  echo '| scenario | worst p50 ms | worst p99 ms | worst max ms | worst states lost | worst stuck ms |'
  echo '|---|---|---|---|---|---|'
  for s in clean-steno clean-roll wifi-busy ble-overlap burst-loss dup-reorder bit-errors uart-noise dongle-unplug range-12m-wall wifi1-60 wifi-two-1-11 wifi-three-90 microwave ble-three range-edge wifi13-arrives wifi-comes-and-goes; do
    for n in 1 2 3 4 5 6 7 8 9 10; do { "$BIN" run "$s" --seed "$n" --markdown || true; } | tail -1; done |
      awk -F'|' -v s="$s" '
        { gsub(/ /,"",$4); gsub(/ /,"",$5); gsub(/ /,"",$7); gsub(/ /,"",$10);
          split($8, l, "/"); gsub(/ /,"",l[1]);
          if ($4+0>p50) p50=$4+0; if ($5+0>p99) p99=$5+0; if ($7+0>mx) mx=$7+0; if (l[1]+0>lost) lost=l[1]+0; if ($10+0>st) st=$10+0 }
        END { printf "| %s | %.2f | %.2f | %.2f | %d | %.1f |\n", s, p50, p99, mx, lost, st }'
  done
  echo
  echo '### Tests'
  echo
  echo '```'
  nice -n 10 cargo test --locked -p lykboard-radio-link -p lykboard-radio-sim -- --test-threads=4 2>&1 | grep -E '^test result' | awk '{p+=$4; f+=$6; i+=$8} END {printf "radio-link + radio-sim: %d passed, %d failed, %d ignored\n", p, f, i}'
  if [ "$FUZZ" = 1 ]; then
    echo "heavy (ignored) fuzz, 40 million inputs per parser, release build:"
    nice -n 10 cargo test --release --locked -p lykboard-radio-link --test fuzz -- --ignored --test-threads=3 2>&1 | grep -E '^test |^test result'
  fi
  echo '```'
  echo '<!-- radio-sim:end -->'
} > "$TMP"

if [ -f "$REPORT" ] && grep -q 'radio-sim:begin' "$REPORT"; then
  awk -v new="$TMP" '
    /<!-- radio-sim:begin -->/ { while ((getline line < new) > 0) print line; skip=1; next }
    /<!-- radio-sim:end -->/ { skip=0; next }
    !skip { print }' "$REPORT" > "$REPORT.new"
  mv "$REPORT.new" "$REPORT"
  echo "updated $REPORT" >&2
else
  cat "$TMP"
fi
