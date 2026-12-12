//! Measures what a session receives again when the tree changed.
//!
//! This example is an instrument, not a product route. It builds one
//! synthetic project —the same files, the same symbols, the same change—
//! and measures the two deliveries of the same turn:
//!
//! - **the full resend**: the whole pack, which is what a session that
//!   holds nothing receives;
//! - **the delta**: the volatile part only, which is what a session that
//!   holds the cacheable prefix receives again.
//!
//! It measures bytes and tokens under one measure, over the same text, and
//! it says which measure it used. **It assumes no cache hit of any
//! provider**: the saving it reports comes from the session holding the
//! prefix, not from a cache that may or may not exist.
//!
//! Run: `cargo run --example context_delta_benchmark -p cognicode-core`
//! (`--files`, `--symbols` and `--changed` size the scenario; `--help`
//! explains them).

use cognicode_core::application::change_tracking::read_scope::{ChangedFacts, ScopedRead};
use cognicode_core::application::context_pack::delta::{
    ContextDelta, DeclarationsEvidence, DeltaDecision, DeltaInputs, FileDigestEvidence,
    HeadDeclaration, HeadEvidence, plan_delta, render_delta,
};
use cognicode_core::application::context_pack::detail::{Representation, Segment};
use cognicode_core::application::context_pack::measure::{TokenMeasure, measure_named};
use cognicode_core::application::context_pack::policy::Detail;
use cognicode_core::application::context_pack::render::{RenderView, render_with_notes};
use cognicode_core::application::context_pack::service::{ItemRange, PackItem};

/// The default size of the synthetic project.
const DEFAULT_FILES: usize = 20;
/// The default number of symbols per file.
const DEFAULT_SYMBOLS: usize = 10;
/// The default number of symbols whose body changed.
const DEFAULT_CHANGED: usize = 1;

/// The measure the benchmark counts with.
const MEASURE: &str = "lexical-v1";

fn main() {
    let options = match Options::read() {
        Ok(Some(options)) => options,
        Ok(None) => return,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let measure = match measure_named(MEASURE) {
        Some(measure) => measure,
        None => {
            eprintln!("this build ships no `{MEASURE}` tokenizer");
            std::process::exit(2);
        }
    };

    let project = Project::build(options.files, options.symbols);
    let head = Head::of(&project, options.changed);
    let base = ContextDelta::from_items(&project.inputs(), &project.items);
    let facts = ChangedFacts::from_changed_scopes([ScopedRead {
        path: project.changed_file.clone(),
        symbol: Some(project.changed_symbol.clone()),
    }]);
    let plan = match plan_delta(&base, &project.head_inputs(), &facts, &head) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("the delta could not be planned: {error}");
            std::process::exit(1);
        }
    };

    let full_text = render_with_notes(
        &RenderView {
            snapshot_digest: &project.snapshot,
            items: &project.items,
            remaining: 0,
            refused: 0,
            continuation: None,
        },
        &[],
    );
    let delta_text = render_delta(&plan);

    let full = cost(measure.as_ref(), &full_text);
    let delta = cost(measure.as_ref(), &delta_text);
    let layout = cost(measure.as_ref(), &format!("{full_text}{delta_text}"));

    let unchanged = plan
        .outcomes
        .iter()
        .filter(|outcome| outcome.decision == DeltaDecision::Reuse)
        .count();
    let changed = plan
        .outcomes
        .iter()
        .filter(|outcome| outcome.decision == DeltaDecision::Recompute)
        .count();

    println!("context delta benchmark");
    println!(
        "  project: {} file(s), {} symbol(s)",
        options.files,
        project.items.len()
    );
    println!(
        "  change: {} symbol(s) in {}",
        changed, project.changed_file
    );
    println!("  measure: {MEASURE} (exact for itself), bytes are UTF-8");
    println!("  items: {unchanged} unchanged, {changed} changed");
    println!(
        "  full resend, and the prefix the session keeps: {} bytes, {} tokens",
        full.bytes, full.tokens
    );
    println!(
        "  volatile delta, what the session receives again: {} bytes, {} tokens",
        delta.bytes, delta.tokens
    );
    println!(
        "  the delta layout sent in full, prefix + delta: {} bytes, {} tokens",
        layout.bytes, layout.tokens
    );
    if full.tokens > 0 {
        println!(
            "  delta over full: {:.2}% of the tokens ({:.2}% of the bytes)",
            100.0 * delta.tokens as f64 / full.tokens as f64,
            100.0 * delta.bytes as f64 / full.bytes as f64
        );
    }
    println!("  no provider cache is assumed: the saving is the prefix the session already holds");
}

/// What a text costs.
struct Cost {
    bytes: usize,
    tokens: u64,
}

/// The cost of a text under a measure.
fn cost(measure: &dyn TokenMeasure, text: &str) -> Cost {
    Cost {
        bytes: text.len(),
        tokens: measure.measure(text).tokens,
    }
}

/// The scenario the benchmark measures.
struct Project {
    files: usize,
    symbols: usize,
    items: Vec<PackItem>,
    changed_file: String,
    changed_symbol: String,
    snapshot: String,
}

impl Project {
    /// A project of `files` files with `symbols` declarations each.
    fn build(files: usize, symbols: usize) -> Self {
        let mut items = Vec::new();
        for file in 0..files {
            let path = format!("src/module{file}.rs");
            for symbol in 0..symbols {
                let name = format!("function_{file}_{symbol}");
                items.push(item(&path, &name, symbol));
            }
        }
        let changed_file = "src/module0.rs".to_string();
        let changed_symbol = "function_0_0".to_string();
        Self {
            files,
            symbols,
            items,
            changed_file,
            changed_symbol,
            snapshot: "sha256:synthetic-snapshot".to_string(),
        }
    }

