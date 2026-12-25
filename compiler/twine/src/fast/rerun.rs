//! `Rerun`: run successive revisions of a program in one `fast::Session` and
//! evaluate again only what a revision can affect.
use super::heap::Cell;
use super::Session;
use crate::machine::{self, Limits, NewSession, Outcome, RerunReport, ValueHandle, ValueReader};
use knot_core::affected::{Baseline, Step};
use knot_core::{ExprId, GlobalName, Program};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

impl Session {
    /// Make this session share rows from now on. A row site is an
    /// expression in argument position that calls a lambda parameter, such
    /// as `f x` in `map`. The session then has one cell for each combination
    /// of cells of the locals the site reads, as `machine/rows.rs` describes
    /// for a `crate::Session`.
    pub(super) fn share_rows(&mut self) {
        self.compiler.rows = true;
    }
    /// Replace this session's program with the program of `step`, and make
    /// every affected global unevaluated. Returns false and changes nothing
    /// if `step` does not start from this session's program, if the session
    /// is abandoned, or if the step appends a host call.
    ///
    /// The session keeps what `crate::Session::advance` keeps, for the
    /// reasons given there:
    ///
    /// - The cell and the compiled body of every unaffected global.
    /// - The cell of every closed expression that `step` lists neither in
    ///   `Step::dependent` nor in `Step::dropped`. `compile_delayed` finds
    ///   it by expression ID when it compiles a changed body.
    /// - The cell of every row whose site `step` lists in neither list and
    ///   whose key holds the cell of no affected global.
    ///
    /// The compiler reads the body of an instance to turn a method call into
    /// a primitive call or a direct call. Code compiled that way names the
    /// instance, so a step that changes the instance lists it as affected or
    /// dependent and the session compiles it again.
    ///
    /// Every `ValueHandle` and `ThunkHandle` taken before the call belongs
    /// to no session afterwards. The step counter restarts.
    pub(super) fn advance(&mut self, step: &Step) -> bool {
        if !step.continues(&self.program)
            || self.abandoned
            || Self::supported(step.program(), step.prefix()).is_err()
        {
            return false;
        }
        // A step keeps the set of globals and the root of every global it
        // does not list as affected. Check both: a session that kept the
        // code of a body that changed would return a wrong value.
        let next = step.program();
        if next.globals.len() != self.compiler.global_index.len() {
            return false;
        }
        let mut reset = vec![];
        for (global, root) in next.globals.iter() {
            let Some(index) = self.compiler.global_index.get(global).copied() else {
                return false;
            };
            if self.compiler.global_roots[index as usize] != *root {
                reset.push((index, *root));
            }
        }
        let mut affected: Vec<u32> = vec![];
        for global in step.affected() {
            match self.compiler.global_index.get(global) {
                Some(index) => affected.push(*index),
                None => return false,
            }
        }
        affected.sort_unstable();
        if reset.iter().any(|(index, _)| affected.binary_search(index).is_err()) {
            return false;
        }
        self.program = next.clone();
        for (index, root) in reset {
            self.compiler.global_roots[index as usize] = root;
        }
        let mut cells = vec![];
        for index in &affected {
            let cell = self.compiler.global_cells[*index as usize];
            self.compiler.global_code[*index as usize] = None;
            self.heap.cells[cell as usize] = Cell::Global(*index);
            cells.push(cell);
        }
        if !cells.is_empty() {
            cells.sort_unstable();
            let stale: HashSet<ExprId, std::hash::BuildHasherDefault<super::IdHasher>> = step
                .dependent()
                .iter()
                .chain(step.dropped())
                .copied()
                .collect();
            for expression in &stale {
                self.compiler.shared.remove(expression);
            }
            self.machine.rows.retain(|key, _| {
                !stale.contains(&ExprId(key.site as usize))
                    && !key.cells.iter().any(|cell| cells.binary_search(cell).is_ok())
            });
            // A cached field belongs to the old value of its global.
            self.machine.caches.fill(0);
        }
        self.forget_handles();
        self.machine.restart_steps();
        self.stats = super::Stats::default();
        true
    }
    /// The bytes of the heap and of the compiled code.
    pub(super) fn memory(&self) -> usize {
        self.heap.bytes() + self.code.nodes.len() * 20 + self.code.lists.len() * 4
    }
}

