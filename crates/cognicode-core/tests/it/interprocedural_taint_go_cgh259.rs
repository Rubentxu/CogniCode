//! CGH-259 — interprocedural taint flow (Go, CWE-89) end to end.
//!
//! ```text
//! go/types oracle ─▶ contextual callee ids ─▶ classifier ─▶ DataflowInput
//!   ─▶ admission (Interprocedural) ─▶ planner ─▶ M5DataflowBackend ─▶ Finding
//! ```
//!
//! Family: `security.sql_injection` (CWE-89). Provider: Go. Independent
//! oracle: a stdlib-only `go/types` program resolves every call site of the
//! fixture (`tests/fixtures/go_oracle_cgh259/`); the Rust producer consumes
//! exactly those contextual ids (`<pkgpath>[.<Receiver>].<Name>`), never a
//! bare name. `A.RunQuery` and `B.RunQuery` are homonyms: only `A` sinks.
//!
//! A published path is a *possible flow under the analyser model*, not a
//! demonstrated exploitable vulnerability.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use cognicode_core::application::findings::M5DataflowBackend;
use cognicode_core::application::program_analysis::ProgramAnalysisService;
use cognicode_core::domain::execution::{ActorRef, CorrelationId};
use cognicode_core::domain::findings::semantic_model::{
    AnalysisReach, CallArg, Classification, Observation, ObservationKind, ObservedCall,
    ObservedFunction, SemanticModelCatalog, SourceLanguage, Weakness, cwe89_sql_injection,
};
use cognicode_core::domain::findings::{
    AdmissionSource, AnalysisInput, AnalysisScope, BackendRegistry, DataflowFunction,
    DataflowInput, DetectorAdmission, DetectorExecutor, ExecutionRequest,
};
use cognicode_core::domain::kernel_ids::{ExecutionId, SnapshotId};
use cognicode_core::infrastructure::findings::in_memory_evidence::InMemoryEvidenceStore;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/go_oracle_cgh259")
}

/// One oracle line: contextual id + parameter names + result count.
#[derive(Debug, Clone)]
struct Resolved {
    id: String,
    params: Vec<String>,
    results: usize,
}

/// The oracle result for one immutable fixture, prepared once per test
/// binary. The key includes the fixture bytes so a changed fixture cannot
/// silently reuse the previous answer; an unchanged fixture compiles `go`
/// and runs the oracle exactly once even when the four cases call it.
fn oracle() -> BTreeMap<u64, Resolved> {
    oracle_for(&fixture_dir())
}

/// Cache key: the fixture directory plus a digest of its immutable inputs.
fn fixture_key(dir: &Path) -> Result<(PathBuf, u64), String> {
    let mut hasher = DefaultHasher::new();
    dir.hash(&mut hasher);
    for rel in ["fixture.go", "oracle/main.go"] {
        let path = dir.join(rel);
        let bytes = std::fs::read(&path)
            .map_err(|e| format!("cannot read fixture input {}: {e}", path.display()))?;
        bytes.hash(&mut hasher);
    }
    Ok((dir.to_path_buf(), hasher.finish()))
}

/// Report a missing real prerequisite as BLOCKED instead of skipping the
/// check silently or presenting an infrastructure gap as a product pass.
fn require_go_compiler() -> Result<(), String> {
    match Command::new("go").arg("version").output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!(
            "go compiler is installed but `go version` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(error) => Err(format!(
            "go compiler is not available on PATH (build and run the fixture oracle): {error}"
        )),
    }
}

type OracleCacheKey = (PathBuf, u64);
type OracleCacheValue = Arc<Result<BTreeMap<u64, Resolved>, String>>;
type OracleCache = OnceLock<Mutex<HashMap<OracleCacheKey, OracleCacheValue>>>;

fn oracle_for(dir: &Path) -> BTreeMap<u64, Resolved> {
    static ORACLE_CACHE: OracleCache = OnceLock::new();

    let key = match fixture_key(dir) {
        Ok(key) => key,
        Err(reason) => panic!("BLOCKED: {reason}"),
    };
    let cache = ORACLE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    // Hold the lock across the first preparation so parallel test threads
    // share one `go build` and one oracle run (CGH-271 and CGH-334).
    let mut guard = cache.lock().expect("oracle cache poisoned");
    let entry = guard
        .entry(key)
        .or_insert_with(|| Arc::new(prepare_oracle(dir)))
        .clone();
    drop(guard);

    match entry.as_ref() {
        Ok(resolved) => resolved.clone(),
        Err(reason) => panic!("BLOCKED: {reason}"),
    }
}

