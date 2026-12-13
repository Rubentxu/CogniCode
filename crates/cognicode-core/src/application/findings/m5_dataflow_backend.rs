//! M5 dataflow backend (M6, cycle e60).
//!
//! `DetectorBackend` (domain) implemented in the **application** layer on top
//! of [`ProgramAnalysisService::taint_flow`](crate::application::program_analysis::ProgramAnalysisService::taint_flow).
//! It owns the IR → engine translation and imports **no** second taint engine:
//! M5 stays the analysis authority, M6 only interprets the detector's intent.
//!
//! ## Mapping
//!
//! | IR | M5 request |
//! |----|-----------|
//! | `MATCH <subject>` | declared observation only — **never** a source |
//! | `FLOW <a> -> <b>` | `a` → source sites, `b` → sink sites |
//! | `EXCLUDE <x>` | `x` → untaint sites |
//!
//! `FLOW.source` is the single **authoritative** reachability source. Extra
//! `MATCH` subjects are observations; if one of them were allowed to seed a
//! traversal, an unrelated construct could be reported as having reached the
//! sink. (IR rule V11 also requires `FLOW.source` to be declared by a
//! `MATCH`.)
//!
//! Reachability is **not** recomputed here: whatever M5 returns is what M6
//! reports. An eliminated (sanitised) path cannot reappear.
//!
//! Capabilities: `{Dataflow, SemanticResolution, GraphQuery}` since CGH-259:
//! the backend now also joins resolved calls by contextual callee identity
//! (semantic resolution) across the call graph present in the input
//! (graph query), which is exactly what an `Interprocedural` IR requires.
//! Inputs without resolved calls keep the per-function intraprocedural path.
//!
//! Evidence ceiling: `B` (strong static evidence *within the declared model*:
//! intra-procedural, statement-level, not variable-precise sanitisation).
//!
//! Engine errors stay errors: `AnalyticsError → BackendError::Analysis →
//! ExecutionError::Backend`, never an empty outcome.

use std::collections::{BTreeMap, BTreeSet};

use super::taint_runner::TaintFlowRunner;
use crate::application::program_analysis::{TaintFlowRequest, TaintFlowStatement};
use crate::domain::findings::{
    AdmissionSource, AdmittedDetector, AnalysisCapability, AnalysisInput, BackendError,
    CausalObservation, CausalStepKind, DataflowCall, DataflowFunction, DataflowInput,
    DataflowStatement, DetectorBackend, DetectorDiagnostic, DetectorMatch, DetectorOutcome,
    EvidenceClass, EvidenceKind, FindingKind, GroundingRef, ProducedEvidence, SubjectPattern,
};
use crate::domain::plan::limits::PlanLimits;

/// Default limits for a dataflow run (bounded by design D5).
fn default_limits() -> PlanLimits {
    PlanLimits {
        time_ms: Some(30_000),
        cancellation: None,
        max_depth: None,
        max_hops: None,
        max_visited_nodes: Some(1_000_000),
        max_visited_edges: None,
        max_result_rows: Some(100_000),
        max_path_count: None,
        max_memory_bytes: Some(512 * 1024 * 1024),
    }
}

/// A `DetectorBackend` over the M5 forward-taint engine.
pub struct M5DataflowBackend<R> {
    runner: R,
    limits: PlanLimits,
}

impl<R: TaintFlowRunner> M5DataflowBackend<R> {
    /// Construct the backend over a runner (production: `ProgramAnalysisService`).
    pub fn new(runner: R) -> Self {
        Self {
            runner,
            limits: default_limits(),
        }
    }

    /// Construct with explicit limits.
    pub fn with_limits(runner: R, limits: PlanLimits) -> Self {
        Self { runner, limits }
    }

    /// Build the M5 request for one function.
    fn request_for(
        &self,
        function: &DataflowFunction,
        source_subjects: &[&SubjectPattern],
        sink_subject: &SubjectPattern,
        untaint_subjects: &[&SubjectPattern],
    ) -> TaintFlowRequest {
        let sources = site_ids(function, |s| s.has_any_subject(source_subjects));
        let sinks = site_ids(function, |s| s.subjects.contains(sink_subject));
        let untaints = site_ids(function, |s| s.has_any_subject(untaint_subjects));

        let dfg_digest = crate::domain::findings::digest::sha256_hex(
            serde_json::to_string(&function.statements)
                .unwrap_or_default()
                .as_bytes(),
        );

        TaintFlowRequest {
            function_id: function.id.clone(),
            dfg_digest,
            statements: function
                .statements
                .iter()
                .map(|s| TaintFlowStatement {
                    id: s.id as usize,
                    kind: "stmt".to_string(),
                    defs: s.defs.clone(),
                    uses: s.uses.clone(),
                })
                .collect(),
            sources,
            sinks,
            untaints,
        }
    }

