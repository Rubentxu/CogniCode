#!/usr/bin/env bash
# CGH-360 (AFV-02) — Kani parity lane. Runs OUTSIDE Guard and outside
# the production process: nothing in `cognicode`/`cogh` invokes it,
# and Kani is not a production dependency. PipelineK (or any local
# CI) calls this script as an external command.
#
# Honesty contract:
# - Kani absent or at the wrong version => verdict NOT_RUN with the
#   cause in the JSON report, exit 0 (the lane is prepared, parity
#   is not claimed; NOT_RUN is never PASS).
# - Kani present at the pinned version => each harness in
#   manifest.json is run, captures are normalized per obligation,
#   and the lane exits non-zero on any semantic discrepancy or gap.
# - Kani exit codes are recorded in the log but never treated as
#   proof; only obligation verdicts count.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LANE="$ROOT/scripts/kani-parity"
MANIFEST="$LANE/manifest.json"
OUT_DIR="${KANI_PARITY_OUT_DIR:-${TMPDIR:-$ROOT/.tmp-afv02}/kani-parity-afv02}"
CAPTURES="$OUT_DIR/captures"
mkdir -p "$CAPTURES"

PINNED="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["pinned_kani_version"])' "$MANIFEST")"
STARTED_MS="$(python3 -c 'import time; print(int(time.time()*1000))')"

normalize() {
  local reason="$1" observed="$2"
  python3 "$LANE/normalize_kani.py" "$MANIFEST" "$CAPTURES" "$OUT_DIR/report.json" \
    --reason "$reason" --kani-observed "$observed"
}

FOUND=""
if command -v kani >/dev/null 2>&1; then
  FOUND="$(kani --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1 || true)"
elif cargo kani --version >/dev/null 2>&1; then
  FOUND="$(cargo kani --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1 || true)"
fi

if [[ -z "$FOUND" ]]; then
  echo "KANI_PARITY NOT_RUN reason=kani_absent pinned=$PINNED"
  normalize "kani absent on this machine (no kani binary, no cargo-kani); install candidate declared in manifest.json, not executed by this lane" ""
  exit 0
fi

if [[ "$FOUND" != "$PINNED" ]]; then
  echo "KANI_PARITY NOT_RUN reason=version_mismatch pinned=$PINNED observed=$FOUND"
  normalize "kani version mismatch: pinned $PINNED, observed $FOUND" "$FOUND"
  exit 0
fi

echo "KANI_PARITY running pinned kani $FOUND (harness captures in $CAPTURES)"
# capture-key<TAB>harness<TAB>file<TAB>unwind per manifest row.
# Captures are keyed by fixture file stem: variants share harness
# names across files (k1/k2 -> check_prefix, progress/range ->
# check_step), so variant__harness keys overwrote each other and
# progress captures were lost to the later range capture.
python3 - "$MANIFEST" <<'PY' > "$OUT_DIR/plan.tsv"
import json, sys
from pathlib import Path
m = json.load(open(sys.argv[1]))
for h in m["harnesses"]:
    print(f"{Path(h['file']).stem}\t{h['harness']}\t{h['file']}\t{h['unwind']}")
PY

while IFS=$'\t' read -r key harness file unwind; do
  echo "== kani $file --harness $harness --default-unwind $unwind"
  # Kani 0.69.0 (standalone) has no `verify` subcommand and no JSON
  # stdout format: the input file is positional, `--output-format`
  # only takes regular|terse|old. The lane therefore captures the
  # regular text output (per-check Status/Description blocks, which
  # the normalizer parses) plus a machine-readable export-json
  # evidence file (-Z export-json, RFC 15) stored alongside; the
  # export file is evidence, not the normalization input, because
  # it omits descriptions of passing checks.
  HARNESS_STARTED_MS="$(python3 -c 'import time; print(int(time.time()*1000))')"
  timeout "${KANI_TIMEOUT_SECONDS:-180}" \
    kani "$ROOT/$file" --harness "$harness" --default-unwind "$unwind" \
    -Z export-json --export-json "$CAPTURES/$key.export.json" \
    > "$CAPTURES/$key.out" 2> "$CAPTURES/$key.err"
  rc=$?
  HARNESS_ENDED_MS="$(python3 -c 'import time; print(int(time.time()*1000))')"
  echo "   exit=$rc elapsed_ms=$((HARNESS_ENDED_MS - HARNESS_STARTED_MS)) (exit recorded, not proof)"
  if [[ $rc -eq 124 ]]; then
    echo "UNKNOWN timeout after ${KANI_TIMEOUT_SECONDS:-180}s" >> "$CAPTURES/$key.err"
  fi
done < "$OUT_DIR/plan.tsv"

normalize "" "$FOUND"
ENDED_MS="$(python3 -c 'import time; print(int(time.time()*1000))')"
echo "KANI_PARITY elapsed_ms=$((ENDED_MS - STARTED_MS)) report=$OUT_DIR/report.json"

python3 - "$OUT_DIR/report.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
status = 0 if (r["lane_status"] == "decided" and not r["discrepancies"]) else 1
sys.exit(status)
PY