    /// The inputs of the turn that holds the pack.
    fn inputs(&self) -> DeltaInputs {
        DeltaInputs {
            session: "benchmark".to_string(),
            anchors: vec!["function_0_0".to_string()],
            snapshot: self.snapshot.clone(),
            analyzer: "sha256:synthetic-analyzer".to_string(),
            measure: format!("exact:{MEASURE}"),
            policy: "selection-policy/v1:plain".to_string(),
            focus: "sha256:synthetic-focus".to_string(),
            detail: Detail::Full,
        }
    }

    /// The inputs of the turn that asks for the delta.
    fn head_inputs(&self) -> DeltaInputs {
        DeltaInputs {
            snapshot: "sha256:synthetic-snapshot-2".to_string(),
            ..self.inputs()
        }
    }
}

/// One declaration of the synthetic project.
fn item(path: &str, name: &str, index: usize) -> PackItem {
    let body = format!("    let value_{index} = {index};\n    value_{index}");
    PackItem {
        id: format!("{path}:{name}:{}", index + 1),
        name: name.to_string(),
        kind: "function".to_string(),
        file: path.to_string(),
        range: ItemRange {
            start_line: index as u32 + 1,
            end_line: index as u32 + 12,
        },
        range_basis: "declaration".to_string(),
        signature: format!("fn {name}(input: u32) -> u32"),
        source_digest: format!("sha256:synthetic-{path}"),
        reason: "anchor".to_string(),
        reason_detail: None,
        score: 1.0,
        representation: Some(Representation {
            level: Detail::Full,
            degraded_from: None,
            selected_by: None,
            segments: vec![Segment {
                start_line: index as u32 + 2,
                end_line: index as u32 + 3,
                text: body,
            }],
            elided: Vec::new(),
        }),
        selection: None,
        snapshot: "head".to_string(),
    }
}

/// The head of the synthetic project: the same declarations, one of them
/// with another body.
struct Head {
    files: Vec<(String, String)>,
    declarations: Vec<(String, Vec<HeadDeclaration>)>,
}

impl Head {
    fn of(project: &Project, changed: usize) -> Self {
        let mut files = Vec::new();
        let mut declarations = Vec::new();
        for file in 0..project.files {
            let path = format!("src/module{file}.rs");
            let mut held = Vec::new();
            for symbol in 0..project.symbols {
                let name = format!("function_{file}_{symbol}");
                let mut item = item(&path, &name, symbol);
                if file == 0
                    && symbol < changed
                    && let Some(representation) = item.representation.as_mut()
                    && let Some(segment) = representation.segments.first_mut()
                {
                    segment.text = segment.text.replace("value_0", "value_0 + 1");
                }
                held.push(HeadDeclaration {
                    name: name.clone(),
                    item,
                });
            }
            files.push((path.clone(), format!("sha256:synthetic-{path}-2")));
            declarations.push((path, held));
        }
        Self {
            files,
            declarations,
        }
    }
}

impl HeadEvidence for Head {
    fn file_digest(&self, path: &str) -> FileDigestEvidence {
        match self.files.iter().find(|(held, _)| held == path) {
            Some((_, digest)) => FileDigestEvidence::Present(digest.clone()),
            None => FileDigestEvidence::Absent,
        }
    }

    fn declarations(&self, path: &str, _detail: Detail) -> DeclarationsEvidence {
        DeclarationsEvidence::Known(
            self.declarations
                .iter()
                .find(|(held, _)| held == path)
                .map(|(_, declarations)| declarations.clone())
                .unwrap_or_default(),
        )
    }
}

/// The options of the benchmark.
struct Options {
    files: usize,
    symbols: usize,
    changed: usize,
}

impl Options {
    /// The options the command line wrote, or `None` when it asked for the
    /// help.
    fn read() -> Result<Option<Self>, String> {
        let mut files = DEFAULT_FILES;
        let mut symbols = DEFAULT_SYMBOLS;
        let mut changed = DEFAULT_CHANGED;
        let mut arguments = std::env::args().skip(1);
        while let Some(argument) = arguments.next() {
            let mut value = || {
                arguments
                    .next()
                    .ok_or_else(|| format!("`{argument}` needs a value"))
            };
            match argument.as_str() {
                "--help" | "-h" => {
                    println!("{}", Options::help());
                    return Ok(None);
                }
                "--files" => files = value()?.parse().map_err(|_| "`--files` needs a number")?,
                "--symbols" => {
                    symbols = value()?.parse().map_err(|_| "`--symbols` needs a number")?
                }
                "--changed" => {
                    changed = value()?.parse().map_err(|_| "`--changed` needs a number")?
                }
                other => return Err(format!("`{other}` is not an option of this instrument")),
            }
        }
        if changed > symbols {
            return Err("`--changed` cannot be larger than `--symbols`".to_string());
        }
        Ok(Some(Self {
            files,
            symbols,
            changed,
        }))
    }

    /// What the instrument explains.
    fn help() -> String {
        format!(
            "Measures what a session receives again when the tree changed.\n\n\
             Usage: context_delta_benchmark [--files N] [--symbols N] [--changed N]\n\n\
             Options:\n  \
             --files N     the files of the synthetic project (default {DEFAULT_FILES})\n  \
             --symbols N   the declarations per file (default {DEFAULT_SYMBOLS})\n  \
             --changed N   the declarations whose body changed (default {DEFAULT_CHANGED})\n  \
             --help        this text\n\n\
             The measure is `{MEASURE}`, exact for itself. No provider cache is assumed: the\n\
             saving reported is the prefix the session already holds."
        )
    }
}
