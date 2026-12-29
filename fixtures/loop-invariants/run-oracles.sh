#!/bin/sh
# CGH-368 (AFV-10) oracle lane: real Kani 0.69.0 and Flux 9f00f61 over
# the loop comparables. Per-crate logs land in evidence/; a rejected
# Flux check (exit 101) or a failed Kani harness is an expected
# verdict for the mutant/incomparable sheets, not a runner failure.
# The runner exits 1 only on infrastructure failure (missing tool,
# timeout). Flux uses the flux-driver technique of
# fixtures/flux-parity/run.sh (cargo check with RUSTC=flux-driver and
# -Fverify=on; `cargo flux` does not forward -Fverify).
set -u

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
evidence="$here/evidence"
mkdir -p "$evidence"
tmpdir=${TMP368_TMPDIR:-$here/.tmp-oracles}
mkdir -p "$tmpdir"

{
    echo "kani: $(kani --version 2>&1 | head -1)"
    echo "flux: $(flux --version 2>&1)"
    echo "rustc (nightly-2026-11-23): $(rustup run nightly-2026-11-23 rustc --version 2>&1)"
} > "$evidence/versions.txt" 2>&1

infra_fail=0

echo "== kani --default-unwind 12 (sufficient for n <= 10)"
timeout 240 kani --default-unwind 12 "$here/kani/kani_harness.rs" > "$evidence/kani-unwind12.txt" 2>&1
code12=$?
echo "== kani unwind12 exit=$code12"
echo "== kani --default-unwind 3 (insufficient unwinding)"
timeout 240 kani --default-unwind 3 "$here/kani/kani_harness.rs" > "$evidence/kani-unwind3.txt" 2>&1
code3=$?
echo "== kani unwind3 exit=$code3"
case "$code12" in 124) infra_fail=1 ;; esac
case "$code3" in 124) infra_fail=1 ;; esac

nightly_lib="$HOME/.rustup/toolchains/nightly-2026-11-23-x86_64-unknown-linux-gnu/lib"
driver="$HOME/.flux/sysroot/bin/flux-driver"
if [ ! -x "$driver" ]; then
    echo "run-oracles.sh: flux-driver not found at $driver" >&2
    exit 1
fi
for crate in counter accumulator stuck; do
    target="$tmpdir/target-$crate"
    rm -rf "$target"
    log="$evidence/flux-$crate.txt"
    echo "== flux $crate"
    (
        cd "$here/flux/$crate" || exit 1
        LD_LIBRARY_PATH="$nightly_lib:${LD_LIBRARY_PATH:-}" \
        RUSTC_WRAPPER= \
        RUSTC="$driver" \
        RUSTFLAGS="-Fverify=on -Ffull-compilation=on -Fsummary=true" \
        CARGO_TARGET_DIR="$target" \
        TMPDIR="$tmpdir" \
        timeout 180 cargo check
    ) > "$log" 2>&1
    code=$?
    echo "== flux $crate exit=$code log=$log"
    if [ "$code" = "124" ]; then
        infra_fail=1
    fi
done

if [ "$infra_fail" != "0" ]; then
    echo "run-oracles.sh: infrastructure failure (timeout); see $evidence" >&2
    exit 1
fi
echo "run-oracles.sh: lane complete; verdicts in $evidence"
exit 0