fn prepare_oracle(dir: &Path) -> Result<BTreeMap<u64, Resolved>, String> {
    require_go_compiler()?;

    // One private binary per preparation: the tests run in parallel threads
    // of one test binary, and a pid-only name made concurrent `go build -o`
    // writes and the cleanup remove collide (CGH-271). The temp file cleans
    // itself up even on panic.
    let bin_file = tempfile::Builder::new()
        .prefix("cgh259-oracle-")
        .tempfile()
        .expect("oracle temp binary");
    let bin = bin_file.path().to_path_buf();
    let built = Command::new("go")
        .args(["build", "-o"])
        .arg(&bin)
        .arg("oracle/main.go")
        .current_dir(dir)
        .output()
        .expect("go build (oracle) must run");
    assert!(
        built.status.success(),
        "go build oracle failed: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let run = Command::new(&bin)
        .arg(dir.join("fixture.go"))
        .output()
        .expect("oracle binary must run");
    drop(bin_file);
    assert!(
        run.status.success(),
        "oracle failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let text = String::from_utf8(run.stdout).expect("oracle output is utf8");
    let mut out = BTreeMap::new();
    for line in text.lines() {
        // "31: example.com/app.A.RunQuery params=q results=0"
        let (line_no, rest) = line.split_once(": ").expect("oracle line shape");
        let mut parts = rest.split(' ');
        let id = parts.next().expect("id").to_string();
        let params = parts
            .next()
            .expect("params")
            .strip_prefix("params=")
            .expect("params prefix");
        let params: Vec<String> = if params.is_empty() {
            vec![]
        } else {
            params.split(',').map(str::to_string).collect()
        };
        let results: usize = parts
            .next()
            .expect("results")
            .strip_prefix("results=")
            .expect("results prefix")
            .parse()
            .expect("results count");
        out.insert(
            line_no.parse().expect("line number"),
            Resolved {
                id,
                params,
                results,
            },
        );
    }
    Ok(out)
}

fn val(uses: &[&str]) -> CallArg {
    CallArg::Value {
        uses: uses.iter().map(|u| u.to_string()).collect(),
    }
}

fn call_obs(line: u32, callee: &str, args: Vec<CallArg>, def: Option<&str>) -> Observation {
    Observation::new(
        line,
        ObservationKind::Call(ObservedCall {
            callee: callee.to_string(),
            args,
            def: def.map(str::to_string),
        }),
    )
}

fn assign_obs(line: u32, def: &str, uses: &[&str]) -> Observation {
    Observation::new(
        line,
        ObservationKind::Assign {
            def: def.to_string(),
            uses: uses.iter().map(|u| u.to_string()).collect(),
        },
    )
}

fn observed(
    id: &str,
    params: Vec<String>,
    returns: Vec<String>,
    observations: Vec<Observation>,
) -> ObservedFunction {
    ObservedFunction {
        id: id.to_string(),
        path: "fixtures/go_oracle_cgh259/fixture.go".to_string(),
        language: SourceLanguage::Go,
        params,
        returns,
        observations,
        jvm: None,
    }
}

/// Signature consumed from the oracle: parameter names verbatim, and one
/// result variable per declared result. The oracle reports only the
/// result *count*; the result variable name is the producer convention
/// `ret` (declared as a model limit in `dataflow_input.rs` and in the
/// backend diagnostics), never a name read from the oracle.
fn oracle_returns(resolved: &Resolved) -> Vec<String> {
    (0..resolved.results).map(|_| "ret".to_string()).collect()
}

fn strs(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

/// The five fixture functions, with callee ids taken from the oracle.
fn fixture_functions(res: &BTreeMap<u64, Resolved>) -> Vec<ObservedFunction> {
    let add_prefix = &res[&30];
    let a_run = &res[&31];
    let b_run = &res[&37];
    assert_eq!(
        res[&36].id, add_prefix.id,
        "both handlers resolve addPrefix to the same contextual id"
    );
    vec![
        observed(
            "example.com/app.HandlerA",
            strs(&["r", "a"]),
            strs(&[]),
            vec![
                call_obs(
                    29,
                    "net/http.Request.FormValue",
                    vec![CallArg::Literal],
                    Some("in"),
                ),
                call_obs(30, &add_prefix.id, vec![val(&["in"])], Some("q")),
                call_obs(31, &a_run.id, vec![val(&["q"])], None),
            ],
        ),
        observed(
            "example.com/app.HandlerB",
            strs(&["r", "b"]),
            strs(&[]),
            vec![
                call_obs(
                    35,
                    "net/http.Request.FormValue",
                    vec![CallArg::Literal],
                    Some("in"),
                ),
                call_obs(36, &add_prefix.id, vec![val(&["in"])], Some("q")),
                call_obs(37, &b_run.id, vec![val(&["q"])], None),
            ],
        ),
        observed(
            &add_prefix.id,
            add_prefix.params.clone(),
            oracle_returns(add_prefix),
            vec![assign_obs(27, "ret", &["s"])],
        ),
        observed(
            &a_run.id,
            a_run.params.clone(),
            oracle_returns(a_run),
            vec![call_obs(
                20,
                "database/sql.DB.Query",
                vec![val(&["q"])],
                None,
            )],
        ),
        observed(
            &b_run.id,
            b_run.params.clone(),
            oracle_returns(b_run),
            vec![assign_obs(24, "ret", &["q"])],
        ),
    ]
}

fn classify_all(functions: Vec<ObservedFunction>) -> Vec<DataflowFunction> {
    let catalog = SemanticModelCatalog::builtin();
    functions
        .into_iter()
        .map(|f| {
            let id = f.id.clone();
            match catalog.classify(Weakness::SqlInjection, &f) {
                Classification::Modeled(m) => m.function().clone(),
                other => panic!("{id} must classify as modeled, got {other:?}"),
            }
        })
        .collect()
}

fn scope() -> AnalysisScope {
    AnalysisScope::new(
        cognicode_core::domain::value_objects::WorkspaceId::try_new("workspace").unwrap(),
        SnapshotId::new(1),
    )
}

fn run(functions: Vec<DataflowFunction>) -> cognicode_core::domain::findings::ExecutionRecord {
    let permit = DetectorAdmission::admit(
        cwe89_sql_injection(AnalysisReach::Interprocedural),
        "1.0.0",
        AdmissionSource::HumanCurated,
    )
    .expect("interprocedural CWE-89 detector admits");
    let mut registry = BackendRegistry::new();
    registry.register(Box::new(M5DataflowBackend::new(
        ProgramAnalysisService::new(),
    )));
    let executor = DetectorExecutor::new(&registry);
    let mut store = InMemoryEvidenceStore::with_scope(scope());
    executor
        .execute(
            &permit,
            &AnalysisInput {
                scope: Some(scope()),
                ast: None,
                graph: None,
                dataflow: Some(DataflowInput { functions }),
            },
            &mut store,
            ExecutionRequest::new(
                ExecutionId::new(7),
                scope(),
                ActorRef::detector("test.detector"),
                CorrelationId::new("test-correlation").unwrap(),
            ),
        )
        .expect("execution must succeed")
}

#[test]
fn go_types_oracle_resolves_homonyms_by_context_not_by_name() {
    let res = oracle();
    assert_eq!(res[&31].id, "example.com/app.A.RunQuery");
    assert_eq!(res[&37].id, "example.com/app.B.RunQuery");
    assert_ne!(
        res[&31].id, res[&37].id,
        "homonyms share the bare name RunQuery but never the contextual id"
    );
    assert_eq!(res[&31].params, vec!["q".to_string()]);
    assert_eq!(res[&30].params, vec!["s".to_string()]);
    assert_eq!(res[&30].results, 1);
    assert_eq!(res[&31].results, 0);
}

#[test]
fn classifier_carries_resolved_calls_and_signatures() {
    let res = oracle();
    let functions = classify_all(fixture_functions(&res));
    let handler_a = functions
        .iter()
        .find(|f| f.id == "example.com/app.HandlerA")
        .expect("handler A");
    let callees: Vec<&str> = handler_a
        .calls
        .iter()
        .map(|c| c.callee_id.as_str())
        .collect();
    assert!(
        callees.contains(&"example.com/app.A.RunQuery"),
        "handler A carries the A-contextual callee, got {callees:?}"
    );
    let a_run = functions
        .iter()
        .find(|f| f.id == "example.com/app.A.RunQuery")
        .expect("A.RunQuery");
    assert_eq!(a_run.params, vec!["q".to_string()]);
}

#[test]
fn interprocedural_flow_across_two_calls_is_published_as_possible_flow() {
    let res = oracle();
    let record = run(classify_all(fixture_functions(&res)));
    assert_eq!(
        record.findings.len(),
        1,
        "exactly one interprocedural flow (HandlerA -> addPrefix -> A.RunQuery -> SQL sink); \
         diagnostics: {:?}",
        record.diagnostics
    );
    let finding = &record.findings[0];
    assert!(
        finding.message.contains("possible flow"),
        "presented as possible flow, not demonstrated vulnerability: {}",
        finding.message
    );
    assert!(
        finding.message.contains("example.com/app.A.RunQuery"),
        "message names the resolved callee context: {}",
        finding.message
    );
}

#[test]
fn homonym_handler_b_publishes_no_flow() {
    // Same input programme minus HandlerA: HandlerB calls the B homonym,
    // which has no sink. A name-only join would fuse B into A's sink.
    let res = oracle();
    let functions: Vec<DataflowFunction> = classify_all(fixture_functions(&res))
        .into_iter()
        .filter(|f| f.id != "example.com/app.HandlerA")
        .collect();
    let record = run(functions);
    assert!(
        record.findings.is_empty(),
        "B.RunQuery must not be fused with A.RunQuery: {:?}",
        record
            .findings
            .iter()
            .map(|f| &f.message)
            .collect::<Vec<_>>()
    );
}
