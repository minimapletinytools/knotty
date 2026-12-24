//! Run successive revisions of a program and evaluate again only the globals
//! that a revision can affect.
use super::*;
use knot_core::affected::{Baseline, Step};
use knot_core::host_reach::HostReach;
use std::time::Instant;

impl Session {
    /// Replace this session's program with the program of `step`, and make
    /// every affected global unevaluated. Returns false and changes nothing
    /// if `step` does not start from this session's program or the session
    /// cannot take it.
    ///
    /// The session cannot take a step to a program in which a global can
    /// call a host function (`HostReach::globals`). A host function may
    /// answer differently on each call, and the session would keep the
    /// answers that the unaffected globals read. The caller evaluates such a
    /// program in a new session, which calls every host function again.
    ///
    /// The session keeps three kinds of cells:
    ///
    /// - The thunk of every unaffected global, evaluated or not. That thunk
    ///   and everything it reaches was built from the bodies of the globals
    ///   it names, directly or through other globals. None of those bodies
    ///   changed, and the program of `step` keeps their expression IDs.
    /// - The cell of every closed expression that `step` lists neither in
    ///   `Step::dependent` nor in `Step::dropped`. A closed expression reads
    ///   no local, so its value depends only on the globals it names, and
    ///   an expression outside `Step::dependent` names no affected global.
    ///   The body of a changed global keeps the expression IDs of its
    ///   unchanged parts, so the session finds their cells again.
    /// - The cell of every row (`rows.rs`) whose site `step` lists neither in
    ///   `Step::dependent` nor in `Step::dropped`, and whose key holds the
    ///   thunk of no affected global. The value of a row depends only on its
    ///   site, on the globals the site names and on the cells of its key.
    ///   The thunks of the affected globals are the only cells this method
    ///   changes, so every other key cell has the value it had. A new run
    ///   finds a row only through cells it can reach, and it reaches an old
    ///   cell only through a cell of one of these three kinds.
    ///
    /// The session drops the result of every call. A result can depend on an
    /// affected global that the body of the called function names.
    ///
    /// The origins that the kept thunks, environments and errors record are
    /// those of the revision that created them. After a step that moved
    /// source text they are stale, so `activations`, `allocations`,
    /// inspection and the origin of a runtime error do not describe the new
    /// source. `Rerun` runs the new revision from scratch when the session
    /// reports an error, and gives no access to the rest.
    ///
    /// The step counter restarts, so the next run has the whole step budget.
    ///
    /// When `step` affects a global, every `ValueHandle` and `ThunkHandle`
    /// taken before the call belongs to no session afterwards: the readers
    /// answer `Outcome::ForeignValue`. A value read through an old handle
    /// could hold parts evaluated before the step next to parts evaluated
    /// after it.
    pub fn advance(&mut self, step: &Step) -> bool {
        // The evidence and validation state of the `incremental` engine
        // describes the old bodies.
        if cfg!(feature = "incremental")
            || !step.continues(&self.program)
            || self.abandoned
            || self.inspection.is_some()
            || self.tracking.is_some()
        {
            return false;
        }
        let program = step.program();
        let prefix = step.prefix();
        // An unaffected global that called a host function would keep the
        // answer of that call, where a new session calls the function again.
        let hosts = Arc::new(HostReach::of(program));
        if !hosts.globals.is_empty() {
            return false;
        }
        // The session evaluated the old body of a global in the global's own
        // thunk, so that thunk is the cell of the body's root expression.
        // A new body can hold the old one as a subexpression.
        #[cfg(not(feature = "incremental"))]
        for global in step.affected() {
            if let Some(root) = self.program.globals.get(global) {
                self.memo.forget_expression(*root);
                self.closed.forget(*root);
            }
        }
        self.program = program.clone();
        self.closed.remember_host_reach(program, hosts);
        #[cfg(feature = "compact-captures")]
        self.program.expressions.capture_layouts();
        let activation = self.envs[0].activation;
        for global in step.affected() {
            let Some(root) = self.program.globals.get(global).copied() else {
                continue;
            };
            let thunk = Thunk {
                origin: self.program.expressions[root.0].origin,
                activation,
                state: ThunkState::Pending(Pending::Expr(root, 0)),
            };
            // Write the existing slot: `global_refs` sends every expression
            // that names the global to it.
            match self.globals.get(global) {
                Some(id) => self.thunks[id.0] = thunk,
                None => {
                    let id = ThunkId(self.thunks.len());
                    self.thunks.push(thunk);
                    self.globals.insert(global.clone(), id);
                }
            }
        }
        self.global_refs.extend(
            self.program
                .expressions
                .iter_from(prefix)
                .map(|expression| match &expression.kind {
                    Kind::Global(name) => self.globals.get(name).copied(),
                    _ => None,
                }),
        );
        if !step.affected().is_empty() {
            self.id = fresh_session_id();
            #[cfg(not(feature = "incremental"))]
            {
                self.memo.forget_calls();
                for expression in step.dependent().iter().chain(step.dropped()) {
                    self.memo.forget_expression(*expression);
                    self.closed.forget(*expression);
                }
                let mut reset: Vec<usize> = step
                    .affected()
                    .iter()
                    .filter_map(|global| Some(self.globals.get(global)?.0))
                    .collect();
                reset.sort_unstable();
                self.rows
                    .forget(step.dependent().iter().chain(step.dropped()), &reset);
                self.scan_rows();
            }
            #[cfg(feature = "incremental")]
            {
                self.memo = Default::default();
            }
        }
        self.stats = Stats {
            activations: self.stats.activations,
            host_bytes: self.stats.host_bytes,
            ..Stats::default()
        };
        true
    }
}

