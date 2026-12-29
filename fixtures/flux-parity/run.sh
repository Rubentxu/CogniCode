#!/bin/sh
# CGH-361 Flux parity lane runner (AFV-03 closure execution).
#
# Executes the real Flux checker (flux-driver) over the seven
# comparable sheets: six laboratory fixtures (good/edge/idle x
# range/progress) and the real QueuePolicy::admits body, plus
# the three AFV-09 inference cases (CGH-367: a missing relational
# hypothesis, an unbounded clamp range, and a modular call whose
# caller omits the callee precondition). Each
# crate is checked independently; a rejection (exit 101) is an
# expected verdict for refuted sheets, not a runner failure.
# The runner exits 0 when every crate produced a verdict,
# 1 only on infrastructure failure (missing driver, timeout).
#
# Invocation notes (measured on this machine, Flux 9f00f61 /
# nightly-2026-11-23):
# - `cargo flux check` spawns cargo with RUSTC=flux-driver but
#   no -Fverify flag reaches the driver, so verification stays
#   off (a deliberately false signature is accepted). The lane
#   therefore invokes flux-driver directly with explicit
#   -Fverify=on -Ffull-compilation=on via RUSTFLAGS.
# - Fixture sources omit `#![register_tool(flux)]` (the driver
#   pre-registers the tool in verify mode; keeping the line is
#   a duplicate_tools error). Everything else is verbatim.
# - sccache must not wrap flux-driver: RUSTC_WRAPPER is emptied.
set -u

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
target_base=${FLUX361_TARGET_BASE:-$root/target-flux361/flux}
tmpdir=${TMPDIR:-$root/.tmp-flux361/tmp}
evidence="$here/evidence"
mkdir -p "$target_base" "$tmpdir" "$evidence"

nightly_lib="$HOME/.rustup/toolchains/nightly-2026-11-23-x86_64-unknown-linux-gnu/lib"
driver="$HOME/.flux/sysroot/bin/flux-driver"
if [ ! -x "$driver" ]; then
    echo "run.sh: flux-driver not found at $driver" >&2
    exit 1
fi

{
    echo "flux: $(flux --version 2>&1)"
    echo "cargo-flux: $(cargo flux --version 2>&1)"
    echo "rustc (nightly-2026-11-23): $(rustup run nightly-2026-11-23 rustc --version 2>&1)"
    echo "sysroot toolchain: $(grep '^toolchain' "$HOME/.flux/sysroot/sysroot.toml" 2>&1)"
} > "$evidence/versions.txt"

crates="lab-good-range lab-good-progress lab-edge-range lab-edge-progress lab-idle-range lab-idle-progress real-queuepolicy-admits inf-step-progress-missing-hyp inf-clamp-range-unbounded inf-mod-advance-call"
infra_fail=0
for crate in $crates; do
    target="$target_base/$crate"
    rm -rf "$target"
    log="$evidence/$crate.txt"
    echo "== $crate"
    (
        cd "$here/$crate" || exit 1
        LD_LIBRARY_PATH="$nightly_lib:${LD_LIBRARY_PATH:-}" \
        RUSTC_WRAPPER= \
        RUSTC="$driver" \
        RUSTFLAGS="-Fverify=on -Ffull-compilation=on -Fsummary=true" \
        CARGO_TARGET_DIR="$target" \
        TMPDIR="$tmpdir" \
        timeout 120 cargo check
    ) > "$log" 2>&1
    code=$?
    echo "== $crate exit=$code log=$log"
    if [ "$code" = "124" ]; then
        infra_fail=1
    fi
done

if [ "$infra_fail" != "0" ]; then
    echo "run.sh: at least one crate timed out (see evidence/)" >&2
    exit 1
fi
echo "run.sh: lane complete; verdicts in $evidence"
exit 0
