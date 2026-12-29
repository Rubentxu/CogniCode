//! Flux parity lane, prepared by AFV-03 and executed in the
//! CGH-361 closure over `fixtures/flux-parity/` (see
//! `docs/verification/afv03-modular-refinement.md` for the
//! per-sheet verdicts, classifications and denominator). The
//! real `QueuePolicy::admits` sheet, `NotEstablished` in that
//! closure for lack of a `saturating_add` model, is `Accepted`
//! since CGH-376, which resolves the sysroot std extern specs
//! in the runner; an anti-over-approval counterexample sheet
//! (saturating operation claimed equal to the plain operation)
//! stays rejected there.
//!
//! This module holds — as data, with tests — the six laboratory
//! contract sheets from the Flux fixtures
//! (`good`/`edge`/`idle` × `range`/`progress`), one
//! independent-contract sheet for the real product body
//! `QueuePolicy::admits`, the recorded Flux options (pinned in
//! [`FluxOptions::laboratory`]), and the rejection classifier /
//! parity comparator. The sheets' `flux_status` remains the
//! AFV-03 preparation record (`not_run`); executed verdicts live
//! in the fixtures and documentation above, never fabricated
//! here. A Flux rejection is never,
//! by itself, a counterexample: it classifies as *not
//! established*, *specification error*, or *confirmed refutation*
//! only with an independent witness replay (native execution),
//! per the preserved parity matrix.

use serde::{Deserialize, Serialize};

use super::outcome::LogicalState;

/// Options that affect Flux coverage, recorded per sheet so a
/// future run is reproducible instead of negotiated from memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FluxOptions {
    /// Overflow discipline (`strict` in every laboratory fixture).
    pub check_overflow: String,
    /// Functions trusted without checking (none declared).
    pub trusted: Vec<String>,
    /// Functions ignored (none declared).
    pub ignore: Vec<String>,
    /// Included modules (none declared beyond the fixture file).
    pub include: Vec<String>,
    /// Whether the sysroot std extern-spec crates (`flux_core` /
    /// `flux_alloc`, `extern_spec = true` in `sysroot.toml`) are
    /// injected as force externs (`-Fstd-extern-specs=true`,
    /// CGH-376). Their upstream specs model e.g. `usize`
    /// `saturating_add` as `clamp(num + rhs, 0, usize::MAX)` and
    /// `saturating_sub` as `clamp(num - rhs, 0, usize::MAX)`.
    /// Deserializes as `false` for records written before CGH-376.
    #[serde(default)]
    pub std_extern_specs: bool,
    /// Toolchain pin (Flux sysroot manifest, CGH-361 closure).
    pub toolchain: String,
    /// Flux version (CGH-361 closure).
    pub flux_version: String,
}

impl FluxOptions {
    /// The laboratory profile: strict overflow, nothing trusted.
    #[must_use]
    pub fn laboratory() -> Self {
        Self {
            check_overflow: "strict".to_string(),
            trusted: Vec::new(),
            ignore: Vec::new(),
            include: Vec::new(),
            std_extern_specs: true,
            toolchain: "nightly-2026-11-23-x86_64-unknown-linux-gnu".to_string(),
            flux_version: "9f00f61 (2026-12-24)".to_string(),
        }
    }
}

/// What this engine is expected to decide on a sheet, used to check
/// the prepared contracts against the real (non-Flux) engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedOwn {
    Proved,
    Refuted,
}

/// One prepared parity case: a body, one property, the contract in
/// both vocabularies, and the honest Flux status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FluxCaseSheet {
    pub id: String,
    pub symbol: String,
    pub body_variant: String,
    pub property: String,
    /// Plain Rust body for this engine (no Flux attributes).
    pub body_source: String,
    /// Precondition in the AFV-01 contract DSL.
    pub pre: String,
    /// Postcondition in the AFV-01 contract DSL (`out` = return).
    pub post: String,
    /// Prepared Flux signature, verbatim from the laboratory
    /// fixture (or the prepared draft for the product body).
    pub flux_sig: String,
    pub expected_own: ExpectedOwn,
    /// AFV-03 preparation record (`not_run`); the CGH-361 closure
    /// execution lives in `fixtures/flux-parity/` and its doc table.
    pub flux_status: String,
    /// Cause recorded with the NOT_RUN status.
    pub flux_not_run_cause: String,
    pub options: FluxOptions,
}

