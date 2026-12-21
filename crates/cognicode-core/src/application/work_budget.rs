//! The effective work budget of the graph producer, and the diagnostic
//! a cut leaves behind.
//!
//! ## Why this exists
//!
//! Closing the client of a request —or limiting the lines it may print—
//! used to leave the background work running: the MCP dispatch answered
//! with a timeout and discarded the result, while the build that
//! produced it kept parsing the whole tree and publishing its graph.
//! The budget and the cancellation flag are therefore carried together
//! to the producer itself, and consulted at every stage that can stop:
//! before the inventory, before the durable snapshot is read, before
//! the hashing that dates a tree, before each batch of files is
//! scheduled for parsing, before resolution, and before anything is
//! published.
//!
//! ## What is counted, and what is not
//!
//! The counters are entries, bytes, files, scheduled batches and
//! resolution candidates, plus elapsed time. They are an estimate of
//! work done —what was walked, read and scheduled—, never a physical
//! memory limit: no RSS is measured and none is capped here. A budget
//! that says "4 GiB of sources" says nothing about the heap the parse
//! of those sources needs.
//!
//! ## The largest indivisible piece of work
//!
//! Cancellation is cooperative and is consulted between units of work,
//! never inside one. The units, largest first:
//!
//! - one durable-snapshot deserialization, capped in bytes before it
//!   starts (`load_durable_snapshot_capped`);
//! - the inventory walk and the manifest hashing pass, each one read
//!   of the tree the decision already pays;
//! - one producer batch: at most `max_batch_files` files handed to the
//!   parallel reader at once, so at most that many files are scheduled
//!   ahead of the next consultation;
//! - inside a batch, one file read, hashed and parsed.
//!
//! A cut therefore stops the *scheduling* of new batches; the batch in
//! flight finishes or skips its remaining files at their own check.
//! The first cut wins and is sticky: every later consultation reports
//! the same cause, so parallel workers that notice late agree with the
//! one that noticed first.
//!
//! ## The diagnostic
//!
//! A cut is a [`BudgetCut`]: the phase it stopped in, the cause, and
//! the work used by then. Its [`Display`](std::fmt::Display) is one
//! line carrying exactly that, meant for the observability channel —
//! a server's log, a terminal's standard error. It is never written to
//! standard output, which belongs to the answer.

use crate::application::analysis_basis::Budget;
use crate::application::cancellation::CancellationFlag;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// Whether the caller has withdrawn, asked afresh each time.
///
/// A plain [`CancellationFlag`] is the common shape, but a shared
/// build leads under an aggregate signal that is computed live from
/// every attached caller (`single_flight::ProducerSignal`): the
/// budget asks the check, it does not store a flag it must hope
/// somebody else refreshed.
pub type Withdrawal = Arc<dyn Fn() -> bool + Send + Sync>;

fn withdrawal_of(flag: CancellationFlag) -> Withdrawal {
    Arc::new(move || flag.load(Ordering::SeqCst))
}

/// Files handed to one producer batch when the budget sets no bound.
///
/// A scheduling quantum, not a limit: it is the largest amount of work
/// the producer puts in flight ahead of the next consultation even
/// when the caller bounded nothing.
pub const DEFAULT_BATCH_FILES: usize = 64;

/// The stage of the production a budget is consulted for.
///
/// The names are the ones the diagnostic publishes, and they follow the
/// order of a build: the tree is inventoried, the cached snapshot is
/// loaded, the tree is hashed to be dated, files are parsed, relations
/// are resolved, and only then is anything published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkPhase {
    /// Walking the tree: which files there are, and what the walk skipped.
    Inventory,
    /// Reading and deserializing the durable snapshot.
    CacheLoad,
    /// Reading file contents to date the tree against a manifest.
    Hashing,
    /// Reading, hashing and parsing files into facts.
    Parsing,
    /// Tying stated references to declarations.
    Resolution,
    /// Publishing the result: the in-memory graph and the durable snapshot.
    Publication,
}

