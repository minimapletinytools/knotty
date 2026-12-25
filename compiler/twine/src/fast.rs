//! A second evaluator for Core that resolves every name before it runs.
//!
//! `Session` in `machine.rs` walks Core expressions and looks every local,
//! field and method up by name. The evaluator here compiles each global, on
//! first demand, to a tree of `code::Node`s and runs those:
//!
//! - A local is a frame depth and a slot index. A chain of lambdas is one
//!   function with an arity, and a saturated call fills one frame.
//! - A record or dictionary is a layout and a block of cells. A selection
//!   remembers the index it found for the layout it last saw.
//! - `Float` and `Int` values are unboxed in `heap::V`, which is `Copy`.
//! - A cell, a frame and a block of fields are indexes into the vectors of
//!   `heap::Heap`. Dropping the heap frees every cell, cycles included.
//! - An argument that is a literal, a local, a global or a lambda gets no
//!   suspended cell.
//! - A closed expression has one cell for the session, as in a
//!   `Provenance::ResultOnly` session.
//! - A method selected from an instance dictionary that is a strict primitive
//!   becomes a direct primitive call on evaluated arguments.
//!
//! The evaluator keeps its continuation in `eval::Frame`s on a vector, so the
//! depth of a program's recursion is bounded by `Limits::heap_entries` and
//! not by the native stack.
//!
//! The three entry points are `Session`, the evaluator alone, and `Forward`
//! and `Rerun`, which mirror `crate::Session::forward` and `crate::Rerun` and
//! evaluate in a `crate::Session` whenever the evaluator here reports an
//! error or cannot run the program.
//!
//! What differs from a `Provenance::ResultOnly` session:
//!
//! - The evaluator has no host functions. `Session::new` refuses a program
//!   that holds a `Kind::Host` expression.
//! - It has no call memo and it counts steps differently, so it reaches
//!   `Limits::steps` and `Limits::heap_entries` at another point of a
//!   program. It polls `Limits::cancellation` every `eval::QUANTUM` steps.
//! - A runtime error has the kind and the origin that a result-only session
//!   reports for most programs and an empty trace. `Forward` and `Rerun`
//!   return the error of a `crate::Session` instead.
mod code;
mod compile;
mod eval;
mod forward;
mod heap;
mod prim;
mod read;
mod rerun;

pub use forward::Forward;
pub use rerun::{Rerun, RerunStats};

use crate::machine::{Limits, Outcome, RuntimeError, RuntimeErrorKind, ValueHandle};
use crate::IoHandler;
use code::Code;
use heap::{Cell, CellId, Heap, V};
use knot_core::{ExprId, Global, GlobalName, Kind, Program};
use std::collections::HashMap;
use std::sync::Arc;

/// The reason `Session::new` refused a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsupported {
    /// The program holds a call of this host function.
    Host(GlobalName),
}

/// The counters of a `Session`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    /// The steps charged so far: one for each node the session evaluated
    /// and each frame it returned to, and one for each byte of a string or
    /// an `Integer` that a primitive read or wrote.
    pub steps: u64,
    /// The number of suspended cells the session allocated.
    pub cells: u64,
    /// The number of cells allocated for row sites, and the number of uses
    /// of a row site that received an existing cell. See `Session::share_rows`.
    pub row_cells: u64,
    pub row_hits: u64,
    /// The globals the session compiled, the nodes it compiled them to and
    /// the nanoseconds that took.
    pub compiled_globals: u64,
    pub compiled_nodes: u64,
    pub compile_nanos: u64,
}

/// An evaluator of one program. It has the values, the laziness and the
/// sharing of a `Provenance::ResultOnly` `crate::Session`; the module
/// documentation lists what differs.
///
/// A runtime error is memoised in the cells that demanded it and the session
/// stays usable. `Outcome::BudgetExhausted` and `Outcome::Cancelled` abandon
/// the session: every later call returns `Outcome::Abandoned`.
pub struct Session {
    program: Arc<Program>,
    limits: Limits,
    id: u64,
    code: Code,
    heap: Heap,
    compiler: compile::State,
    machine: eval::State,
    /// The values that `ValueHandle`s of this session name.
    exports: Vec<read::Export>,
    abandoned: bool,
    stats: Stats,
}