const NOT_RUN_CAUSE: &str = "flux binary absent on this machine (verified: not on PATH, \
    not in ~/.cargo/bin); installation requires supervisor authorization in a follow-up";

const LAB_PRE: &str = "1 <= limit && limit <= 255 && 0 <= used && used <= limit";
const LAB_RANGE_POST: &str = "out >= 0 && out <= limit";
const LAB_PROGRESS_POST: &str =
    "((used < limit && out == used + 1) || (used == limit && out == used))";

fn lab_sheet(
    variant: &str,
    property: &str,
    body_source: &str,
    post: &str,
    expected_own: ExpectedOwn,
) -> FluxCaseSheet {
    let refine = if property == "range" {
        "v >= 0 && v <= l"
    } else {
        "((u < l && v == u + 1) || (u == l && v == u))"
    };
    FluxCaseSheet {
        id: format!("lab/{variant}/{property}"),
        symbol: "step".to_string(),
        body_variant: variant.to_string(),
        property: property.to_string(),
        body_source: body_source.to_string(),
        pre: LAB_PRE.to_string(),
        post: post.to_string(),
        flux_sig: format!(
            "#[flux::opts(check_overflow = \"strict\")]\n#[flux::sig(fn(i32[@u], i32[@l]) -> i32{{v: {refine}}}\n    requires 1 <= l && l <= 255 && 0 <= u && u <= l)]"
        ),
        expected_own,
        flux_status: "not_run".to_string(),
        flux_not_run_cause: NOT_RUN_CAUSE.to_string(),
        options: FluxOptions::laboratory(),
    }
}

/// The six laboratory fixtures as prepared contract sheets.
/// Expected own-engine verdicts: the inert body satisfies range
/// and refutes progress; the `<=` edge body refutes both under
/// this domain; the good body proves both.
#[must_use]
pub fn laboratory_sheets() -> Vec<FluxCaseSheet> {
    let good =
        "pub fn step(used: i32, limit: i32) -> i32 { if used < limit { used + 1 } else { used } }";
    let edge =
        "pub fn step(used: i32, limit: i32) -> i32 { if used <= limit { used + 1 } else { used } }";
    let idle = "pub fn step(used: i32, limit: i32) -> i32 { used }";
    vec![
        lab_sheet("good", "range", good, LAB_RANGE_POST, ExpectedOwn::Proved),
        lab_sheet(
            "good",
            "progress",
            good,
            LAB_PROGRESS_POST,
            ExpectedOwn::Proved,
        ),
        lab_sheet("edge", "range", edge, LAB_RANGE_POST, ExpectedOwn::Refuted),
        lab_sheet(
            "edge",
            "progress",
            edge,
            LAB_PROGRESS_POST,
            ExpectedOwn::Refuted,
        ),
        lab_sheet("idle", "range", idle, LAB_RANGE_POST, ExpectedOwn::Proved),
        lab_sheet(
            "idle",
            "progress",
            idle,
            LAB_PROGRESS_POST,
            ExpectedOwn::Refuted,
        ),
    ]
}