impl WorkPhase {
    /// The word this phase is published with.
    pub fn published_label(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::CacheLoad => "cache-load",
            Self::Hashing => "hashing",
            Self::Parsing => "parsing",
            Self::Resolution => "resolution",
            Self::Publication => "publication",
        }
    }
}

/// Why the work stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CutCause {
    /// The caller withdrew: its cancellation flag was set.
    Cancelled,
    /// The elapsed bound ran out.
    Deadline {
        /// The bound that ran out, in milliseconds.
        limit_ms: u64,
    },
    /// The inventory saw more entries than the budget allows.
    Entries {
        /// The bound that was passed.
        limit: usize,
    },
    /// The total source bytes read passed the budget.
    Bytes {
        /// The bound that was passed, in bytes.
        limit: u64,
    },
    /// One file is bigger than the per-file bound: it is not read.
    FileTooLarge {
        /// The file that was refused, as the walk named it.
        path: String,
        /// Its size in bytes.
        bytes: u64,
        /// The bound it passed, in bytes.
        limit: u64,
    },
    /// The resolution candidates passed the budget.
    Candidates {
        /// The bound that was passed.
        limit: usize,
    },
}

impl CutCause {
    /// The word this cause is published with.
    pub fn published_label(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Deadline { .. } => "deadline",
            Self::Entries { .. } => "entries",
            Self::Bytes { .. } => "bytes",
            Self::FileTooLarge { .. } => "file-too-large",
            Self::Candidates { .. } => "candidates",
        }
    }
}

/// The work used when the cut happened —or so far, while it has not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkUsage {
    /// Inventory entries charged.
    pub entries: u64,
    /// Source bytes charged (sizes as the walk reported them).
    pub bytes: u64,
    /// Files handed to the producer.
    pub files: u64,
    /// Batches scheduled.
    pub batches: u64,
    /// Resolution candidates charged.
    pub candidates: u64,
    /// Milliseconds since the budget was created.
    pub elapsed_ms: u64,
}

/// One cut of the work: where it stopped, why, and what it had used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetCut {
    /// The stage the work stopped in.
    pub phase: WorkPhase,
    /// The bound that stopped it, or the withdrawal.
    pub cause: CutCause,
    /// The work used by then.
    pub usage: WorkUsage,
}

impl fmt::Display for BudgetCut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let usage = &self.usage;
        write!(
            f,
            "work stopped at phase={} cause={}",
            self.phase.published_label(),
            self.cause.published_label(),
        )?;
        match &self.cause {
            CutCause::Deadline { limit_ms } => write!(f, " limit_ms={limit_ms}")?,
            CutCause::Entries { limit } => write!(f, " limit={limit}")?,
            CutCause::Bytes { limit } => write!(f, " limit={limit}")?,
            CutCause::FileTooLarge { path, bytes, limit } => {
                write!(f, " path={path} file_bytes={bytes} limit={limit}")?
            }
            CutCause::Candidates { limit } => write!(f, " limit={limit}")?,
            CutCause::Cancelled => {}
        }
        write!(
            f,
            " entries={} bytes={} files={} batches={} candidates={} elapsed_ms={} \
             (estimated work counters, not a physical memory limit)",
            usage.entries,
            usage.bytes,
            usage.files,
            usage.batches,
            usage.candidates,
            usage.elapsed_ms,
        )
    }
}

/// The counters and the first cut, shared by every handle of one budget.
struct Shared {
    limits: Budget,
    started: Instant,
    entries: AtomicU64,
    bytes: AtomicU64,
    files: AtomicU64,
    batches: AtomicU64,
    candidates: AtomicU64,
    phase: Mutex<WorkPhase>,
    cut: Mutex<Option<BudgetCut>>,
}