/// The reason `Rerun` evaluated a program in a new session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewSession {
    /// The `Rerun` held no session: the program is its first, or the run
    /// before was cancelled, abandoned its session or followed `restart`.
    NoSession,
    /// `Baseline::advance` returned no step: the program defines other
    /// globals than the program before, or the comparison gave up.
    NoStep,
    /// `Session::advance` refused the step.
    Refused,
    /// After `Session::collect` the kept session still held too many heap
    /// entries to leave room for a whole evaluation under
    /// `Limits::heap_entries`.
    Heap,
    /// The run in the kept session ended in an error.
    Error,
    /// The revision before ended in a runtime error, so `Rerun` evaluated
    /// this revision in a new default session first, and that run ended in
    /// an error too.
    Failing,
    /// The `Rerun` held the default session that reported the result of the
    /// revision before. A default session shares no closed expressions and
    /// no rows.
    Unshared,
}

/// What `Rerun::run` did for its latest program.
#[derive(Debug, Default, Clone, Copy)]
pub struct RerunReport {
    /// True if the run kept the values of the unaffected globals. False if
    /// it evaluated the program in a new session.
    pub kept_values: bool,
    /// The reason the run used a new session, or `None` if it kept values.
    pub new_session: Option<NewSession>,
    /// True if a run that kept values ended in an error and `run` then
    /// evaluated the program in a new session.
    pub retried: bool,
    /// True if `Rerun` evaluated the program in a new default session before
    /// it ran the kept session, because the revision before ended in a
    /// runtime error.
    pub default_first: bool,
    /// The heap entries that `Session::collect` freed before the run. Zero
    /// when the run did not collect.
    pub freed: usize,
    /// Milliseconds `Session::collect` took. It is part of `bookkeeping_ms`.
    pub collect_ms: f64,
    /// The heap entries the session holds after the run.
    pub heap_entries: usize,
    /// The number of globals of the program.
    pub globals: usize,
    /// The number of globals whose bodies `run` compared with the previous
    /// program. Zero when `run` did not compare the programs.
    pub compared: usize,
    /// The number of globals whose body changed.
    pub changed: usize,
    /// The number of globals that `run` made unevaluated: the changed
    /// globals and the globals that name one, directly or through others.
    /// Equals `globals` when `kept_values` is false.
    pub affected: usize,
    /// The number of expressions the step appended to the program for the
    /// changed bodies: the expressions on the paths from their roots to the
    /// changes. Zero when the run did not keep values.
    pub appended: usize,
    /// The number of subexpressions of the changed bodies that the step
    /// found at another place of the old body. See `Step::matched`.
    pub matched: usize,
    /// The steps of the run that produced the result.
    pub steps: u64,
    /// `Stats::row_cells` and `Stats::row_hits` of that run.
    pub row_cells: u64,
    pub row_hits: u64,
    /// Milliseconds spent before evaluation: comparing the programs, finding
    /// the affected globals and preparing the session.
    pub bookkeeping_ms: f64,
}