/// The counters of a `Rerun` since it was created, and the compile time of
/// its latest run.
#[derive(Debug, Default, Clone, Copy)]
pub struct RerunStats {
    /// The runs that a `crate::Session` answered because the fast session
    /// reported an error or ran out of budget.
    pub fallbacks: u64,
    /// The runs that a `crate::Rerun` answered because the fast evaluator
    /// cannot run the program.
    pub unsupported: u64,
    /// The runs that replaced the kept session because it still held too
    /// much after `Session::collect` to leave room for a whole evaluation
    /// under `Limits::heap_entries`.
    pub restarts: u64,
    /// The times `Rerun` called `Session::collect`, the milliseconds those
    /// calls took together and the heap entries they freed together.
    pub collections: u64,
    pub collect_ms: f64,
    pub freed_entries: u64,
    /// The globals the latest run compiled and the milliseconds that took.
    pub compiled_globals: u64,
    pub compile_ms: f64,
    /// The bytes the kept session holds now, or 0 if there is none.
    pub memory: usize,
}

/// `Rerun` collects its session when the session holds more than this many
/// times the bytes it held after the last collection, or when its second run
/// began if it has not collected yet. By the second run the reader has
/// forced what the embedder reads of the first.
const GROWTH: usize = 2;
/// The least number of bytes at which `Rerun` collects. A small program
/// would otherwise collect every few runs.
const LEAST_COLLECT: usize = 1 << 20;

struct Kept {
    baseline: Baseline,
    session: Session,
    /// `Rerun` collects the session when it holds more bytes than this.
    /// It is 0 until the second run of the session begins.
    collect_at: usize,
    /// `Rerun` replaces the session when it holds more heap entries than
    /// this after a collection. The bound leaves room under
    /// `Limits::heap_entries` for a run that evaluates every global again.
    /// It is 0 until the second run of the session begins.
    heap_bound: usize,
}

