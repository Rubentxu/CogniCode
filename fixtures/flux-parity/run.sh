#!/bin/sh
# CGH-361 Flux parity lane runner (AFV-03 closure execution),
# extended by CGH-376 with std extern specs and an
# anti-over-approval counterexample.
#
# Executes the real Flux checker (flux-driver) over the seven
# comparable sheets: six laboratory fixtures (good/edge/idle x
# range/progress) and the real QueuePolicy::admits body, plus
# the three AFV-09 inference cases (CGH-367: a missing relational
# hypothesis, an unbounded clamp range, and a modular call whose
# caller omits the callee precondition), plus the CGH-376
# counterexample crate (counter-sat-add-eq-plain), which must
# stay rejected. Each crate is checked independently; a
# rejection (exit 101) is an expected verdict for refuted
# sheets, not a runner failure. The runner exits 0 when every
# crate produced a verdict, 1 only on infrastructure failure
# (missing driver, timeout).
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
# - CGH-376: `-Fstd-extern-specs=true` injects the sysroot's
#   flux_core/flux_alloc extern-spec crates (sysroot.toml
#   `extern_spec = true` entries) as force externs, which carry
#   the upstream std specs (e.g. saturating_add/sub as clamp).
#   The injection alone fails with E0463: flux_alloc depends on
#   flux_core and flux_core on the flux_attrs proc-macro dylib,
#   and cargo's rustc invocation for these dependency-less
#   fixture crates has no search path to <flux-sysroot>/lib.
#   Adding `-L dependency=<flux-sysroot>/lib` resolves the
#   transitive deps; accepted summaries still report
#   `0 trusted; 0 ignored` (extern specs are assumptions about
#   std, not trusted local items). A side effect is an
#   unused-feature warning for the driver-injected
#   `custom_inner_attributes` crate attribute; verdicts are
#   unaffected.
set -u

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
target_base=${FLUX361_TARGET_BASE:-$root/target-flux361/flux}
tmpdir=${TMPDIR:-$root/.tmp-flux361/tmp}
evidence="$here/evidence"
mkdir -p "$target_base" "$tmpdir" "$evidence"

nightly_lib="$HOME/.rustup/toolchains/nightly-2026-11-23-x86_64-unknown-linux-gnu/lib"
driver="$HOME/.flux/sysroot/bin/flux-driver"
flux_lib="$HOME/.flux/sysroot/lib"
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

crates="lab-good-range lab-good-progress lab-edge-range lab-edge-progress lab-idle-range lab-idle-progress real-queuepolicy-admits inf-step-progress-missing-hyp inf-clamp-range-unbounded inf-mod-advance-call counter-sat-add-eq-plain"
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
        RUSTFLAGS="-Fverify=on -Ffull-compilation=on -Fsummary=true -Fstd-extern-specs=true -L dependency=$flux_lib" \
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