impl Session {
    /// Create a session for `program`, or return the reason the evaluator
    /// cannot run it. The check reads every expression once.
    pub fn new(program: Arc<Program>, limits: Limits) -> Result<Self, Unsupported> {
        Self::supported(&program, 0)?;
        let mut session = Self {
            limits,
            id: crate::machine::fresh_session_id(),
            code: Code::default(),
            heap: Heap::new(),
            compiler: compile::State::default(),
            machine: eval::State::default(),
            exports: vec![],
            abandoned: false,
            stats: Stats::default(),
            program,
        };
        session.intern_prelude();
        session.bind_globals();
        Ok(session)
    }
    /// Return the reason the evaluator cannot run `program`, reading only
    /// the expressions from `start` on.
    fn supported(program: &Program, start: usize) -> Result<(), Unsupported> {
        for expression in program.expressions.iter_from(start) {
            if let Kind::Host(name, _) = &expression.kind {
                return Err(Unsupported::Host(name.clone()));
            }
        }
        Ok(())
    }
    pub fn stats(&self) -> Stats {
        Stats {
            steps: self.machine.steps(),
            ..self.stats
        }
    }
    /// The size of the heap in entries of 64 bytes, which is about the size
    /// of an entry that `crate::Session::heap_entries` counts.
    pub fn heap_entries(&self) -> usize {
        self.heap.bytes() / 64
    }
    /// Evaluate global `name` to weak head normal form.
    pub fn evaluate(&mut self, name: &GlobalName) -> Result<ValueHandle, Outcome> {
        let cell = self.global_cell(name)?;
        let value = self.force_cell(cell)?;
        Ok(self.export(value))
    }
    fn global_cell(&self, name: &GlobalName) -> Result<CellId, Outcome> {
        if self.abandoned {
            return Err(Outcome::Abandoned);
        }
        self.compiler
            .global_index
            .get(&Global::Value(name.clone()))
            .map(|index| self.compiler.global_cells[*index as usize])
            .ok_or_else(|| Outcome::UnknownGlobal(name.clone()))
    }
    /// Force `cell` and translate the way the machine stopped.
    fn force_cell(&mut self, cell: CellId) -> Result<V, Outcome> {
        if self.abandoned {
            return Err(Outcome::Abandoned);
        }
        self.evaluate_cell(cell)
            .map_err(|fault| self.outcome(fault))
    }
    fn outcome(&mut self, fault: eval::Fault) -> Outcome {
        match fault {
            eval::Fault::Runtime(error) => {
                Outcome::Runtime(self.heap.errors[error as usize].clone())
            }
            eval::Fault::Budget => {
                self.abandoned = true;
                Outcome::BudgetExhausted
            }
            eval::Fault::Cancelled => {
                self.abandoned = true;
                Outcome::Cancelled
            }
        }
    }
    /// Run the IO action `name`. Each call runs the action again.
    pub fn run(&mut self, name: &GlobalName, host: &mut dyn IoHandler) -> Result<(), Outcome> {
        let cell = self.global_cell(name)?;
        let mut action = self.force_cell(cell)?;
        let root = self.global_origin(name);
        let mut continuations: Vec<CellId> = vec![];
        loop {
            self.tick().map_err(|fault| self.outcome(fault))?;
            let V::Io(io) = action else {
                return Err(self.runtime(
                    RuntimeErrorKind::InvalidCore("runner expected an IO action".into()),
                    root,
                ));
            };
            let (io, node) = self.heap.ios[io as usize];
            let origin = self.code.exprs[node as usize];
            let result = match io {
                heap::Io::Bind(first, then) => {
                    continuations.push(then);
                    action = self.force_cell(first)?;
                    continue;
                }
                heap::Io::Pure(value) => value,
                heap::Io::PutLine(text) => {
                    let V::Str(text) = self.force_cell(text)? else {
                        return Err(self.runtime(
                            RuntimeErrorKind::InvalidCore("putStrLn argument".into()),
                            origin,
                        ));
                    };
                    host.put_line(&self.heap.strs[text as usize])
                        .map_err(|e| self.runtime(RuntimeErrorKind::Io(e), origin))?;
                    self.heap.cell(Cell::Done(V::Unit))
                }
                heap::Io::GetLine => {
                    let text = host
                        .get_line()
                        .map_err(|e| self.runtime(RuntimeErrorKind::Io(e), origin))?
                        .ok_or_else(|| self.runtime(RuntimeErrorKind::EndOfInput, origin))?;
                    self.charge(text.len())
                        .map_err(|fault| self.outcome(fault))?;
                    let text = self.heap.string(text.into());
                    self.heap.cell(Cell::Done(text))
                }
            };
            match continuations.pop() {
                Some(then) => {
                    let function = self.force_cell(then)?;
                    action = self
                        .apply_cell(function, result, node)
                        .map_err(|fault| self.outcome(fault))?;
                }
                None => return Ok(()),
            }
        }
    }
    /// The expression that is the body of global `name`.
    fn global_origin(&self, name: &GlobalName) -> u32 {
        let index = self.compiler.global_index[&Global::Value(name.clone())];
        self.compiler.global_roots[index as usize].0 as u32
    }
    fn runtime(&self, kind: RuntimeErrorKind, expression: u32) -> Outcome {
        Outcome::Runtime(RuntimeError {
            kind,
            origin: self.program.expressions[expression as usize].origin,
            trace: vec![],
        })
    }
}

/// The table from an expression to the cell that every use of it shares.
type Shared = HashMap<ExprId, CellId, std::hash::BuildHasherDefault<IdHasher>>;

/// A hasher for one expression ID. The IDs are small integers, so one
/// multiplication spreads them.
#[derive(Default)]
struct IdHasher(u64);
impl std::hash::Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }
    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0 ^ word)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(26);
    }
    fn write_u32(&mut self, word: u32) {
        self.write_u64(u64::from(word));
    }
    fn write_usize(&mut self, word: usize) {
        self.write_u64(word as u64);
    }
}