/// A runner for the successive revisions of one program, with the interface
/// and the results of `crate::Rerun`: `evaluate` returns what
/// `crate::Session::evaluate` returns in a new default session.
///
/// `Rerun` keeps a `fast::Session` that shares rows, and gives each revision
/// to it through `Session::advance`. Three things send a run elsewhere:
///
/// - The fast session reports an error or runs out of budget. `Rerun` then
///   evaluates the revision in a new `crate::Session` and returns that
///   outcome, as `crate::Rerun` does after an error of its kept session.
/// - The fast evaluator cannot run the program. A `crate::Rerun` that this
///   `Rerun` holds runs every revision until one is supported again.
/// - The kept session still holds too much after a collection to leave
///   room for a whole evaluation under `Limits::heap_entries`. `Rerun` drops
///   the session and evaluates the revision in a new one.
///
/// Every affected global leaves its previous value in the heap, and its
/// previous code if its body changed. `Rerun` calls `Session::collect`
/// before a run when the session holds more than `GROWTH` times the bytes
/// the last collection kept, or more than `LEAST_COLLECT` bytes if that is
/// more. A run therefore begins with at most that many bytes, whatever the
/// number of revisions before it.
///
/// An error that `read_values` returns while it forces a field comes from
/// the fast session: it has the kind of the error a default session reports
/// and an empty trace, and after a run that kept values its origin can be of
/// an earlier revision. Evaluate the program in a `crate::Session::new` for
/// the error to show.
pub struct Rerun {
    limits: Limits,
    kept: Option<Kept>,
    /// The runner of the revisions the fast evaluator cannot run.
    machine: Option<machine::Rerun>,
    /// The default session that produced the latest outcome after the fast
    /// session failed.
    exact: Option<machine::Session>,
    report: RerunReport,
    stats: RerunStats,
    /// True if `Rerun` collects before every run: see `collect_always`.
    collect_always: bool,
}
impl Rerun {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            kept: None,
            machine: None,
            exact: None,
            report: RerunReport::default(),
            stats: RerunStats::default(),
            collect_always: false,
        }
    }
    /// Make every run that keeps the session call `Session::collect` first,
    /// whatever the session holds. The results are the same; a test uses
    /// this to move every kept cell between every two runs.
    pub fn collect_always(&mut self, always: bool) {
        self.collect_always = always;
    }
    /// The report of the latest `evaluate`. Its steps, rows and heap entries
    /// include what readers have forced since.
    pub fn report(&self) -> RerunReport {
        let mut report = self.report;
        if let (None, None, Some(kept)) = (&self.exact, &self.machine, &self.kept) {
            let stats = kept.session.stats();
            report.steps = stats.steps;
            report.row_cells = stats.row_cells;
            report.row_hits = stats.row_hits;
            report.heap_entries = kept.session.heap_entries();
        }
        report
    }
    pub fn stats(&self) -> RerunStats {
        RerunStats {
            memory: self.kept.as_ref().map_or(0, |kept| kept.session.memory()),
            ..self.stats
        }
    }
    /// Drop the kept session. The next `evaluate` uses a new one.
    pub fn restart(&mut self) {
        self.kept = None;
        self.machine = None;
        self.exact = None;
    }
    /// Evaluate global `name` of `program` to weak head normal form. Read
    /// the value through `read_values`.
    pub fn evaluate(
        &mut self,
        program: &Arc<Program>,
        name: &GlobalName,
    ) -> Result<ValueHandle, Outcome> {
        self.exact = None;
        self.report = RerunReport::default();
        self.stats.compiled_globals = 0;
        self.stats.compile_ms = 0.0;
        let started = Instant::now();
        let kept = match self.keep(program) {
            Ok(()) => true,
            Err(reason) => {
                self.kept = None;
                match Session::new(program.clone(), self.limits.clone()) {
                    Ok(mut session) => {
                        session.share_rows();
                        self.kept = Some(Kept {
                            baseline: Baseline::new(program.clone()),
                            session,
                            collect_at: 0,
                            heap_bound: 0,
                        });
                    }
                    Err(_) => {
                        self.stats.unsupported += 1;
                        let limits = self.limits.clone();
                        let machine = self.machine.get_or_insert_with(|| machine::Rerun::new(limits));
                        let result = machine.evaluate(program, name);
                        self.report = machine.report();
                        return result;
                    }
                }
                self.report.new_session = Some(reason);
                self.report.globals = program.globals.len();
                self.report.affected = self.report.globals;
                false
            }
        };
        self.machine = None;
        self.report.bookkeeping_ms = started.elapsed().as_secs_f64() * 1000.0;
        let state = self.kept.as_mut().expect("a session kept or created above");
        let result = state.session.evaluate(name);
        let stats = state.session.stats();
        self.report.steps = stats.steps;
        self.report.row_cells = stats.row_cells;
        self.report.row_hits = stats.row_hits;
        self.report.heap_entries = state.session.heap_entries();
        self.stats.compiled_globals = stats.compiled_globals;
        self.stats.compile_ms = stats.compile_nanos as f64 / 1e6;
        match result {
            Ok(value) => Ok(value),
            Err(Outcome::Cancelled) => {
                self.kept = None;
                Err(Outcome::Cancelled)
            }
            Err(_) => {
                if state.session.abandoned {
                    self.kept = None;
                }
                self.stats.fallbacks += 1;
                if kept {
                    self.report.retried = true;
                }
                self.report.kept_values = false;
                self.report.new_session = Some(NewSession::Error);
                self.report.globals = program.globals.len();
                self.report.affected = self.report.globals;
                let mut session = machine::Session::new(program.clone(), self.limits.clone());
                let result = session.evaluate(name);
                self.report.steps = session.stats().steps;
                self.report.row_cells = 0;
                self.report.row_hits = 0;
                self.exact = Some(session);
                result
            }
        }
    }
    /// Give the kept session `program`, or return the reason the run needs
    /// a new session.
    fn keep(&mut self, program: &Arc<Program>) -> Result<(), NewSession> {
        let state = self.kept.as_mut().ok_or(NewSession::NoSession)?;
        if state.collect_at == 0 {
            let entries = state.session.heap_entries();
            state.heap_bound = self.limits.heap_entries.saturating_sub(entries).max(1);
            state.collect_at = state
                .session
                .memory()
                .saturating_mul(GROWTH)
                .max(LEAST_COLLECT);
        }
        let step = state.baseline.advance(program).ok_or(NewSession::NoStep)?;
        if !state.session.advance(&step) {
            return Err(NewSession::Refused);
        }
        // Collect after `advance`: the old values of the affected globals
        // are unreachable from then on.
        let (mut freed, mut collect_ms) = (0, 0.0);
        if self.collect_always
            || state.session.memory() > state.collect_at
            || state.session.heap_entries() > state.heap_bound
        {
            let collecting = Instant::now();
            if let Some(collected) = state.session.collect() {
                freed = collected.freed;
                collect_ms = collecting.elapsed().as_secs_f64() * 1000.0;
                self.stats.collections += 1;
                self.stats.collect_ms += collect_ms;
                self.stats.freed_entries += freed as u64;
                state.collect_at = state
                    .session
                    .memory()
                    .saturating_mul(GROWTH)
                    .max(LEAST_COLLECT);
            }
        }
        if state.session.heap_entries() > state.heap_bound {
            self.stats.restarts += 1;
            return Err(NewSession::Heap);
        }
        self.report = RerunReport {
            kept_values: true,
            freed,
            collect_ms,
            globals: step.globals,
            compared: step.compared,
            changed: step.changed,
            affected: step.affected().len(),
            appended: step.appended,
            matched: step.matched,
            ..RerunReport::default()
        };
        Ok(())
    }
    /// A reader of the values of the program that `evaluate` last took, or
    /// `None` when that run left no session.
    pub fn read_values(&mut self) -> Option<ValueReader<'_>> {
        if let Some(session) = &mut self.exact {
            return Some(session.read_values());
        }
        if let Some(machine) = &mut self.machine {
            return machine.read_values();
        }
        Some(self.kept.as_mut()?.session.read_values())
    }
}