/// A handle on one run's budget: the limits, the caller's cancellation
/// flag, the counters and the clock.
///
/// Cloning shares the counters, the phase and the cut; only the flag
/// can differ. That is the shape a shared build needs: the producer
/// runs under the aggregate signal of everyone still interested (see
/// `single_flight`), while the counters and the deadline stay the
/// leader's —one build, one account of its work—.
#[derive(Clone)]
pub struct GraphWorkBudget {
    shared: Arc<Shared>,
    withdrawn: Withdrawal,
    /// The caller's own flag, when this handle carries one.
    ///
    /// A shared build registers exactly this flag as the leader's
    /// interest; a handle rewired to an aggregate signal carries
    /// none, because the aggregate is not one caller's to register.
    flag: Option<CancellationFlag>,
}

impl GraphWorkBudget {
    /// A budget of `limits` for one caller, withdrawn when `cancelled`
    /// is set. The clock starts now.
    pub fn new(limits: Budget, cancelled: CancellationFlag) -> Self {
        let mut budget = Self::with_withdrawal(limits, withdrawal_of(cancelled.clone()));
        budget.flag = Some(cancelled);
        budget
    }

    /// A budget of `limits` withdrawn when `withdrawn` says so, asked
    /// afresh at every consultation. The clock starts now.
    pub fn with_withdrawal(limits: Budget, withdrawn: Withdrawal) -> Self {
        Self {
            shared: Arc::new(Shared {
                limits,
                started: Instant::now(),
                entries: AtomicU64::new(0),
                bytes: AtomicU64::new(0),
                files: AtomicU64::new(0),
                batches: AtomicU64::new(0),
                candidates: AtomicU64::new(0),
                phase: Mutex::new(WorkPhase::Inventory),
                cut: Mutex::new(None),
            }),
            withdrawn,
            flag: None,
        }
    }

    /// The effective producer budget for a caller that arrives with a
    /// cancellation flag and no limits of its own: the one budget every
    /// surface shares ([`Budget::graph_producer_default`]).
    pub fn producer_default(cancelled: CancellationFlag) -> Self {
        Self::new(Budget::graph_producer_default(), cancelled)
    }

    /// A budget that bounds nothing and is never withdrawn: the shape
    /// of a caller from before budgets travelled, kept so that "no
    /// budget was given" stays representable without inventing a flag.
    pub fn unbounded() -> Self {
        Self::new(Budget::UNLIMITED, Arc::new(AtomicBool::new(false)))
    }

    /// The same account of work under another caller's flag.
    ///
    /// Counters, clock, limits and any cut already recorded are shared;
    /// only the withdrawal signal changes. A shared build leads with
    /// the aggregate signal and keeps this one account.
    pub fn with_cancellation(&self, cancelled: CancellationFlag) -> Self {
        let mut budget = self.with_withdrawal_check(withdrawal_of(cancelled.clone()));
        budget.flag = Some(cancelled);
        budget
    }

    /// This caller's own cancellation flag, when the handle carries
    /// one: the flag a shared flight registers as this caller's
    /// interest.
    pub fn caller_flag(&self) -> Option<CancellationFlag> {
        self.flag.clone()
    }

    /// The error a withdrawn caller is answered with: the cut at the
    /// phase the work had reached, diagnostic line included.
    ///
    /// Consulted eagerly by a caller that must name its failure
    /// before it knows whether it will withdraw. If this budget has
    /// not been cut, the returned error is a placeholder that is
    /// never handed out —a caller that did not withdraw is answered
    /// with the work's own result— and recording nothing here keeps
    /// that true.
    pub fn withdrawal_error(&self) -> crate::application::error::AppError {
        match self.check(self.phase()) {
            Err(cut) => cut.to_app_error(),
            Ok(()) => crate::application::error::AppError::BudgetCut("caller withdrew".to_string()),
        }
    }