    /// Interprocedural run (CGH-259): merge every function into one M5
    /// request, namespacing variables per expansion context and stitching
    /// resolved calls with bind/return statements. Callee identity is the
    /// full contextual `callee_id` — never a bare name — so homonyms cannot
    /// fuse. The merged request goes through the same runner and the same
    /// enforced budget as the intraprocedural path; any exhausted limit
    /// errors here as inconclusive, with no partial match published.
    fn run_interprocedural(
        &self,
        dataflow: &DataflowInput,
        flow_source: &SubjectPattern,
        flow_sink: &SubjectPattern,
        excludes: &[&SubjectPattern],
        produce: &FindingKind,
    ) -> Result<DetectorOutcome, BackendError> {
        let started = std::time::Instant::now();
        if let Some(token) = &self.limits.cancellation
            && token.is_cancelled()
        {
            return Err(BackendError::Analysis(
                "cancelled before interprocedural expansion; result inconclusive".into(),
            ));
        }

        let mut by_id: BTreeMap<&str, &DataflowFunction> = BTreeMap::new();
        let mut duplicate_function_ids: usize = 0;
        for f in &dataflow.functions {
            if by_id.contains_key(f.id.as_str()) {
                duplicate_function_ids += 1;
            } else {
                by_id.insert(f.id.as_str(), f);
            }
        }
        let mut builder = MergeBuilder {
            by_id,
            statements: Vec::new(),
            sources: Vec::new(),
            sinks: Vec::new(),
            untaints: Vec::new(),
            details: BTreeMap::new(),
            groundings: BTreeMap::new(),
            node_cap: self.limits.max_visited_nodes.unwrap_or(u64::MAX),
            unresolved_calls: 0,
            arity_mismatches: 0,
            overflow: false,
        };
        let mut stack: Vec<String> = Vec::new();
        for func in &dataflow.functions {
            let ctx = func.id.clone();
            builder.expand(func, &ctx, &mut stack, flow_source, flow_sink, excludes);
            if builder.overflow {
                break;
            }
        }
        if builder.overflow {
            return Err(BackendError::Analysis(format!(
                "interprocedural expansion exceeded the node budget ({}); \
                 result inconclusive",
                builder.node_cap
            )));
        }
        if let Some(max_ms) = self.limits.time_ms
            && started.elapsed().as_millis() as u64 >= max_ms
        {
            return Err(BackendError::Analysis(
                "time budget exhausted during interprocedural expansion; \
                 result inconclusive"
                    .into(),
            ));
        }

        let mut outcome = DetectorOutcome::empty();
        outcome.diagnostics.push(DetectorDiagnostic {
            code: "interprocedural_model_limits".to_string(),
            message: "flows follow resolved contextual calls present in the \
                          input with positional binding (args[i] -> \
                          params[i], returns[i] -> i-th call def); \
                          unresolved or recursive calls remain \
                          statement-level; callee_id carries no parameter \
                          signature (sufficient for Go, which has no \
                          overloading; overloaded callees are not \
                          distinguished); result variables are \
                          producer-declared names (the Go fixture convention \
                          is `ret`); absence of a path is not proof of \
                          absence"
                .into(),
        });
        if builder.arity_mismatches > 0 {
            outcome.diagnostics.push(DetectorDiagnostic {
                code: "call_arity_mismatch".to_string(),
                message: format!(
                    "{} call(s) have mismatched arg/param or return/def \
                     counts; only zipped positions bind and extra \
                     positions do not flow",
                    builder.arity_mismatches
                ),
            });
        }
        if duplicate_function_ids > 0 {
            outcome.diagnostics.push(DetectorDiagnostic {
                code: "duplicate_function_id".to_string(),
                message: format!(
                    "{} duplicate function id(s) in the input; the first \
                     declaration wins for callee lookup",
                    duplicate_function_ids
                ),
            });
        }
        if builder.unresolved_calls > 0 {
            outcome.diagnostics.push(DetectorDiagnostic {
                code: "unresolved_calls".to_string(),
                message: format!(
                    "{} call(s) resolve to no function body in the input and \
                     stay statement-level",
                    builder.unresolved_calls
                ),
            });
        }
        if builder.sources.is_empty() || builder.sinks.is_empty() {
            outcome.diagnostics.push(DetectorDiagnostic {
                code: "insufficient_sites".to_string(),
                message: format!(
                    "merged programme has {} source site(s) and {} sink site(s); skipping",
                    builder.sources.len(),
                    builder.sinks.len()
                ),
            });
            return Ok(outcome);
        }

        let dfg_digest = crate::domain::findings::digest::sha256_hex(
            format!(
                "{:?}",
                builder
                    .statements
                    .iter()
                    .map(|s| (s.id, &s.defs, &s.uses))
                    .collect::<Vec<_>>()
            )
            .as_bytes(),
        );
        let request = TaintFlowRequest {
            function_id: format!("interprocedural({} functions)", dataflow.functions.len()),
            dfg_digest,
            statements: builder.statements,
            sources: builder.sources.clone(),
            sinks: builder.sinks.clone(),
            untaints: builder.untaints.clone(),
        };
        // M5 is the authority on reachability — and on the budget: engine
        // limit errors stay errors, never a partial path set.
        let result = self
            .runner
            .taint_flow(&request, &self.limits)
            .map_err(|e| BackendError::Analysis(format!("taint_flow: {e}")))?;

        for path in &result.paths {
            let ids: Vec<usize> = std::iter::once(path.source)
                .chain(path.intermediates.iter().copied())
                .chain(std::iter::once(path.sink))
                .collect();
            let start = outcome.produced_evidence.len();
            let last = ids.len().saturating_sub(1);
            let mut causal = Vec::with_capacity(ids.len());
            let mut chain: Vec<String> = Vec::new();
            for (i, id) in ids.iter().enumerate() {
                let detail = builder
                    .details
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| format!("statement {id}"));
                if let Some(rest) = detail.strip_prefix("call ") {
                    let callee = rest.split(" @").next().unwrap_or(rest).to_string();
                    if chain.last().map(|c| c.as_str()) != Some(callee.as_str()) {
                        chain.push(callee);
                    }
                }
                let grounding = builder.groundings.get(id).copied().flatten();
                outcome.produced_evidence.push(ProducedEvidence {
                    kind: EvidenceKind::DataflowPath,
                    detail: detail.clone(),
                    subject: grounding.and_then(|g| g.entity),
                    grounding,
                });
                let kind = if i == 0 {
                    CausalStepKind::Source
                } else if i == last {
                    CausalStepKind::Sink
                } else {
                    CausalStepKind::Flow
                };
                causal.push(CausalObservation {
                    kind,
                    detail,
                    subject: grounding.and_then(|g| g.entity),
                    evidence: Some(start + i),
                });
            }
            let via = if chain.is_empty() {
                "the analysed functions".to_string()
            } else {
                chain.join(" -> ")
            };
            outcome.matches.push(DetectorMatch {
                kind: produce.clone(),
                message: format!(
                    "possible flow: {flow_source} reached {flow_sink} via {via} \
                     ({} hop path); possible flow under the analyser model, \
                     not a demonstrated exploitable vulnerability",
                    path.intermediates.len() + 1
                ),
                evidence: (start..start + ids.len()).collect(),
                causal,
            });
        }