/// A runner for the successive revisions of one program. It keeps the session
/// of the previous revision and evaluates again only what the next revision
/// can affect: the affected globals, and inside a changed body only the
/// expressions that changed.
///
/// `run` has the results of `Session::run` in a new default session: the same
/// calls to the `IoHandler` and the same `Outcome`. `evaluate` has the
/// results of `Session::evaluate` in a new default session. Two things
/// differ. A run that keeps values spends fewer steps and can hold heap
/// entries of earlier revisions, so `Limits::steps` and `Limits::heap_entries`
/// do not stop it at the same point. And `Rerun` gives no access to the
/// origins of the session.
///
/// The session a `Rerun` keeps is a `Provenance::ResultOnly` session. Such a
/// session has one cell for each closed expression, which is what lets the
/// unchanged parts of a changed body keep their values. A `Rerun` can use it
/// because it hands out values and output only: a kept cell records the
/// origin and the activation of the revision that created it, and nothing a
/// caller can reach through a `Rerun` reads them. When a run ends in an
/// error, `Rerun` evaluates the program again in a new default session and
/// returns that outcome, so the error has the kind, origin and trace of a
/// default session of the current revision. The `IoHandler` still sees every
/// call once.
///
/// A revision that follows one that ended in a runtime error is evaluated in
/// a new default session first. A program that fails usually still fails
/// after the next edit, and then that one run gives the error to return. If
/// the default session succeeds instead, `Rerun` runs the kept session as
/// usual and returns its result. Either order gives the outcome of a new
/// default session, so the guess costs one run when it is wrong and never
/// changes a result. An outcome that is not a runtime error, such as
/// `Outcome::BudgetExhausted`, does not start this: it can come from the
/// heap entries or the steps of the session and not from the program.
///
/// The session also shares rows (`rows.rs`): a call of a function parameter
/// in argument position, such as `f x` in `map`, has one cell for each
/// combination of cells of the locals it reads. A row of an earlier revision
/// is found again when the new run reaches its site with the same cells, so
/// a `map` over a list with one changed element evaluates one row.
/// `Session::advance` drops the rows that can read an affected global.
///
/// A `Rerun` has no host functions. A program that calls one ends in the
/// error a session without that function reports, at every revision, and
/// `Session::advance` refuses every step of such a program.
///
/// Every affected global leaves its previous value in the heap. `Rerun` calls
/// `Session::collect` when the heap has doubled since the last collection, so
/// a sequence of revisions of any length stays in one session.
pub struct Rerun {
    limits: Limits,
    state: Option<State>,
    report: RerunReport,
    /// True if the latest revision ended in a runtime error in a default
    /// session.
    failing: bool,
}
struct State {
    baseline: Baseline,
    session: Session,
    /// `Rerun` starts a new session when the kept one holds more entries
    /// than this after a collection. The bound leaves room under
    /// `Limits::heap_entries` for a run that evaluates every global again.
    heap_bound: usize,
    /// `Rerun` collects the kept session when it holds more entries than
    /// this: twice what the last collection kept, or twice what the first
    /// run allocated.
    collect_at: usize,
    /// True if `session` is a default session, which shares nothing. `keep`
    /// replaces it with a result-only session at the next revision.
    unshared: bool,
}
impl Rerun {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            state: None,
            report: RerunReport::default(),
            failing: false,
        }
    }
    /// The report of the latest `run` or `evaluate`.
    pub fn report(&self) -> RerunReport {
        self.report
    }
    /// Run the IO action `entry` of `program`.
    pub fn run(
        &mut self,
        program: &Arc<Program>,
        entry: &GlobalName,
        host: &mut dyn IoHandler,
    ) -> Result<(), Outcome> {
        let mut io = Once {
            host,
            transcript: vec![],
            next: 0,
        };
        self.settled(program, |session| {
            io.next = 0;
            session.run(entry, &mut io)
        })
    }
    /// Evaluate global `name` of `program` to weak head normal form. Read
    /// the value through `read_values`.
    pub fn evaluate(
        &mut self,
        program: &Arc<Program>,
        name: &GlobalName,
    ) -> Result<ValueHandle, Outcome> {
        self.settled(program, |session| session.evaluate(name))
    }
    /// Return what `evaluate` returns in a new default session for
    /// `program`, and leave in `self.state` a session that holds `program`.
    /// `evaluate` is called once or twice, each time with another session.
    fn settled<T>(
        &mut self,
        program: &Arc<Program>,
        mut evaluate: impl FnMut(&mut Session) -> Result<T, Outcome>,
    ) -> Result<T, Outcome> {
        let mut first = None;
        if self.failing {
            let mut session = Session::new(program.clone(), self.limits.clone());
            let result = evaluate(&mut session);
            self.failing = matches!(result, Err(Outcome::Runtime(_)));
            match result {
                Ok(value) => first = Some((value, session)),
                Err(error) => {
                    if self.failing {
                        // Give the kept session this program without running
                        // it, so that `read_values` reads this revision.
                        self.prepare(program);
                    } else {
                        self.state = None;
                    }
                    self.report = RerunReport {
                        new_session: Some(NewSession::Failing),
                        default_first: true,
                        steps: session.stats().steps,
                        globals: program.globals.len(),
                        affected: program.globals.len(),
                        heap_entries: session.heap_entries(),
                        ..RerunReport::default()
                    };
                    return Err(error);
                }
            }
        }
        let kept = self.prepare(program);
        self.report.default_first = first.is_some();
        let result = evaluate(self.session());
        if self.settle(&result, kept) {
            return result;
        }
        let (result, session) = match first {
            Some((value, session)) => (Ok(value), session),
            None => {
                let mut session = Session::new(program.clone(), self.limits.clone());
                (evaluate(&mut session), session)
            }
        };
        self.exact(program, result, session)
    }
    /// A reader of the values of the program that `run` or `evaluate` last
    /// took, or `None` when that run abandoned its session.
    ///
    /// When the reader returns an error, the error can have the trace of a
    /// result-only session and, after a run that kept values, an origin of
    /// an earlier revision. Evaluate the program in a `Session::new` for the
    /// error a default session reports.
    pub fn read_values(&mut self) -> Option<ValueReader<'_>> {
        Some(self.state.as_mut()?.session.read_values())
    }
    /// Drop the kept session. The next `run` or `evaluate` uses a new one.
    pub fn restart(&mut self) {
        self.state = None;
    }

    /// Make `self.state` hold a session that is ready to evaluate `program`.
    /// Return true if it is the kept session and false if it is a new one.
    fn prepare(&mut self, program: &Arc<Program>) -> bool {
        self.report = RerunReport::default();
        match self.keep(program) {
            Ok(()) => true,
            Err(reason) => {
                self.report.new_session = Some(reason);
                self.start(program);
                false
            }
        }
    }
    fn session(&mut self) -> &mut Session {
        &mut self.state.as_mut().expect("`prepare` left a session").session
    }
    /// Prepare the kept session for `program`, or return the reason the next
    /// run must use a new session.
    fn keep(&mut self, program: &Arc<Program>) -> Result<(), NewSession> {
        let started = Instant::now();
        let state = self.state.as_mut().ok_or(NewSession::NoSession)?;
        if state.unshared {
            return Err(NewSession::Unshared);
        }
        let step = state.baseline.advance(program).ok_or(NewSession::NoStep)?;
        if !state.session.advance(&step) {
            return Err(NewSession::Refused);
        }
        let (mut freed, mut collect_ms) = (0, 0.0);
        if state.session.heap_entries() > state.collect_at {
            let collecting = Instant::now();
            if let Some(collected) = state.session.collect() {
                freed = collected.freed;
                collect_ms = collecting.elapsed().as_secs_f64() * 1000.0;
                state.collect_at = collected.kept.saturating_mul(2).min(state.heap_bound);
            }
        }
        if state.session.heap_entries() > state.heap_bound {
            return Err(NewSession::Heap);
        }
        self.report = RerunReport {
            kept_values: true,
            globals: step.globals,
            compared: step.compared,
            changed: step.changed,
            affected: step.affected().len(),
            appended: step.appended,
            matched: step.matched,
            freed,
            collect_ms,
            bookkeeping_ms: started.elapsed().as_secs_f64() * 1000.0,
            ..RerunReport::default()
        };
        Ok(())
    }
    /// Return true if `result`, which the session of `self.state` produced,
    /// is the result to report. Otherwise the caller reports the result of a
    /// new default session through `exact`. `kept` says whether the session
    /// kept values.
    fn settle<T>(&mut self, result: &Result<T, Outcome>, kept: bool) -> bool {
        let Some(state) = &mut self.state else {
            return true;
        };
        let stats = state.session.stats();
        self.report.steps = stats.steps;
        self.report.row_cells = stats.row_cells;
        self.report.row_hits = stats.row_hits;
        self.report.heap_entries = state.session.heap_entries();
        if !kept {
            state.heap_bound = self
                .limits
                .heap_entries
                .saturating_sub(self.report.heap_entries);
            state.collect_at = self
                .report
                .heap_entries
                .saturating_mul(2)
                .min(state.heap_bound);
        }
        let abandoned = state.session.abandoned;
        if abandoned || matches!(result, Err(Outcome::Cancelled)) {
            self.state = None;
        }
        match result {
            Ok(_) | Err(Outcome::Cancelled) => {
                self.failing = false;
                true
            }
            // A result-only session reports some errors with another trace
            // than a default session, and after a step the error of a kept
            // session can carry an origin of an earlier revision. The heap
            // entries of earlier revisions can also have exhausted the
            // budget. A new default session reports the outcome to return.
            Err(_) => {
                if kept {
                    self.report.retried = true;
                    self.report.new_session = Some(NewSession::Error);
                }
                false
            }
        }
    }
    /// Replace the kept session with a new result-only session for
    /// `program`.
    fn start(&mut self, program: &Arc<Program>) {
        // Free the previous session before the new one allocates.
        self.state = None;
        self.report.globals = program.globals.len();
        self.report.affected = self.report.globals;
        self.state = Some(State {
            baseline: Baseline::new(program.clone()),
            session: {
                let mut session = Session::forward(program.clone(), self.limits.clone());
                session.share_rows();
                session
            },
            heap_bound: 0,
            collect_at: 0,
            unshared: false,
        });
    }
    /// Report `result`, which the new default session `session` produced
    /// for `program`: the outcome that `Rerun` promises.
    ///
    /// When the outcome is an error, the session of `self.state` stays: it
    /// holds the same program and the next revision can keep its values.
    /// When the outcome is a value, `session` replaces it, so that
    /// `read_values` reads the session the value belongs to.
    fn exact<T>(
        &mut self,
        program: &Arc<Program>,
        result: Result<T, Outcome>,
        session: Session,
    ) -> Result<T, Outcome> {
        self.failing = matches!(result, Err(Outcome::Runtime(_)));
        self.report.kept_values = false;
        self.report.steps = session.stats().steps;
        self.report.row_cells = 0;
        self.report.row_hits = 0;
        self.report.globals = program.globals.len();
        self.report.affected = self.report.globals;
        if result.is_ok() && !session.abandoned {
            let entries = session.heap_entries();
            let heap_bound = self.limits.heap_entries.saturating_sub(entries);
            self.state = Some(State {
                baseline: Baseline::new(program.clone()),
                session,
                heap_bound,
                collect_at: entries.saturating_mul(2).min(heap_bound),
                unshared: true,
            });
        }
        result
    }
}