/// Independent-contract sheet for the real product body
/// `QueuePolicy::admits` (read from
/// `crates/cognicode-core/src/application/change_tracking/scheduling.rs`
/// at run time by the tests; the contract below was written from
/// the admission policy, not derived from the implementation).
#[must_use]
pub fn real_body_sheet() -> FluxCaseSheet {
    FluxCaseSheet {
        id: "real/queuepolicy-admits/ci-admitted".to_string(),
        symbol: "QueuePolicy::admits".to_string(),
        body_variant: "product".to_string(),
        property: "ci_admitted_under_capacity".to_string(),
        body_source: "product:crates/cognicode-core/src/application/change_tracking/scheduling.rs::QueuePolicy::admits".to_string(),
        pre: "capacity >= 1 && agent_active + ci_active < capacity && class == 1".to_string(),
        post: "out == 1".to_string(),
        // Verbatim executed fixture signature (CGH-361 closure,
        // accepted under CGH-376 once the std extern specs are
        // resolved; see docs/verification/afv03-modular-refinement.md).
        flux_sig: "#[flux::opts(check_overflow = \"strict\")]\n#[flux::sig(fn(&QueuePolicy[@cap, @res], ConsumerClass[@class], usize[@agent_active], usize[@ci_active]) -> bool{v: v}\n    requires cap >= 1 && agent_active + ci_active < cap && class == 1)]"
            .to_string(),
        expected_own: ExpectedOwn::Proved,
        flux_status: "not_run".to_string(),
        flux_not_run_cause: NOT_RUN_CAUSE.to_string(),
        options: FluxOptions::laboratory(),
    }
}

/// AFV-09 inference sheets (CGH-367): three executed cases in
/// `fixtures/flux-parity/` (`inf-step-progress-missing-hyp`,
/// `inf-clamp-range-unbounded`, `inf-mod-advance-call`) where the
/// prepared Flux contract omits a refinement the inference
/// engine can name. These are deliberately *not* part of
/// [`all_sheets`]: that lane's denominator (seven comparable
/// cases, CGH-361 closure) stays unchanged, and the inference
/// cases are measured in their own matrix in
/// `docs/verification/afv09-inference.md`. Every sheet here is
/// expected to be refuted by the own engine *as stated* — the
/// inference value is the named missing hypothesis, never a
/// silent pass.
#[must_use]
pub fn inference_sheets() -> Vec<FluxCaseSheet> {
    let good =
        "pub fn step(used: i32, limit: i32) -> i32 { if used < limit { used + 1 } else { used } }";
    let clamp = "pub fn clamp_nonneg(x: i32) -> i32 { if x < 0 { 0 } else { x } }";
    vec![
        FluxCaseSheet {
            id: "inf/step-progress-missing-hyp".to_string(),
            symbol: "step".to_string(),
            body_variant: "good".to_string(),
            property: "progress".to_string(),
            body_source: good.to_string(),
            pre: "1 <= limit && limit <= 255".to_string(),
            post: LAB_PROGRESS_POST.to_string(),
            flux_sig: "#[flux::opts(check_overflow = \"strict\")]\n#[flux::sig(fn(i32[@u], i32[@l]) -> i32{v: ((u < l && v == u + 1) || (u == l && v == u))}\n    requires 1 <= l && l <= 255)]".to_string(),
            expected_own: ExpectedOwn::Refuted,
            flux_status: "not_run".to_string(),
            flux_not_run_cause: NOT_RUN_CAUSE.to_string(),
            options: FluxOptions::laboratory(),
        },
        FluxCaseSheet {
            id: "inf/clamp-range-unbounded".to_string(),
            symbol: "clamp_nonneg".to_string(),
            body_variant: "clamp".to_string(),
            property: "range".to_string(),
            body_source: clamp.to_string(),
            pre: "true".to_string(),
            post: "out >= 0 && out <= 10".to_string(),
            flux_sig: "#[flux::opts(check_overflow = \"strict\")]\n#[flux::sig(fn(i32[@x]) -> i32{v: v >= 0 && v <= 10})]".to_string(),
            expected_own: ExpectedOwn::Refuted,
            flux_status: "not_run".to_string(),
            flux_not_run_cause: NOT_RUN_CAUSE.to_string(),
            options: FluxOptions::laboratory(),
        },
        FluxCaseSheet {
            id: "inf/mod-advance-call".to_string(),
            symbol: "advance".to_string(),
            body_variant: "modular-call".to_string(),
            property: "call-progress".to_string(),
            body_source: "modular: advance(used, limit) = inc_bounded(used, limit) with result var r (see fixtures/flux-parity/inf-mod-advance-call/src/lib.rs)".to_string(),
            pre: "1 <= limit && limit <= 255".to_string(),
            post: "out == used + 1".to_string(),
            flux_sig: "#[flux::sig(fn(i32[@x], i32[@l]) -> i32{v: v == x + 1} requires x < l)] pub fn inc_bounded(x: i32, l: i32) -> i32; #[flux::sig(fn(i32[@u], i32[@l]) -> i32{v: v == u + 1} requires 1 <= l && l <= 255)] pub fn advance(used: i32, limit: i32) -> i32"
                .to_string(),
            expected_own: ExpectedOwn::Refuted,
            flux_status: "not_run".to_string(),
            flux_not_run_cause: NOT_RUN_CAUSE.to_string(),
            options: FluxOptions::laboratory(),
        },
    ]
}