        Ok(outcome)
    }
}

/// Ids of statements matching `pred`, in id order.
fn site_ids(function: &DataflowFunction, pred: impl Fn(&DataflowStatement) -> bool) -> Vec<usize> {
    let mut ids: Vec<usize> = function
        .statements
        .iter()
        .filter(|s| pred(s))
        .map(|s| s.id as usize)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Render a statement id as `subject @ path:line` (or `statement N`).
fn render(by_id: &BTreeMap<u64, &DataflowStatement>, id: u64) -> String {
    match by_id.get(&id) {
        Some(s) => {
            let subject = s
                .subjects
                .iter()
                .next()
                .map(|x| x.to_string())
                .unwrap_or_else(|| "stmt".to_string());
            format!("{} @ {}:{}", subject, s.location.path, s.location.line)
        }
        None => format!("statement {id}"),
    }
}

/// Variable names in `ctx` (one expansion context) — the namespace that
/// keeps same-named variables of different functions apart (CGH-259).
fn prefixed(vars: &[String], ctx: &str) -> Vec<String> {
    vars.iter().map(|v| format!("{ctx}#{v}")).collect()
}

fn render_ctx(func: &DataflowFunction, stmt: &DataflowStatement) -> String {
    let subject = stmt
        .subjects
        .iter()
        .next()
        .map(|x| x.to_string())
        .unwrap_or_else(|| "stmt".to_string());
    format!(
        "{} @ {}:{} [{}]",
        subject, stmt.location.path, stmt.location.line, func.id
    )
}

/// Merged-request builder for interprocedural runs (CGH-259).
struct MergeBuilder<'a> {
    by_id: BTreeMap<&'a str, &'a DataflowFunction>,
    statements: Vec<TaintFlowStatement>,
    sources: Vec<usize>,
    sinks: Vec<usize>,
    untaints: Vec<usize>,
    details: BTreeMap<usize, String>,
    groundings: BTreeMap<usize, Option<GroundingRef>>,
    node_cap: u64,
    unresolved_calls: usize,
    arity_mismatches: usize,
    overflow: bool,
}

impl<'a> MergeBuilder<'a> {
    fn emit(
        &mut self,
        kind: &str,
        defs: Vec<String>,
        uses: Vec<String>,
        detail: String,
        grounding: Option<GroundingRef>,
    ) -> usize {
        let id = self.statements.len();
        self.statements.push(TaintFlowStatement {
            id,
            kind: kind.to_string(),
            defs,
            uses,
        });
        self.details.insert(id, detail);
        self.groundings.insert(id, grounding);
        if self.statements.len() as u64 > self.node_cap {
            self.overflow = true;
        }
        id
    }

    /// Emit `func` under context `ctx`, expanding resolved calls whose
    /// callee is present and not already on the expansion stack. An expanded
    /// call site keeps only its defs in the caller context; taint enters the
    /// callee through a bind statement (args -> params) and leaves through a
    /// return statement (returns -> call-site defs).
    fn expand(
        &mut self,
        func: &'a DataflowFunction,
        ctx: &str,
        stack: &mut Vec<String>,
        flow_source: &SubjectPattern,
        flow_sink: &SubjectPattern,
        excludes: &[&SubjectPattern],
    ) {
        if self.overflow {
            return;
        }
        stack.push(func.id.clone());
        let call_by_stmt: BTreeMap<u64, &'a DataflowCall> =
            func.calls.iter().map(|c| (c.statement_id, c)).collect();
        let mut pending: Vec<(
            &'a DataflowStatement,
            &'a DataflowCall,
            &'a DataflowFunction,
        )> = Vec::new();
        for stmt in &func.statements {
            let call = call_by_stmt.get(&stmt.id).copied();
            let callee = call
                .and_then(|c| self.by_id.get(c.callee_id.as_str()).copied())
                .filter(|cal| !stack.contains(&cal.id));
            if let Some(c) = call
                && callee.is_none()
                && !self.by_id.contains_key(c.callee_id.as_str())
            {
                self.unresolved_calls += 1;
            }
            let (defs, uses) = match callee {
                Some(cal) => {
                    pending.push((stmt, call.expect("call present"), cal));
                    (prefixed(&stmt.defs, ctx), Vec::new())
                }
                None => (prefixed(&stmt.defs, ctx), prefixed(&stmt.uses, ctx)),
            };
            let gid = self.emit("stmt", defs, uses, render_ctx(func, stmt), stmt.grounding);
            if stmt.subjects.contains(flow_source) {
                self.sources.push(gid);
            }
            if stmt.subjects.contains(flow_sink) {
                self.sinks.push(gid);
            }
            if stmt.has_any_subject(excludes) {
                self.untaints.push(gid);
            }
            if self.overflow {
                break;
            }
        }
        for (stmt, call, callee) in pending {
            if self.overflow {
                break;
            }
            let callee_ctx = format!("{ctx}>{} @{}", callee.id, stmt.id);
            // Positional binding (CGH-259 r2): one bind per zipped
            // position, never an all-args to all-params union.
            if call.args.len() != callee.params.len() {
                self.arity_mismatches += 1;
            }
            for (i, (arg, param)) in call.args.iter().zip(callee.params.iter()).enumerate() {
                self.emit(
                    "call-bind",
                    prefixed(std::slice::from_ref(param), &callee_ctx),
                    prefixed(arg, ctx),
                    format!(
                        "call {} @ {}:{} -> param {} ({}) of {}",
                        call.callee_id, stmt.location.path, stmt.location.line, i, param, callee.id
                    ),
                    stmt.grounding,
                );
                if self.overflow {
                    break;
                }
            }
            self.expand(callee, &callee_ctx, stack, flow_source, flow_sink, excludes);
            if !callee.returns.is_empty() && !stmt.defs.is_empty() {
                if callee.returns.len() != stmt.defs.len() {
                    self.arity_mismatches += 1;
                }
                for (ret, def) in callee.returns.iter().zip(stmt.defs.iter()) {
                    self.emit(
                        "call-return",
                        prefixed(std::slice::from_ref(def), ctx),
                        prefixed(std::slice::from_ref(ret), &callee_ctx),
                        format!(
                            "return from {} -> {} @ {}:{}",
                            callee.id, call.callee_id, stmt.location.path, stmt.location.line
                        ),
                        stmt.grounding,
                    );
                    if self.overflow {
                        break;
                    }
                }
            }
        }
        stack.pop();
    }
}