/// A call that a run made to its `IoHandler`, with the handler's answer.
enum Call {
    Put(Result<(), String>),
    Get(Result<Option<String>, String>),
}
/// An `IoHandler` that passes every call to `host` once, however many times
/// `Rerun` runs the program. It records each answer of `host` in
/// `transcript`. A run that starts with `next` at zero gets the recorded
/// answers for the calls it repeats, and its later calls go to `host`.
struct Once<'a> {
    host: &'a mut dyn IoHandler,
    transcript: Vec<Call>,
    /// The number of calls of the current run so far.
    next: usize,
}
impl Once<'_> {
    /// Return the recorded call at `next`, or `None` after dropping the rest
    /// of the transcript when the run has left it.
    fn recorded(&mut self, matches: impl Fn(&Call) -> bool) -> Option<&Call> {
        if self.transcript.get(self.next).is_some_and(matches) {
            self.next += 1;
            return self.transcript.get(self.next - 1);
        }
        self.transcript.truncate(self.next);
        self.next += 1;
        None
    }
}
impl IoHandler for Once<'_> {
    fn put_line(&mut self, text: &str) -> Result<(), String> {
        if let Some(Call::Put(result)) = self.recorded(|call| matches!(call, Call::Put(_))) {
            return result.clone();
        }
        let result = self.host.put_line(text);
        self.transcript.push(Call::Put(result.clone()));
        result
    }
    fn get_line(&mut self) -> Result<Option<String>, String> {
        if let Some(Call::Get(result)) = self.recorded(|call| matches!(call, Call::Get(_))) {
            return result.clone();
        }
        let result = self.host.get_line();
        self.transcript.push(Call::Get(result.clone()));
        result
    }
}