/// Every prepared sheet: six laboratory + one real body.
#[must_use]
pub fn all_sheets() -> Vec<FluxCaseSheet> {
    let mut sheets = laboratory_sheets();
    sheets.push(real_body_sheet());
    sheets
}

/// Aggregate lane honesty: how many comparable cases exist, how
/// many Flux actually decided, and discrepancies among decided
/// comparable cases. With Flux absent every case is comparable
/// but undecided, so the discrepancy count is over zero decided
/// cases — reported as such, never as agreement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FluxLaneReport {
    pub comparable: usize,
    pub flux_decided: usize,
    pub flux_not_run: usize,
    pub discrepancies_among_decided: usize,
    pub status: &'static str,
}

/// The AFV-03 preparation report (zero executions in this
/// data-only view); executed verdicts are recorded in
/// `fixtures/flux-parity/evidence/` and the afv03 doc table.
#[must_use]
pub fn lane_report() -> FluxLaneReport {
    let sheets = all_sheets();
    FluxLaneReport {
        comparable: sheets.len(),
        flux_decided: 0,
        flux_not_run: sheets.len(),
        discrepancies_among_decided: 0,
        status: "not_run",
    }
}

/// What an authorized Flux run reported for one sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FluxVerdict {
    /// Flux accepted the refined contract.
    Accepted,
    /// Flux rejected it. Alone this proves nothing about the body.
    Rejected,
    /// `unknown`/timeout/tool failure (carries the tool's reason).
    Inconclusive(String),
    /// Flux was not run (absent binary, no authorization, ...).
    NotRun,
}

/// Independent native replay of a candidate violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WitnessReplay {
    /// Native execution at the witness really violates the post.
    ConfirmedViolation,
    /// Native execution at the witness satisfies the post (or no
    /// witness exists): the rejection is not a confirmed bug.
    NoViolation,
    /// Replay was not performed.
    NotReplayed,
}

/// Classification of a Flux rejection. Presupposing "rejection =
/// bug" is exactly what this type forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectionClass {
    /// Rejection without a confirmed independent witness: the
    /// property is not established either way (inference limits,
    /// unsupported constructs, timeouts all land here).
    NotEstablished,
    /// The specification itself is wrong/empty (infeasible
    /// precondition, mismatched signature): fix the sheet, not
    /// the body.
    SpecError,
    /// Native replay confirms a real violation at a witness.
    ConfirmedRefutation,
}

/// Classify one Flux rejection from its evidence.
///
/// Rules, in order: an infeasible specification is a spec error
/// regardless of replay; a confirmed native violation is a
/// confirmed refutation; everything else is not established.
/// `spec_feasible` comes from the own engine's vacuity query (or
/// an equivalent independent feasibility check), never from
/// trusting the sheet.
///
/// Note: this classifies rejections. For `Accepted` /
/// `Inconclusive` / `NotRun` use [`compare_verdicts`].
#[must_use]
pub fn classify_rejection(spec_feasible: bool, replay: WitnessReplay) -> RejectionClass {
    if !spec_feasible {
        RejectionClass::SpecError
    } else if replay == WitnessReplay::ConfirmedViolation {
        RejectionClass::ConfirmedRefutation
    } else {
        RejectionClass::NotEstablished
    }
}