impl<R: TaintFlowRunner> DetectorBackend for M5DataflowBackend<R> {
    fn name(&self) -> &'static str {
        "m5_dataflow"
    }

    fn capabilities(&self) -> BTreeSet<AnalysisCapability> {
        // CGH-259: besides dataflow, the backend joins resolved calls by
        // contextual identity over the call graph in the input — the exact
        // obligations of an `Interprocedural` IR.
        [
            AnalysisCapability::Dataflow,
            AnalysisCapability::SemanticResolution,
            AnalysisCapability::GraphQuery,
        ]
        .into_iter()
        .collect()
    }

    fn evidence_ceiling(&self) -> EvidenceClass {
        EvidenceClass::B
    }

    fn run(
        &self,
        admitted: &AdmittedDetector,
        input: &AnalysisInput,
    ) -> Result<DetectorOutcome, BackendError> {
        let dataflow = input
            .dataflow
            .as_ref()
            .ok_or(BackendError::MissingInput("dataflow"))?;

        let mut flows: Vec<(&SubjectPattern, &SubjectPattern)> = Vec::new();
        let mut excludes: Vec<&SubjectPattern> = Vec::new();
        let mut produce = None;
        for step in &admitted.definition.steps {
            match step {
                crate::domain::findings::DetectorStep::Match { .. } => {}
                crate::domain::findings::DetectorStep::Flow { source, sink, .. } => {
                    flows.push((source, sink))
                }
                crate::domain::findings::DetectorStep::Exclude { path_contains } => {
                    excludes.push(path_contains)
                }
                crate::domain::findings::DetectorStep::Produce { kind } => produce = Some(kind),
                crate::domain::findings::DetectorStep::Verify { .. } => {}
            }
        }

        let produce =
            produce.ok_or_else(|| BackendError::Internal("detector has no PRODUCE step".into()))?;
        let (flow_source, flow_sink) = match flows.as_slice() {
            [] => {
                return Ok(DetectorOutcome {
                    produced_evidence: vec![],
                    matches: vec![],
                    diagnostics: vec![DetectorDiagnostic {
                        code: "no_flow_steps".to_string(),
                        message: "detector declares no FLOW step; nothing to analyse".to_string(),
                    }],
                });
            }
            [single] => *single,
            many => {
                return Err(BackendError::UnsupportedIr(format!(
                    "detector declares {} FLOW steps; multi-FLOW semantics are not defined yet",
                    many.len()
                )));
            }
        };

        // FLOW.source is the single authoritative reachability source.
        // MATCH subjects are declared observations and must never seed a
        // traversal: doing so could report an unrelated construct as having
        // reached the sink.
        let source_subjects: Vec<&SubjectPattern> = vec![flow_source];

        // CGH-259: when the producer resolved calls, publish flows that
        // cross function boundaries through one merged M5 request.
        if dataflow.functions.iter().any(|f| !f.calls.is_empty()) {
            return self.run_interprocedural(dataflow, flow_source, flow_sink, &excludes, produce);
        }

        let mut outcome = DetectorOutcome::empty();
        for function in &dataflow.functions {
            let request = self.request_for(function, &source_subjects, flow_sink, &excludes);
            if request.sources.is_empty() || request.sinks.is_empty() {
                outcome.diagnostics.push(DetectorDiagnostic {
                    code: "insufficient_sites".to_string(),
                    message: format!(
                        "function `{}` has {} source site(s) and {} sink site(s); skipping",
                        function.id,
                        request.sources.len(),
                        request.sinks.len()
                    ),
                });
                continue;
            }

            // M5 is the authority on reachability: engine errors stay errors.
            let result = self
                .runner
                .taint_flow(&request, &self.limits)
                .map_err(|e| BackendError::Analysis(format!("taint_flow: {e}")))?;

            let by_id: BTreeMap<u64, &DataflowStatement> =
                function.statements.iter().map(|s| (s.id, s)).collect();

            for path in &result.paths {
                // One evidence atom per statement on the witness, each carrying
                // the canonical fact the *statement* was projected from, if the
                // pipeline recorded one.
                //
                // This is deliberately conservative: a statement synthesised
                // from several observations has no single canonical fact, so it
                // stays ungrounded. The path is still found and still explained
                // — it simply cannot open the gate.
                let ids: Vec<u64> = std::iter::once(path.source as u64)
                    .chain(path.intermediates.iter().map(|m| *m as u64))
                    .chain(std::iter::once(path.sink as u64))
                    .collect();
                let start = outcome.produced_evidence.len();
                let last = ids.len().saturating_sub(1);

                let mut causal = Vec::with_capacity(ids.len());
                for (i, id) in ids.iter().enumerate() {
                    let grounding = by_id.get(id).and_then(|s| s.grounding);
                    outcome.produced_evidence.push(ProducedEvidence {
                        kind: EvidenceKind::DataflowPath,
                        detail: render(&by_id, *id),
                        subject: grounding.and_then(|g| g.entity),
                        grounding,
                    });

                    let kind = if i == 0 {
                        CausalStepKind::Source
                    } else if i == last {
                        CausalStepKind::Sink
                    } else {
                        CausalStepKind::Flow
                    };
                    causal.push(CausalObservation {
                        kind,
                        detail: render(&by_id, *id),
                        subject: grounding.and_then(|g| g.entity),
                        evidence: Some(start + i),
                    });
                }

                outcome.matches.push(DetectorMatch {
                    kind: produce.clone(),
                    message: format!(
                        "{} reached {} in `{}` ({} hop path)",
                        flow_source,
                        flow_sink,
                        function.id,
                        path.intermediates.len() + 1
                    ),
                    evidence: (start..start + ids.len()).collect(),
                    causal,
                });
            }
        }

        Ok(outcome)
    }
}