    /// The same account of work under another withdrawal check.
    ///
    /// Counters, clock, limits and any cut already recorded are shared;
    /// only the answer to "has the caller withdrawn" changes. A shared
    /// build leads with the flight's live aggregate check.
    pub fn with_withdrawal_check(&self, withdrawn: Withdrawal) -> Self {
        Self {
            shared: self.shared.clone(),
            withdrawn,
            flag: None,
        }
    }

    /// The limits this budget enforces.
    pub fn limits(&self) -> Budget {
        self.shared.limits
    }

    /// The phase the work is in, as last consulted.
    pub fn phase(&self) -> WorkPhase {
        *lock(&self.shared.phase)
    }

    /// The work used so far.
    pub fn usage(&self) -> WorkUsage {
        let shared = &self.shared;
        WorkUsage {
            entries: shared.entries.load(Ordering::SeqCst),
            bytes: shared.bytes.load(Ordering::SeqCst),
            files: shared.files.load(Ordering::SeqCst),
            batches: shared.batches.load(Ordering::SeqCst),
            candidates: shared.candidates.load(Ordering::SeqCst),
            elapsed_ms: u64::try_from(shared.started.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }

    /// The cut already recorded, if the work has been stopped.
    pub fn cut(&self) -> Option<BudgetCut> {
        lock(&self.shared.cut).clone()
    }

    /// Whether the work has been stopped. Cheap enough for a parallel
    /// worker to ask before reading its next file.
    pub fn is_cut(&self) -> bool {
        (self.withdrawn)() || lock(&self.shared.cut).is_some() || self.deadline_passed()
    }

    /// Consults the budget for `phase`: the withdrawal first, then the
    /// deadline, then every charged counter against its bound.
    ///
    /// The first cut is recorded and sticks: later consultations
    /// return it unchanged, in whatever phase they ask.
    pub fn check(&self, phase: WorkPhase) -> Result<(), BudgetCut> {
        *lock(&self.shared.phase) = phase;
        if let Some(cut) = self.cut() {
            return Err(cut);
        }
        let cause = if (self.withdrawn)() {
            Some(CutCause::Cancelled)
        } else if let Some(limit) = self
            .shared
            .limits
            .max_elapsed
            .filter(|limit| self.shared.started.elapsed() >= *limit)
        {
            Some(CutCause::Deadline {
                limit_ms: u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
            })
        } else if let Some(limit) = self
            .shared
            .limits
            .max_entries
            .filter(|limit| self.usage().entries > *limit as u64)
        {
            Some(CutCause::Entries { limit })
        } else if let Some(limit) = self
            .shared
            .limits
            .max_bytes
            .filter(|limit| self.usage().bytes > *limit)
        {
            Some(CutCause::Bytes { limit })
        } else {
            self.shared
                .limits
                .max_candidates
                .filter(|limit| self.usage().candidates > *limit as u64)
                .map(|limit| CutCause::Candidates { limit })
        };
        match cause {
            Some(cause) => Err(self.record(phase, cause)),
            None => Ok(()),
        }
    }

    /// Charges `count` inventory entries, then consults.
    pub fn charge_entries(&self, count: u64, phase: WorkPhase) -> Result<(), BudgetCut> {
        self.shared.entries.fetch_add(count, Ordering::SeqCst);
        self.check(phase)
    }

    /// Charges `count` source bytes, then consults.
    pub fn charge_bytes(&self, count: u64, phase: WorkPhase) -> Result<(), BudgetCut> {
        self.shared.bytes.fetch_add(count, Ordering::SeqCst);
        self.check(phase)
    }

    /// Charges one file of `bytes` —its size as the walk reported it,
    /// before it is read— then consults.
    ///
    /// A file over the per-file bound is refused whole: the cut names
    /// it, and it is not read. Refusing the file is not skipping it
    /// silently; the build stops and says which file and why.
    pub fn charge_file(&self, bytes: u64, path: &str, phase: WorkPhase) -> Result<(), BudgetCut> {
        *lock(&self.shared.phase) = phase;
        if let Some(cut) = self.cut() {
            return Err(cut);
        }
        if let Some(limit) = self
            .shared
            .limits
            .max_file_bytes
            .filter(|limit| bytes > *limit)
        {
            return Err(self.record(
                phase,
                CutCause::FileTooLarge {
                    path: path.to_string(),
                    bytes,
                    limit,
                },
            ));
        }
        self.shared.files.fetch_add(1, Ordering::SeqCst);
        self.shared.bytes.fetch_add(bytes, Ordering::SeqCst);
        self.check(phase)
    }

    /// Charges `count` resolution candidates, then consults.
    pub fn charge_candidates(&self, count: u64, phase: WorkPhase) -> Result<(), BudgetCut> {
        self.shared.candidates.fetch_add(count, Ordering::SeqCst);
        self.check(phase)
    }

    /// The size of the next producer batch over `remaining` files:
    /// the budget's bound, or [`DEFAULT_BATCH_FILES`] when it sets
    /// none. Scheduling one batch is charged as one batch.
    pub fn begin_batch(&self, remaining: usize) -> usize {
        let quantum = self
            .shared
            .limits
            .max_batch_files
            .filter(|quantum| *quantum > 0)
            .unwrap_or(DEFAULT_BATCH_FILES);
        if remaining > 0 {
            self.shared.batches.fetch_add(1, Ordering::SeqCst);
        }
        remaining.min(quantum)
    }

    fn deadline_passed(&self) -> bool {
        self.shared
            .limits
            .max_elapsed
            .is_some_and(|limit| self.shared.started.elapsed() >= limit)
    }

    /// Records the first cut and returns the one that stands.
    fn record(&self, phase: WorkPhase, cause: CutCause) -> BudgetCut {
        let mut cut = lock(&self.shared.cut);
        if let Some(existing) = cut.as_ref() {
            return existing.clone();
        }
        let recorded = BudgetCut {
            phase,
            cause,
            usage: self.usage(),
        };
        *cut = Some(recorded.clone());
        recorded
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A flag nobody sets, for a caller that has no withdrawal to signal.
pub fn never_cancelled() -> CancellationFlag {
    Arc::new(AtomicBool::new(false))
}

impl BudgetCut {
    /// This cut as the application's error: the diagnostic line
    /// travels as the message, so every surface that prints its error
    /// publishes phase, cause and work used without inventing words.
    pub fn to_app_error(&self) -> crate::application::error::AppError {
        crate::application::error::AppError::BudgetCut(self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn flag(value: bool) -> CancellationFlag {
        Arc::new(AtomicBool::new(value))
    }

    #[test]
    fn a_withdrawn_caller_cuts_at_the_phase_it_asked() {
        let budget = GraphWorkBudget::new(Budget::UNLIMITED, flag(true));

        let cut = budget.check(WorkPhase::Parsing).unwrap_err();

        assert_eq!(cut.phase, WorkPhase::Parsing);
        assert_eq!(cut.cause, CutCause::Cancelled);
        let line = cut.to_string();
        assert!(line.contains("phase=parsing"), "{line}");
        assert!(line.contains("cause=cancelled"), "{line}");
        assert!(line.contains("not a physical memory limit"), "{line}");
    }

    #[test]
    fn the_first_cut_sticks_whatever_phase_is_asked_later() {
        let budget = GraphWorkBudget::new(Budget::UNLIMITED, flag(true));
        let first = budget.check(WorkPhase::Parsing).unwrap_err();

        let later = budget.check(WorkPhase::Publication).unwrap_err();

        assert_eq!(later, first, "parallel workers agree on the one cut");
    }

    #[test]
    fn an_elapsed_bound_cuts_as_a_deadline() {
        let budget = GraphWorkBudget::new(
            Budget {
                max_elapsed: Some(Duration::ZERO),
                ..Budget::UNLIMITED
            },
            flag(false),
        );

        let cut = budget.check(WorkPhase::Inventory).unwrap_err();

        assert_eq!(cut.cause, CutCause::Deadline { limit_ms: 0 }, "{cut}");
    }

    #[test]
    fn charged_entries_bytes_and_candidates_cut_at_their_bounds() {
        let limits = Budget {
            max_entries: Some(3),
            max_bytes: Some(10),
            max_candidates: Some(2),
            ..Budget::UNLIMITED
        };

        let by_entries = GraphWorkBudget::new(limits, flag(false));
        let cut = by_entries
            .charge_entries(4, WorkPhase::Inventory)
            .unwrap_err();
        assert_eq!(cut.cause, CutCause::Entries { limit: 3 }, "{cut}");
        assert_eq!(cut.usage.entries, 4);

        let by_bytes = GraphWorkBudget::new(limits, flag(false));
        let cut = by_bytes.charge_bytes(11, WorkPhase::Parsing).unwrap_err();
        assert_eq!(cut.cause, CutCause::Bytes { limit: 10 }, "{cut}");

        let by_candidates = GraphWorkBudget::new(limits, flag(false));
        let cut = by_candidates
            .charge_candidates(3, WorkPhase::Resolution)
            .unwrap_err();
        assert_eq!(cut.cause, CutCause::Candidates { limit: 2 }, "{cut}");
        assert_eq!(cut.phase, WorkPhase::Resolution);
    }

    #[test]
    fn a_file_over_the_per_file_bound_is_refused_whole_and_named() {
        let budget = GraphWorkBudget::new(
            Budget {
                max_file_bytes: Some(8),
                ..Budget::UNLIMITED
            },
            flag(false),
        );

        let cut = budget
            .charge_file(9, "src/big.rs", WorkPhase::Parsing)
            .unwrap_err();

        assert_eq!(
            cut.cause,
            CutCause::FileTooLarge {
                path: "src/big.rs".to_string(),
                bytes: 9,
                limit: 8,
            },
            "{cut}"
        );
        assert!(cut.to_string().contains("path=src/big.rs"), "{}", cut);
        assert_eq!(budget.usage().files, 0, "the refused file was not charged");
    }

    #[test]
    fn work_within_the_bounds_is_not_cut_and_is_counted() {
        let budget = GraphWorkBudget::new(Budget::graph_producer_default(), flag(false));

        budget.charge_entries(3, WorkPhase::Inventory).unwrap();
        let batch = budget.begin_batch(200);
        assert_eq!(batch, 64, "the default bound schedules 64 files at a time");
        budget.charge_file(10, "a.rs", WorkPhase::Parsing).unwrap();

        let usage = budget.usage();
        assert_eq!(usage.entries, 3);
        assert_eq!(usage.bytes, 10);
        assert_eq!(usage.files, 1);
        assert_eq!(usage.batches, 1);
        assert!(budget.cut().is_none());
    }

    #[test]
    fn a_batch_bound_smaller_than_the_default_schedules_less() {
        let budget = GraphWorkBudget::new(
            Budget {
                max_batch_files: Some(4),
                ..Budget::UNLIMITED
            },
            flag(false),
        );

        assert_eq!(budget.begin_batch(40), 4);
        assert_eq!(budget.begin_batch(0), 0);
        assert_eq!(
            budget.usage().batches,
            1,
            "an empty remainder schedules nothing"
        );
    }

    #[test]
    fn sharing_the_account_keeps_the_counters_and_changes_only_the_flag() {
        let budget = GraphWorkBudget::new(Budget::UNLIMITED, flag(false));
        budget.charge_entries(2, WorkPhase::Inventory).unwrap();
        let shared = budget.with_cancellation(flag(true));

        let cut = shared.check(WorkPhase::Parsing).unwrap_err();

        assert_eq!(cut.cause, CutCause::Cancelled);
        assert_eq!(cut.usage.entries, 2, "one build, one account of its work");
        assert_eq!(budget.cut(), Some(cut), "the cut is shared with the leader");
    }
}