/// Normalised agreement between this engine and one Flux verdict
/// on a comparable case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParityVerdict {
    /// Both proved (own `ProvedInModel`, Flux accepted).
    AgreeProved,
    /// Own refuted with a witness Flux also rejected, and native
    /// replay confirms the violation.
    AgreeRefutedConfirmed,
    /// Flux rejected but the rejection classifies as not
    /// established: no agreement claimed, no bug claimed.
    FluxRejectedNotEstablished,
    /// Flux rejected an infeasible/wrong specification.
    FluxRejectedSpecError,
    /// Flux rejected and native replay confirms a real violation
    /// while this engine had not refuted it (or no own verdict):
    /// a genuine finding to investigate, classified, not hidden.
    FluxRejectedConfirmedRefutation,
    /// Decided disagreement (own proved vs confirmed violation,
    /// or own refuted vs Flux accepted): a semantic discrepancy.
    Discrepancy,
    /// Flux did not decide (absent, inconclusive, tool error).
    FluxNotRun,
    /// This engine did not decide (open/vacuous/unsupported/
    /// failed) — except vacuity, which classifies a Flux
    /// rejection as a spec error in [`compare_verdicts`].
    OwnInconclusive,
}

/// Compare one sheet's own-engine state with its Flux verdict.
///
/// `own` is the AFV-01/modular logical state; `spec_feasible` is
/// the independent feasibility evidence; `replay` is the native
/// witness replay. Zero discrepancies are claimed only over
/// decided comparable cases: every `Agree*` arm requires both
/// sides decided, and inconclusive sides are named, not counted
/// as agreement.
#[must_use]
pub fn compare_verdicts(
    own: LogicalState,
    flux: &FluxVerdict,
    spec_feasible: bool,
    replay: WitnessReplay,
) -> ParityVerdict {
    match flux {
        FluxVerdict::NotRun | FluxVerdict::Inconclusive(_) => ParityVerdict::FluxNotRun,
        FluxVerdict::Accepted => match own {
            LogicalState::ProvedInModel => ParityVerdict::AgreeProved,
            LogicalState::RefutedInModel => ParityVerdict::Discrepancy,
            _ => ParityVerdict::OwnInconclusive,
        },
        FluxVerdict::Rejected => {
            // Own vacuity is independent feasibility evidence: an
            // empty precondition makes the sheet the spec error.
            let feasible = spec_feasible && own != LogicalState::Vacuous;
            match classify_rejection(feasible, replay) {
                RejectionClass::SpecError => ParityVerdict::FluxRejectedSpecError,
                RejectionClass::ConfirmedRefutation => match own {
                    LogicalState::ProvedInModel => ParityVerdict::Discrepancy,
                    LogicalState::RefutedInModel => ParityVerdict::AgreeRefutedConfirmed,
                    _ => ParityVerdict::FluxRejectedConfirmedRefutation,
                },
                RejectionClass::NotEstablished => ParityVerdict::FluxRejectedNotEstablished,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_has_six_lab_sheets_plus_one_real_body() {
        let sheets = all_sheets();
        assert_eq!(sheets.len(), 7);
        assert_eq!(laboratory_sheets().len(), 6);
        let report = lane_report();
        assert_eq!(report.comparable, 7);
        assert_eq!(report.flux_decided, 0);
        assert_eq!(report.flux_not_run, 7);
        assert_eq!(report.status, "not_run");
        for sheet in &sheets {
            assert_eq!(sheet.flux_status, "not_run", "{}", sheet.id);
            assert_eq!(sheet.options.check_overflow, "strict", "{}", sheet.id);
            assert!(sheet.options.std_extern_specs, "{}", sheet.id);
            assert!(!sheet.flux_not_run_cause.is_empty(), "{}", sheet.id);
            assert!(sheet.flux_sig.contains("check_overflow"), "{}", sheet.id);
        }
    }

    #[test]
    fn inference_sheets_expand_the_matrix_without_changing_the_denominator() {
        use super::super::contract::Contract;
        let sheets = inference_sheets();
        assert_eq!(sheets.len(), 3);
        // The CGH-361 denominator is untouched.
        assert_eq!(all_sheets().len(), 7);
        for sheet in &sheets {
            assert_eq!(
                Contract::parse(&sheet.pre, &sheet.post).map(|_| ()),
                Ok(()),
                "{} pre/post parse in the own DSL",
                sheet.id
            );
            assert_eq!(sheet.expected_own, ExpectedOwn::Refuted, "{}", sheet.id);
            assert_eq!(
                sheet.options.flux_version, "9f00f61 (2026-12-24)",
                "{}",
                sheet.id
            );
        }
        let ids: Vec<&str> = sheets.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "inf/step-progress-missing-hyp",
                "inf/clamp-range-unbounded",
                "inf/mod-advance-call"
            ]
        );
    }

    #[test]
    fn rejection_classification_never_presupposes_a_bug() {
        // Infeasible spec wins over any replay outcome.
        assert_eq!(
            classify_rejection(false, WitnessReplay::ConfirmedViolation),
            RejectionClass::SpecError
        );
        assert_eq!(
            classify_rejection(true, WitnessReplay::ConfirmedViolation),
            RejectionClass::ConfirmedRefutation
        );
        assert_eq!(
            classify_rejection(true, WitnessReplay::NoViolation),
            RejectionClass::NotEstablished
        );
        assert_eq!(
            classify_rejection(true, WitnessReplay::NotReplayed),
            RejectionClass::NotEstablished
        );
    }

    #[test]
    fn parity_comparison_decides_only_when_both_sides_decide() {
        use LogicalState::{Open, ProvedInModel, RefutedInModel, Vacuous};
        assert_eq!(
            compare_verdicts(
                ProvedInModel,
                &FluxVerdict::Accepted,
                true,
                WitnessReplay::NotReplayed
            ),
            ParityVerdict::AgreeProved
        );
        assert_eq!(
            compare_verdicts(
                RefutedInModel,
                &FluxVerdict::Accepted,
                true,
                WitnessReplay::ConfirmedViolation
            ),
            ParityVerdict::Discrepancy
        );
        assert_eq!(
            compare_verdicts(
                RefutedInModel,
                &FluxVerdict::Rejected,
                true,
                WitnessReplay::ConfirmedViolation
            ),
            ParityVerdict::AgreeRefutedConfirmed
        );
        assert_eq!(
            compare_verdicts(
                RefutedInModel,
                &FluxVerdict::Rejected,
                true,
                WitnessReplay::NotReplayed
            ),
            ParityVerdict::FluxRejectedNotEstablished
        );
        assert_eq!(
            compare_verdicts(
                ProvedInModel,
                &FluxVerdict::Rejected,
                true,
                WitnessReplay::ConfirmedViolation
            ),
            ParityVerdict::Discrepancy
        );
        // Own vacuity classifies the rejection as a spec error.
        assert_eq!(
            compare_verdicts(
                Vacuous,
                &FluxVerdict::Rejected,
                true,
                WitnessReplay::NotReplayed
            ),
            ParityVerdict::FluxRejectedSpecError
        );
        assert_eq!(
            compare_verdicts(
                Open,
                &FluxVerdict::Rejected,
                true,
                WitnessReplay::ConfirmedViolation
            ),
            ParityVerdict::FluxRejectedConfirmedRefutation
        );
        assert_eq!(
            compare_verdicts(
                ProvedInModel,
                &FluxVerdict::NotRun,
                true,
                WitnessReplay::NotReplayed
            ),
            ParityVerdict::FluxNotRun
        );
        assert_eq!(
            compare_verdicts(
                Open,
                &FluxVerdict::Accepted,
                true,
                WitnessReplay::NotReplayed
            ),
            ParityVerdict::OwnInconclusive
        );
    }
}