/// Marker used by tests / callers that only need the default source.
pub fn default_admission_source() -> AdmissionSource {
    AdmissionSource::HumanCurated
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::program_analysis::{
        ProgramAnalysisService, TaintFlowPath, TaintFlowRequest, TaintFlowResult,
    };
    use crate::domain::analytics::descriptor::AnalyticsError;
    use crate::domain::findings::admission::{AdmissionSource, DetectorAdmission, ExecutionPermit};
    use crate::domain::findings::detector_ir::{
        DetectorFindingPolicy, DetectorId, DetectorIr, DetectorStep, FindingKind,
    };
    use crate::domain::findings::{
        DataflowFunction, DataflowInput, DataflowLocation, DataflowStatement, DetectorAuthority,
    };
    use std::sync::Mutex;

    /// Counting spy: records every request it receives.
    struct CountingRunner {
        calls: Mutex<Vec<TaintFlowRequest>>,
    }

    impl CountingRunner {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }
        fn call_count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
        fn last_request(&self) -> TaintFlowRequest {
            self.calls.lock().unwrap().last().cloned().expect("no call")
        }
    }

    impl TaintFlowRunner for CountingRunner {
        fn taint_flow(
            &self,
            request: &TaintFlowRequest,
            _limits: &PlanLimits,
        ) -> Result<TaintFlowResult, AnalyticsError> {
            self.calls.lock().unwrap().push(request.clone());
            // Fixed answer: source -> mid -> sink.
            Ok(TaintFlowResult {
                paths: vec![TaintFlowPath {
                    source: 1,
                    sink: 3,
                    intermediates: vec![2],
                }],
                tainted_statements: vec![1, 2, 3],
                untaint_statements: vec![],
            })
        }
    }

    fn stmt(
        id: u64,
        subjects: &[&str],
        line: u32,
        defs: &[&str],
        uses: &[&str],
    ) -> DataflowStatement {
        DataflowStatement {
            id,
            defs: defs.iter().map(|v| v.to_string()).collect(),
            uses: uses.iter().map(|v| v.to_string()).collect(),
            subjects: subjects
                .iter()
                .map(|s| SubjectPattern::new(*s).unwrap())
                .collect(),
            location: DataflowLocation {
                path: "src/handler.rs".to_string(),
                line,
            },
            grounding: None,
        }
    }

    /// A real def/use chain: `a = input(); b = f(a); sink(b)`.
    fn chained_statements() -> Vec<DataflowStatement> {
        vec![
            stmt(1, &["security.user_input"], 10, &["a"], &[]),
            stmt(2, &[], 11, &["b"], &["a"]),
            stmt(3, &["security.sql_execution"], 12, &[], &["b"]),
        ]
    }

    fn ir() -> DetectorIr {
        DetectorIr {
            id: DetectorId::new("security.sql_injection").unwrap(),
            name: "sql injection".to_string(),
            policy: DetectorFindingPolicy::default(),
            requires: [AnalysisCapability::Dataflow].into_iter().collect(),
            authority: DetectorAuthority::Candidate,
            steps: vec![
                DetectorStep::Match {
                    subject: SubjectPattern::new("security.user_input").unwrap(),
                },
                DetectorStep::Flow {
                    source: SubjectPattern::new("security.user_input").unwrap(),
                    sink: SubjectPattern::new("security.sql_execution").unwrap(),
                    max_hops: None,
                },
                DetectorStep::Exclude {
                    path_contains: SubjectPattern::new("security.sanitizer").unwrap(),
                },
                DetectorStep::Produce {
                    kind: FindingKind::new("security.sql_injection").unwrap(),
                },
            ],
        }
    }

    fn permit() -> ExecutionPermit {
        DetectorAdmission::admit(ir(), "1.0.0", AdmissionSource::HumanCurated).unwrap()
    }

    fn input_with(statements: Vec<DataflowStatement>) -> AnalysisInput {
        AnalysisInput {
            scope: None,
            ast: None,
            graph: None,
            dataflow: Some(DataflowInput {
                functions: vec![DataflowFunction {
                    params: Vec::new(),
                    returns: Vec::new(),
                    calls: Vec::new(),
                    id: "handler".to_string(),
                    statements,
                }],
            }),
        }
    }

    #[test]
    fn capabilities_cover_the_interprocedural_obligations() {
        // Migration (CGH-259): the backend now joins resolved calls by
        // contextual identity over the call graph, i.e. it offers exactly
        // what an `Interprocedural` IR requires; previously Dataflow only.
        let backend = M5DataflowBackend::new(CountingRunner::new());
        assert_eq!(backend.name(), "m5_dataflow");
        assert_eq!(
            backend.capabilities(),
            [
                AnalysisCapability::Dataflow,
                AnalysisCapability::SemanticResolution,
                AnalysisCapability::GraphQuery,
            ]
            .into_iter()
            .collect()
        );
        assert_eq!(backend.evidence_ceiling(), EvidenceClass::B);
    }

    #[test]
    fn calls_the_m5_engine_once_with_the_expected_sites() {
        let backend = M5DataflowBackend::new(CountingRunner::new());
        let statements = chained_statements();
        let outcome = backend
            .run(permit().admitted(), &input_with(statements))
            .unwrap();

        assert_eq!(backend.runner.call_count(), 1, "M5 must be invoked");
        let request = backend.runner.last_request();
        assert_eq!(request.function_id, "handler");
        assert_eq!(request.sources, vec![1], "MATCH/FLOW source = statement 1");
        assert_eq!(request.sinks, vec![3], "FLOW sink = statement 3");
        assert!(request.untaints.is_empty());
        assert_eq!(request.statements.len(), 3);
        assert!(!request.dfg_digest.is_empty());

        assert_eq!(outcome.matches.len(), 1);
        assert_eq!(
            outcome.produced_evidence[0].kind,
            EvidenceKind::DataflowPath
        );
    }

    #[test]
    fn maps_untaints_to_excluded_subjects() {
        let backend = M5DataflowBackend::new(CountingRunner::new());
        let statements = vec![
            stmt(1, &["security.user_input"], 10, &["a"], &[]),
            stmt(2, &["security.sanitizer"], 11, &["b"], &["a"]),
            stmt(3, &["security.sql_execution"], 12, &[], &["b"]),
        ];
        backend
            .run(permit().admitted(), &input_with(statements))
            .unwrap();
        assert_eq!(backend.runner.last_request().untaints, vec![2]);
    }

    #[test]
    fn builds_source_flow_sink_causal_chain() {
        let backend = M5DataflowBackend::new(CountingRunner::new());
        let statements = chained_statements();
        let outcome = backend
            .run(permit().admitted(), &input_with(statements))
            .unwrap();
        let kinds: Vec<CausalStepKind> = outcome.matches[0].causal.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![
                CausalStepKind::Source,
                CausalStepKind::Flow,
                CausalStepKind::Sink
            ]
        );
        // Each step is backed by its own atom: a statement's evidence must be
        // attributable to that statement, not to one blob for the whole path.
        let step_evidence: Vec<usize> = outcome.matches[0]
            .causal
            .iter()
            .map(|c| c.evidence.expect("every step is attributed"))
            .collect();
        assert_eq!(step_evidence, vec![0, 1, 2]);
        assert_eq!(outcome.matches[0].evidence, vec![0, 1, 2]);
        let details: Vec<&str> = outcome
            .produced_evidence
            .iter()
            .map(|e| e.detail.as_str())
            .collect();
        assert!(details[0].contains("security.user_input"), "{details:?}");
        assert!(details[2].contains("security.sql_execution"), "{details:?}");
    }

    #[test]
    fn engine_errors_stay_errors() {
        struct FailingRunner;
        impl TaintFlowRunner for FailingRunner {
            fn taint_flow(
                &self,
                _request: &TaintFlowRequest,
                _limits: &PlanLimits,
            ) -> Result<TaintFlowResult, AnalyticsError> {
                Err(AnalyticsError::Internal("engine exploded".to_string()))
            }
        }
        let backend = M5DataflowBackend::new(FailingRunner);
        let statements = vec![
            stmt(1, &["security.user_input"], 10, &["a"], &[]),
            stmt(3, &["security.sql_execution"], 12, &[], &["a"]),
        ];
        let err = backend
            .run(permit().admitted(), &input_with(statements))
            .unwrap_err();
        assert!(
            matches!(err, BackendError::Analysis(_)),
            "an engine error must not degrade into an empty outcome, got {err:?}"
        );
    }

    #[test]
    fn missing_dataflow_input_fails_loud() {
        let backend = M5DataflowBackend::new(CountingRunner::new());
        let err = backend
            .run(
                permit().admitted(),
                &AnalysisInput {
                    scope: None,
                    ast: None,
                    graph: None,
                    dataflow: None,
                },
            )
            .unwrap_err();
        assert_eq!(err, BackendError::MissingInput("dataflow"));
    }

    #[test]
    fn multiple_flow_steps_fail_loud() {
        let mut ir = ir();
        ir.steps.insert(
            2,
            DetectorStep::Flow {
                source: SubjectPattern::new("security.user_input").unwrap(),
                sink: SubjectPattern::new("security.user_input").unwrap(),
                max_hops: None,
            },
        );
        let permit = DetectorAdmission::admit(ir, "1.0.0", AdmissionSource::HumanCurated).unwrap();
        let backend = M5DataflowBackend::new(CountingRunner::new());
        let statements = vec![
            stmt(1, &["security.user_input"], 10, &["a"], &[]),
            stmt(3, &["security.sql_execution"], 12, &[], &["a"]),
        ];
        let err = backend
            .run(permit.admitted(), &input_with(statements))
            .unwrap_err();
        assert!(matches!(err, BackendError::UnsupportedIr(_)));
    }

    #[test]
    fn real_program_analysis_service_is_used_end_to_end() {
        // Composition check with the real M5 service (no spy).
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let statements = chained_statements();
        let outcome = backend
            .run(permit().admitted(), &input_with(statements))
            .unwrap();
        assert_eq!(outcome.matches.len(), 1);
        // Source statement, the statement that flows through, and the sink.
        let details: Vec<&str> = outcome
            .produced_evidence
            .iter()
            .map(|e| e.detail.as_str())
            .collect();
        assert!(details[0].contains("security.user_input"), "{details:?}");
        assert!(
            details.last().unwrap().contains("security.sql_execution"),
            "{details:?}"
        );
    }
    #[test]
    fn unrelated_match_subject_cannot_seed_a_traversal() {
        // MATCH security.cookie is an *observation*; only FLOW.source
        // (security.user_input) may seed the traversal. Here the cookie chain
        // reaches the sink but no user_input site does, so nothing is found.
        let mut ir = ir();
        ir.steps.insert(
            1,
            DetectorStep::Match {
                subject: SubjectPattern::new("security.cookie").unwrap(),
            },
        );
        let permit = DetectorAdmission::admit(ir, "1.0.0", AdmissionSource::HumanCurated).unwrap();

        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let statements = vec![
            stmt(1, &["security.cookie"], 10, &["c"], &[]),
            stmt(2, &[], 11, &["d"], &["c"]),
            stmt(3, &["security.sql_execution"], 12, &[], &["d"]),
            stmt(5, &["security.user_input"], 20, &["u"], &[]),
        ];
        let outcome = backend
            .run(permit.admitted(), &input_with(statements))
            .unwrap();

        assert!(
            outcome.matches.is_empty(),
            "an unrelated MATCH subject must not be reported as reaching the sink"
        );
    }

    #[test]
    fn request_sources_are_only_the_flow_source() {
        let mut ir = ir();
        ir.steps.insert(
            1,
            DetectorStep::Match {
                subject: SubjectPattern::new("security.cookie").unwrap(),
            },
        );
        let permit = DetectorAdmission::admit(ir, "1.0.0", AdmissionSource::HumanCurated).unwrap();
        let backend = M5DataflowBackend::new(CountingRunner::new());
        let statements = vec![
            stmt(1, &["security.cookie"], 10, &["c"], &[]),
            stmt(5, &["security.user_input"], 20, &["u"], &[]),
            stmt(3, &["security.sql_execution"], 12, &[], &["u"]),
        ];
        backend
            .run(permit.admitted(), &input_with(statements))
            .unwrap();
        assert_eq!(
            backend.runner.last_request().sources,
            vec![5],
            "only the FLOW source (statement 5) may seed the traversal"
        );
    }

    fn tight_limits() -> PlanLimits {
        PlanLimits {
            max_path_count: Some(1),
            ..default_limits()
        }
    }

    /// Two sinks reachable from one source ⇒ two paths.
    fn two_path_statements() -> Vec<DataflowStatement> {
        vec![
            stmt(1, &["security.user_input"], 10, &["a"], &[]),
            stmt(2, &[], 11, &["b"], &["a"]),
            stmt(3, &["security.sql_execution"], 12, &[], &["b"]),
            stmt(4, &["security.sql_execution"], 13, &[], &["b"]),
        ]
    }

    #[test]
    fn exceeding_the_path_budget_is_an_error_not_a_truncation() {
        let backend = M5DataflowBackend::with_limits(ProgramAnalysisService::new(), tight_limits());
        let err = backend
            .run(permit().admitted(), &input_with(two_path_statements()))
            .unwrap_err();
        assert!(
            matches!(err, BackendError::Analysis(_)),
            "an exceeded limit must surface as an analysis error, got {err:?}"
        );
    }

    #[test]
    fn exceeding_the_node_budget_is_an_error() {
        let mut limits = default_limits();
        limits.max_visited_nodes = Some(0);
        let backend = M5DataflowBackend::with_limits(ProgramAnalysisService::new(), limits);
        let err = backend
            .run(permit().admitted(), &input_with(chained_statements()))
            .unwrap_err();
        assert!(matches!(err, BackendError::Analysis(_)));
    }

    #[test]
    fn within_budget_two_paths_are_reported() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let outcome = backend
            .run(permit().admitted(), &input_with(two_path_statements()))
            .unwrap();
        assert_eq!(outcome.matches.len(), 2);
    }

    fn interprocedural_input() -> AnalysisInput {
        use crate::domain::findings::DataflowCall;
        AnalysisInput {
            scope: None,
            ast: None,
            graph: None,
            dataflow: Some(DataflowInput {
                functions: vec![
                    DataflowFunction {
                        id: "example.com/app.Handler".to_string(),
                        params: vec![],
                        returns: vec![],
                        calls: vec![DataflowCall {
                            statement_id: 2,
                            callee_id: "example.com/app.Run".to_string(),
                            args: vec![vec!["a".to_string()]],
                        }],
                        statements: vec![
                            stmt(1, &["security.user_input"], 10, &["a"], &[]),
                            stmt(2, &[], 11, &["b"], &["a"]),
                        ],
                    },
                    DataflowFunction {
                        id: "example.com/app.Run".to_string(),
                        params: vec!["p".to_string()],
                        returns: vec![],
                        calls: vec![],
                        statements: vec![stmt(1, &["security.sql_execution"], 20, &[], &["p"])],
                    },
                ],
            }),
        }
    }

    #[test]
    fn interprocedural_flow_is_published_as_possible_flow() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let outcome = backend
            .run(permit().admitted(), &interprocedural_input())
            .unwrap();
        assert_eq!(outcome.matches.len(), 1, "{outcome:?}");
        assert!(
            outcome.matches[0].message.contains("possible flow"),
            "{}",
            outcome.matches[0].message
        );
        assert!(
            outcome.matches[0].message.contains("example.com/app.Run"),
            "{}",
            outcome.matches[0].message
        );
    }

    /// Positional semantics (CGH-259 r2): `args[i]` binds only to
    /// `params[i]`, and `returns[i]` binds only to the i-th call-site def.
    /// A taint on arg2 / returns[1] must never reach the sink reading
    /// param1 / the first def.
    fn positional_input(args: Vec<Vec<String>>) -> AnalysisInput {
        use crate::domain::findings::DataflowCall;
        AnalysisInput {
            scope: None,
            ast: None,
            graph: None,
            dataflow: Some(DataflowInput {
                functions: vec![
                    DataflowFunction {
                        id: "example.com/app.Handler".to_string(),
                        params: vec![],
                        returns: vec![],
                        calls: vec![DataflowCall {
                            statement_id: 2,
                            callee_id: "example.com/app.Run".to_string(),
                            args,
                        }],
                        statements: vec![
                            stmt(1, &["security.user_input"], 10, &["tainted"], &[]),
                            stmt(2, &[], 11, &[], &["tainted", "clean"]),
                        ],
                    },
                    DataflowFunction {
                        id: "example.com/app.Run".to_string(),
                        params: vec!["p1".to_string(), "p2".to_string()],
                        returns: vec![],
                        calls: vec![],
                        statements: vec![stmt(1, &["security.sql_execution"], 20, &[], &["p1"])],
                    },
                ],
            }),
        }
    }

    #[test]
    fn positional_arg2_taint_does_not_reach_param1_sink() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let input = positional_input(vec![vec!["clean".to_string()], vec!["tainted".to_string()]]);
        let outcome = backend.run(permit().admitted(), &input).unwrap();
        assert_eq!(
            outcome.matches.len(),
            0,
            "arg2 taint must not bind to param1: {outcome:?}"
        );
    }

    #[test]
    fn positional_arg1_taint_reaches_param1_sink() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let input = positional_input(vec![vec!["tainted".to_string()], vec!["clean".to_string()]]);
        let outcome = backend.run(permit().admitted(), &input).unwrap();
        assert_eq!(outcome.matches.len(), 1, "{outcome:?}");
    }

    fn return_positional_input(sink_var: &str) -> AnalysisInput {
        use crate::domain::findings::DataflowCall;
        AnalysisInput {
            scope: None,
            ast: None,
            graph: None,
            dataflow: Some(DataflowInput {
                functions: vec![
                    DataflowFunction {
                        id: "example.com/app.Handler".to_string(),
                        params: vec![],
                        returns: vec![],
                        calls: vec![
                            DataflowCall {
                                statement_id: 2,
                                callee_id: "example.com/app.Run".to_string(),
                                args: vec![vec!["a".to_string()]],
                            },
                            DataflowCall {
                                statement_id: 3,
                                callee_id: "example.com/app.SinkFn".to_string(),
                                args: vec![vec![sink_var.to_string()]],
                            },
                        ],
                        statements: vec![
                            stmt(1, &["security.user_input"], 10, &["a"], &[]),
                            stmt(2, &[], 11, &["x", "y"], &["a"]),
                            stmt(3, &[], 12, &[], &[sink_var]),
                        ],
                    },
                    DataflowFunction {
                        id: "example.com/app.Run".to_string(),
                        params: vec!["p".to_string()],
                        returns: vec!["r0".to_string(), "r1".to_string()],
                        calls: vec![],
                        statements: vec![
                            stmt(1, &[], 20, &["r0"], &[]),
                            stmt(2, &[], 21, &["r1"], &["p"]),
                        ],
                    },
                    DataflowFunction {
                        id: "example.com/app.SinkFn".to_string(),
                        params: vec!["s".to_string()],
                        returns: vec![],
                        calls: vec![],
                        statements: vec![stmt(1, &["security.sql_execution"], 30, &[], &["s"])],
                    },
                ],
            }),
        }
    }

    #[test]
    fn positional_second_return_does_not_reach_first_def_sink() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let outcome = backend
            .run(permit().admitted(), &return_positional_input("x"))
            .unwrap();
        assert_eq!(
            outcome.matches.len(),
            0,
            "returns[1] taint must not bind to first def x: {outcome:?}"
        );
    }

    #[test]
    fn positional_second_return_reaches_second_def_sink() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let outcome = backend
            .run(permit().admitted(), &return_positional_input("y"))
            .unwrap();
        assert_eq!(outcome.matches.len(), 1, "{outcome:?}");
    }

    #[test]
    fn arity_mismatch_is_declared_in_diagnostics() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let mut input =
            positional_input(vec![vec!["tainted".to_string()], vec!["clean".to_string()]]);
        // Drop param2 from the callee: 2 args vs 1 param.
        if let Some(dataflow) = &mut input.dataflow
            && let Some(run) = dataflow.functions.iter_mut().find(|f| f.id.contains("Run"))
        {
            run.params.truncate(1);
        }
        let outcome = backend.run(permit().admitted(), &input).unwrap();
        assert_eq!(outcome.matches.len(), 1, "{outcome:?}");
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|d| d.code == "call_arity_mismatch"),
            "arity mismatch must be declared, got {:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn duplicate_function_id_is_declared_in_diagnostics() {
        let backend = M5DataflowBackend::new(ProgramAnalysisService::new());
        let mut input = interprocedural_input();
        if let Some(dataflow) = &mut input.dataflow {
            let dup = dataflow.functions[1].clone();
            dataflow.functions.push(dup);
        }
        let outcome = backend.run(permit().admitted(), &input).unwrap();
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|d| d.code == "duplicate_function_id"),
            "duplicate id must be declared, got {:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn exhausted_interprocedural_budget_is_inconclusive_not_partial() {
        let mut limits = default_limits();
        limits.max_visited_nodes = Some(2);
        let backend = M5DataflowBackend::with_limits(ProgramAnalysisService::new(), limits);
        let err = backend
            .run(permit().admitted(), &interprocedural_input())
            .unwrap_err();
        assert!(
            matches!(err, BackendError::Analysis(_)),
            "an exhausted budget must error inconclusively, got {err:?}"
        );
    }
}
