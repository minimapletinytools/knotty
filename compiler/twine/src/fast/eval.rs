//! The machine of a `fast::Session`: a loop over `code::Node`s that keeps its
//! continuation in `Frame`s on a vector.
use super::code::{Lam, Node, NodeId, Pat, PatId};
use super::heap::{Block, Cell, CellId, Env, Partial, Text, V};
use super::Session;
use crate::machine::{RuntimeError, RuntimeErrorKind};
use crate::primitive::Prim;
use knot_core::{Field, Literal};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

/// The number of steps between two checks of `Limits::cancellation` and
/// `Limits::heap_entries`.
pub(super) const QUANTUM: u32 = 1024;

/// What the machine does next: evaluate a node in a frame, or hand a value
/// to the frame on top of the stack.
pub(super) enum Ctl {
    Eval(NodeId, Env),
    Ret(V),
}
/// The reason the machine stopped without a value.
#[derive(Clone, Copy, Debug)]
pub(super) enum Fault {
    /// An index into `Heap::errors`.
    Runtime(u32),
    Budget,
    Cancelled,
}
pub(super) type Step = Result<Ctl, Fault>;

/// What the machine does with the value it has just computed. A frame that
/// names a node continues that node; `Session::ret` says how.
#[derive(Clone, Copy)]
pub(super) enum Frame {
    /// Store the value in this cell.
    Update(CellId),
    /// The value is the function of an `App` node.
    Call { node: NodeId, env: Env },
    /// Apply the value to the cells of `block` from index `from` on.
    Apply { block: Block, from: u32, node: NodeId },
    Prim1 { node: NodeId },
    /// The value is the first argument of a `Prim2` node.
    Prim2A { node: NodeId, env: Env },
    /// The value is the second argument. The first is on `State::vals`.
    Prim2B { node: NodeId },
    /// The value is argument `at` of a `PrimN` node. The arguments before
    /// it are on `State::vals`.
    PrimN { node: NodeId, env: Env, at: u32 },
    /// The value is argument `at` of `prim`, which takes the cells of
    /// `block`. The arguments before it are on `State::vals`.
    PrimCells { prim: Prim, at: u8, block: Block, node: NodeId },
    /// The value is argument `at` of host function `host`, which takes the
    /// cells of `block`. The arguments before it are on `State::vals`.
    HostCells { host: u32, at: u32, block: Block, node: NodeId },
    /// The value is the scrutinee of a `Case` node.
    Case { node: NodeId, env: Env },
    /// The value belongs to a cell that arm `arm` of a `Case` node needed.
    /// `root` is the cell of the scrutinee.
    Match { node: NodeId, env: Env, arm: u16, root: CellId },
    Select { node: NodeId },
    RecordUpdate { node: NodeId, env: Env },
    /// The value is a field of the `Ratio` in `block`, which
    /// `primRationalToFloat` converts.
    Ratio { block: Block, node: NodeId },
    /// The value is an element of the list that `primStringConcat` joins.
    /// `tail` is the rest of the list. The text so far is on
    /// `State::buffers`.
    ConcatHead { tail: CellId, node: NodeId },
    /// The value is the rest of that list.
    ConcatTail { node: NodeId },
}

/// The expression of a row site and the cells of the locals it reads. The
/// expression and not the compiled node names the site, so that the rows of
/// a site outlive the code of a body that a kept session compiles again.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct RowKey {
    pub site: u32,
    pub cells: [CellId; 4],
}

#[derive(Default)]
pub(super) struct State {
    pub(super) stack: Vec<Frame>,
    pub(super) vals: Vec<V>,
    pub(super) buffers: Vec<String>,
    /// The steps left of the current grant, and the size of the grant.
    fuel: u32,
    grant: u32,
    /// The steps charged outside the current grant.
    charged: u64,
    /// For each `Node::SelectCell`, the cell of the field or 0.
    pub(super) caches: Vec<CellId>,
    /// For each `Node::Select`, the layout it last saw plus one and the
    /// index of the field in that layout.
    pub(super) sites: Vec<(u32, u32)>,
    pub(super) rows: HashMap<RowKey, CellId, std::hash::BuildHasherDefault<super::IdHasher>>,
}
impl State {
    pub(super) fn steps(&self) -> u64 {
        self.charged + u64::from(self.grant - self.fuel)
    }
    pub(super) fn new_cache(&mut self) -> u32 {
        self.caches.push(0);
        self.caches.len() as u32 - 1
    }
    pub(super) fn new_site(&mut self) -> u32 {
        self.sites.push((0, 0));
        self.sites.len() as u32 - 1
    }
    /// Panic if the machine is in the middle of an evaluation.
    pub(super) fn assert_idle(&self) {
        assert!(
            self.stack.is_empty() && self.vals.is_empty() && self.buffers.is_empty(),
            "the machine is evaluating"
        );
    }
    /// Count the steps of the next run from zero.
    pub(super) fn restart_steps(&mut self) {
        self.charged = 0;
        self.fuel = 0;
        self.grant = 0;
    }
}

enum Matched {
    Yes,
    No,
    /// The pattern needs the value of this cell, which is not evaluated.
    Need(CellId),
}

impl Session {
    /// Evaluate `cell` to weak head normal form.
    pub(super) fn evaluate_cell(&mut self, cell: CellId) -> Result<V, Fault> {
        let start = self.enter(cell);
        self.run_machine(start)
    }
    /// Apply `function` to `argument`. An error has the origin of `node`.
    pub(super) fn apply_cell(
        &mut self,
        function: V,
        argument: CellId,
        node: NodeId,
    ) -> Result<V, Fault> {
        let block = self.heap.block_of(&[argument]);
        let start = self.apply(function, block, 0, node);
        self.run_machine(start)
    }
    fn run_machine(&mut self, start: Step) -> Result<V, Fault> {
        let result = match start {
            Ok(ctl) => self.run_loop(ctl),
            Err(fault) => Err(fault),
        };
        if let Err(fault) = result {
            // Every cell that was waiting for the value has the error.
            if let Fault::Runtime(error) = fault {
                for frame in &self.machine.stack {
                    if let Frame::Update(cell) = frame {
                        self.heap.cells[*cell as usize] = Cell::Failed(error);
                    }
                }
            }
            self.machine.stack.clear();
            self.machine.vals.clear();
            self.machine.buffers.clear();
        }
        result
    }
    fn run_loop(&mut self, mut ctl: Ctl) -> Result<V, Fault> {
        loop {
            if self.machine.fuel == 0 {
                self.refuel()?;
            }
            self.machine.fuel -= 1;
            ctl = match ctl {
                Ctl::Eval(node, env) => self.eval(node, env)?,
                Ctl::Ret(value) => match self.machine.stack.pop() {
                    None => return Ok(value),
                    Some(frame) => self.ret(frame, value)?,
                },
            };
        }
    }
    /// Charge one step outside the machine loop.
    pub(super) fn tick(&mut self) -> Result<(), Fault> {
        if self.machine.fuel == 0 {
            self.refuel()?;
        }
        self.machine.fuel -= 1;
        Ok(())
    }
    /// Check the limits and grant the machine its next steps.
    #[cold]
    fn refuel(&mut self) -> Result<(), Fault> {
        self.machine.charged += u64::from(self.machine.grant);
        self.machine.grant = 0;
        if self.limits.cancellation.load(Ordering::Relaxed) {
            return Err(Fault::Cancelled);
        }
        let left = self.limits.steps.saturating_sub(self.machine.charged);
        if left == 0 || self.heap_entries() > self.limits.heap_entries {
            return Err(Fault::Budget);
        }
        self.machine.grant = left.min(u64::from(QUANTUM)) as u32;
        self.machine.fuel = self.machine.grant;
        Ok(())
    }
    /// Charge `bytes` steps for a string or an `Integer` of that size.
    pub(super) fn charge(&mut self, bytes: usize) -> Result<(), Fault> {
        if bytes > self.limits.primitive_bytes {
            return Err(Fault::Budget);
        }
        self.machine.charged += bytes as u64;
        if self.machine.steps() > self.limits.steps {
            return Err(Fault::Budget);
        }
        Ok(())
    }
    /// Charge `work` steps before an operation that cannot be interrupted.
    pub(super) fn charge_work(&mut self, work: u64) -> Result<(), Fault> {
        if work > self.limits.steps.saturating_sub(self.machine.steps()) {
            return Err(Fault::Budget);
        }
        self.machine.charged += work;
        Ok(())
    }
    /// Record a runtime error at the expression of `node`.
    pub(super) fn fail(&mut self, kind: RuntimeErrorKind, node: NodeId) -> Fault {
        let expression = self.code.exprs[node as usize];
        self.heap.errors.push(RuntimeError {
            kind,
            origin: self.program.expressions[expression as usize].origin,
            trace: vec![],
        });
        Fault::Runtime(self.heap.errors.len() as u32 - 1)
    }
    pub(super) fn invalid(&mut self, message: &str, node: NodeId) -> Fault {
        self.fail(RuntimeErrorKind::InvalidCore(message.into()), node)
    }
    #[inline(always)]
    fn suspend(&mut self, node: NodeId, env: Env) -> CellId {
        self.stats.cells += 1;
        self.heap.cell(Cell::Delayed(node, env))
    }

    /// Start to evaluate `cell`, or return its value.
    #[inline(always)]
    pub(super) fn enter(&mut self, cell: CellId) -> Step {
        match self.heap.cells[cell as usize] {
            Cell::Done(value) => Ok(Ctl::Ret(value)),
            Cell::Delayed(node, env) => {
                self.heap.cells[cell as usize] = Cell::Evaluating(node);
                self.machine.stack.push(Frame::Update(cell));
                Ok(Ctl::Eval(node, env))
            }
            _ => self.enter_other(cell),
        }
    }
    fn enter_other(&mut self, cell: CellId) -> Step {
        match self.heap.cells[cell as usize] {
            Cell::Done(_) | Cell::Delayed(..) => unreachable!("`enter` handles these"),
            Cell::Global(index) => {
                let (node, slots) = self.global_code(index);
                let env = match slots {
                    0 => 0,
                    slots => self.heap.frame(0, slots),
                };
                self.heap.cells[cell as usize] = Cell::Evaluating(node);
                self.machine.stack.push(Frame::Update(cell));
                Ok(Ctl::Eval(node, env))
            }
            Cell::Evaluating(node) => Err(self.fail(RuntimeErrorKind::Loop, node)),
            Cell::Failed(super::heap::UNBOUND) => Err(self.invalid("unbound local", 0)),
            Cell::Failed(error) => Err(Fault::Runtime(error)),
            Cell::DecimalPart(decimal, part) => {
                let literal = self.heap.decimals[decimal as usize].literal.clone();
                let power = literal.exponent().magnitude().to_u32_digits();
                let power = match power.as_slice() {
                    [] => 0,
                    [p] if *p <= self.limits.decimal_power => *p,
                    _ => return Err(Fault::Budget),
                };
                let bytes = (literal
                    .significand()
                    .bits()
                    .saturating_add(u64::from(power) * 4))
                .div_ceil(8) as usize
                    + 1;
                self.charge(bytes)?;
                self.charge_work((bytes as u64).saturating_mul(bytes as u64))?;
                let (n, d) = literal
                    .rational_parts(power)
                    .expect("checked expansion bound");
                let fields = self.heap.decimals[decimal as usize].fields;
                let parts = [self.heap.integer(n), self.heap.integer(d)];
                for (index, value) in parts.into_iter().enumerate() {
                    let field = self.heap.field(fields, index as u32);
                    self.heap.cells[field as usize] = Cell::Done(value);
                }
                Ok(Ctl::Ret(parts[part as usize]))
            }
            Cell::Text(text) => {
                let value = self.text_list(text)?;
                self.heap.cells[cell as usize] = Cell::Done(value);
                Ok(Ctl::Ret(value))
            }
        }
    }
    /// Produce the next element of the list of strings `text`.
    pub(super) fn text_list(&mut self, text: u32) -> Result<V, Fault> {
        let nil = V::Ctor(self.code.prelude.nil, 0);
        let Text {
            source,
            separator,
            offset,
        } = &self.heap.texts[text as usize];
        let Some(offset) = *offset else {
            return Ok(nil);
        };
        let (end, next) = match separator {
            Some(separator) => match source[offset..].find(separator.as_ref()) {
                Some(index) => (offset + index, Some(offset + index + separator.len())),
                None => (source.len(), None),
            },
            None => match source[offset..].chars().next() {
                Some(c) => (offset + c.len_utf8(), Some(offset + c.len_utf8())),
                None => return Ok(nil),
            },
        };
        let (source, separator) = (source.clone(), separator.clone());
        self.charge(end - offset)?;
        let head = self.heap.string(source[offset..end].into());
        let head = self.heap.cell(Cell::Done(head));
        self.heap.texts.push(Text {
            source,
            separator,
            offset: next,
        });
        let tail = self.heap.cell(Cell::Text(self.heap.texts.len() as u32 - 1));
        let block = self.heap.block_of(&[head, tail]);
        Ok(V::Ctor(self.code.prelude.cons, block))
    }

    /// Return a cell for `node` in `env` without evaluating the node.
    #[inline(always)]
    fn delay(&mut self, node: NodeId, env: Env) -> CellId {
        match self.code.nodes[node as usize] {
            Node::Local { depth, slot } => match self.heap.slot(env, depth, slot) {
                // A binding of a recursive `let` can name a later binding,
                // whose slot has no cell yet.
                0 => self.suspend(node, env),
                cell => cell,
            },
            Node::Cell(cell) => cell,
            Node::Const(constant) => self.code.consts[constant as usize].1,
            Node::Lam(lam) => self.heap.cell(Cell::Done(V::Closure(lam, env))),
            Node::Row(site) => self.row(site, env),
            _ => self.suspend(node, env),
        }
    }
    /// Return the cell that every use of row site `site` with the cells
    /// that `env` binds to its locals shares.
    fn row(&mut self, site: u32, env: Env) -> CellId {
        let row = self.code.rows[site as usize];
        let mut key = RowKey {
            site: self.code.exprs[row.node as usize],
            cells: [0; 4],
        };
        for (cell, (depth, slot)) in key.cells.iter_mut().zip(&row.free[..row.len as usize]) {
            *cell = self.heap.slot(env, *depth, *slot);
            if *cell == 0 {
                return self.suspend(row.node, env);
            }
        }
        if let Some(cell) = self.machine.rows.get(&key) {
            self.stats.row_hits += 1;
            return *cell;
        }
        let cell = self.suspend(row.node, env);
        self.stats.row_cells += 1;
        self.machine.rows.insert(key, cell);
        cell
    }
    /// Allocate a block with a cell for each node of `lists[args..][..len]`.
    #[inline(always)]
    fn delay_block(&mut self, args: u32, len: u32, env: Env) -> Block {
        let block = self.heap.block(len);
        for index in 0..len {
            let cell = self.delay(self.code.lists[(args + index) as usize], env);
            self.heap.words[(block + 1 + index) as usize] = cell;
        }
        block
    }
    /// The cell that already holds the value of `node` in `env`, or 0.
    fn known_cell(&self, node: NodeId, env: Env) -> CellId {
        match self.code.nodes[node as usize] {
            Node::Local { depth, slot } => self.heap.slot(env, depth, slot),
            Node::Cell(cell) => cell,
            Node::Const(constant) => self.code.consts[constant as usize].1,
            _ => 0,
        }
    }

    /// Return the value of `node` if computing it needs no frame: every
    /// cell it reads is evaluated and every primitive it calls is total.
    #[inline(always)]
    fn quick(&self, node: NodeId, env: Env) -> Option<V> {
        self.quick_to(node, env, 3)
    }
    /// `quick` for at most `nesting` levels of nodes inside `node`.
    fn quick_to(&self, node: NodeId, env: Env, nesting: u32) -> Option<V> {
        match self.code.nodes[node as usize] {
            Node::Const(constant) => Some(self.code.consts[constant as usize].0),
            Node::Local { depth, slot } => {
                match self.heap.cells[self.heap.slot(env, depth, slot) as usize] {
                    Cell::Done(value) => Some(value),
                    _ => None,
                }
            }
            Node::Cell(cell) => match self.heap.cells[cell as usize] {
                Cell::Done(value) => Some(value),
                _ => None,
            },
            Node::Lam(lam) => Some(V::Closure(lam, env)),
            Node::Prim2 { prim, a, b } if nesting > 0 => {
                let a = self.quick_to(a, env, nesting - 1)?;
                let b = self.quick_to(b, env, nesting - 1)?;
                self.arith2(prim, a, b)
            }
            Node::Prim1 { prim, a } if nesting > 0 => {
                let a = self.quick_to(a, env, nesting - 1)?;
                arith1(prim, a)
            }
            Node::Select { base, site, .. } if nesting > 0 => {
                let V::Record(layout, block) = self.quick_to(base, env, nesting - 1)? else {
                    return None;
                };
                let (seen, index) = self.machine.sites[site as usize];
                if seen != layout + 1 {
                    return None;
                }
                match self.heap.cells[self.heap.field(block, index) as usize] {
                    Cell::Done(value) => Some(value),
                    _ => None,
                }
            }
            Node::SelectCell { cache, .. } => {
                match self.heap.cells[self.machine.caches[cache as usize] as usize] {
                    Cell::Done(value) => Some(value),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    #[inline(always)]
    pub(super) fn boolean(&self, b: bool) -> V {
        V::Ctor(
            if b {
                self.code.prelude.true_
            } else {
                self.code.prelude.false_
            },
            0,
        )
    }
    pub(super) fn ordering(&self, o: std::cmp::Ordering) -> V {
        let prelude = &self.code.prelude;
        V::Ctor(
            match o {
                std::cmp::Ordering::Less => prelude.lt,
                std::cmp::Ordering::Equal => prelude.eq,
                std::cmp::Ordering::Greater => prelude.gt,
            },
            0,
        )
    }
    /// The result of a binary primitive on `Float`s or `Int`s that cannot
    /// fail, or `None` for any other primitive or argument.
    #[inline(always)]
    fn arith2(&self, prim: Prim, a: V, b: V) -> Option<V> {
        Some(match (a, b) {
            (V::Float(a), V::Float(b)) => match prim {
                Prim::FloatAdd => V::Float(a + b),
                Prim::FloatSub => V::Float(a - b),
                Prim::FloatMul => V::Float(a * b),
                Prim::FloatDiv => V::Float(a / b),
                Prim::FloatEq => self.boolean(a == b),
                Prim::FloatLt => self.boolean(a < b),
                Prim::FloatLe => self.boolean(a <= b),
                Prim::FloatGt => self.boolean(a > b),
                Prim::FloatGe => self.boolean(a >= b),
                _ => return None,
            },
            (V::Int(a), V::Int(b)) => match prim {
                Prim::IntAdd => V::Int(a.wrapping_add(b)),
                Prim::IntSub => V::Int(a.wrapping_sub(b)),
                Prim::IntMul => V::Int(a.wrapping_mul(b)),
                Prim::IntEq => self.boolean(a == b),
                Prim::IntCompare => self.ordering(a.cmp(&b)),
                _ => return None,
            },
            _ => return None,
        })
    }

    #[inline(always)]
    fn eval(&mut self, node: NodeId, env: Env) -> Step {
        match self.code.nodes[node as usize] {
            Node::Const(constant) => Ok(Ctl::Ret(self.code.consts[constant as usize].0)),
            Node::Local { depth, slot } => {
                let cell = self.heap.slot(env, depth, slot);
                self.enter(cell)
            }
            Node::Cell(cell) => self.enter(cell),
            Node::Lam(lam) => Ok(Ctl::Ret(V::Closure(lam, env))),
            Node::App { function, .. } => match self.quick(function, env) {
                Some(function) => self.call(function, node, env),
                None => {
                    self.machine.stack.push(Frame::Call { node, env });
                    Ok(Ctl::Eval(function, env))
                }
            },
            Node::Prim1 { prim, a } => match self.quick(a, env) {
                Some(a) => self.prim1(prim, a, node),
                None => {
                    self.machine.stack.push(Frame::Prim1 { node });
                    Ok(Ctl::Eval(a, env))
                }
            },
            Node::Prim2 { prim, a, b } => {
                let Some(x) = self.quick(a, env) else {
                    self.machine.stack.push(Frame::Prim2A { node, env });
                    return Ok(Ctl::Eval(a, env));
                };
                let Some(y) = self.quick(b, env) else {
                    self.machine.vals.push(x);
                    self.machine.stack.push(Frame::Prim2B { node });
                    return Ok(Ctl::Eval(b, env));
                };
                self.prim2(prim, x, y, node)
            }
            Node::PrimN { args, .. } => {
                self.machine.stack.push(Frame::PrimN { node, env, at: 0 });
                Ok(Ctl::Eval(self.code.lists[args as usize], env))
            }
            Node::Prim0(prim) => self.prim_cells(prim, 0, 0, node),
            Node::Host0(host) => self.host_call(host, &[], node),
            Node::Construct { ctor, args, len } => {
                let block = self.delay_block(args, len, env);
                Ok(Ctl::Ret(V::Ctor(ctor, block)))
            }
            Node::Tuple { args, len } => {
                let block = self.delay_block(args, len, env);
                Ok(Ctl::Ret(V::Tuple(block)))
            }
            Node::Record { layout, args } => {
                let len = self.code.layouts[layout as usize].fields.len() as u32;
                let block = self.delay_block(args, len, env);
                Ok(Ctl::Ret(V::Record(layout, block)))
            }
            Node::RecordUpdate { base, .. } => match self.quick(base, env) {
                Some(base) => self.record_update(base, node, env),
                None => {
                    self.machine.stack.push(Frame::RecordUpdate { node, env });
                    Ok(Ctl::Eval(base, env))
                }
            },
            Node::Let {
                bindings,
                len,
                body,
            } => {
                for index in bindings..bindings + len {
                    let (slot, binding) = self.code.lets[index as usize];
                    // Suspend a local here: its slot can still be unbound,
                    // and `delay` would read it.
                    let cell = match self.code.nodes[binding as usize] {
                        Node::Local { .. } => self.suspend(binding, env),
                        _ => self.delay(binding, env),
                    };
                    self.heap.set_slot(env, slot, cell);
                }
                Ok(Ctl::Eval(body, env))
            }
            Node::Case {
                scrutinee, strict, ..
            } => {
                if strict {
                    match self.quick(scrutinee, env) {
                        Some(value) => self.matching(node, env, 0, Some(value), 0),
                        None => {
                            self.machine.stack.push(Frame::Case { node, env });
                            Ok(Ctl::Eval(scrutinee, env))
                        }
                    }
                } else {
                    let cell = self.delay(scrutinee, env);
                    self.matching(node, env, 0, None, cell)
                }
            }
            Node::Select { base, .. } | Node::SelectIndex { base, .. } => {
                match self.quick(base, env) {
                    Some(base) => self.select(base, node),
                    None => {
                        self.machine.stack.push(Frame::Select { node });
                        Ok(Ctl::Eval(base, env))
                    }
                }
            }
            Node::SelectCell { cell, cache, .. } => {
                match self.machine.caches[cache as usize] {
                    0 => {
                        self.machine.stack.push(Frame::Select { node });
                        self.enter(cell)
                    }
                    field => self.enter(field),
                }
            }
            Node::Row(site) => Ok(Ctl::Eval(self.code.rows[site as usize].node, env)),
            Node::Fail(kind) => {
                let kind = self.code.fails[kind as usize].clone();
                Err(self.fail(kind, node))
            }
        }
    }

    #[inline(always)]
    fn ret(&mut self, frame: Frame, value: V) -> Step {
        match frame {
            Frame::Update(cell) => {
                self.heap.cells[cell as usize] = Cell::Done(value);
                Ok(Ctl::Ret(value))
            }
            Frame::Call { node, env } => self.call(value, node, env),
            Frame::Apply { block, from, node } => self.apply(value, block, from, node),
            Frame::Prim1 { node } => {
                let Node::Prim1 { prim, .. } = self.code.nodes[node as usize] else {
                    unreachable!("the frame of a `Prim1` node")
                };
                self.prim1(prim, value, node)
            }
            Frame::Prim2A { node, env } => {
                let Node::Prim2 { prim, b, .. } = self.code.nodes[node as usize] else {
                    unreachable!("the frame of a `Prim2` node")
                };
                match self.quick(b, env) {
                    Some(y) => self.prim2(prim, value, y, node),
                    None => {
                        self.machine.vals.push(value);
                        self.machine.stack.push(Frame::Prim2B { node });
                        Ok(Ctl::Eval(b, env))
                    }
                }
            }
            Frame::Prim2B { node } => {
                let Node::Prim2 { prim, .. } = self.code.nodes[node as usize] else {
                    unreachable!("the frame of a `Prim2` node")
                };
                let x = self.machine.vals.pop().expect("the first argument");
                self.prim2(prim, x, value, node)
            }
            Frame::PrimN { node, env, at } => {
                let Node::PrimN { prim, args, len } = self.code.nodes[node as usize] else {
                    unreachable!("the frame of a `PrimN` node")
                };
                self.machine.vals.push(value);
                if at + 1 < len {
                    self.machine.stack.push(Frame::PrimN {
                        node,
                        env,
                        at: at + 1,
                    });
                    return Ok(Ctl::Eval(self.code.lists[(args + at + 1) as usize], env));
                }
                self.prim_values(prim, node)
            }
            Frame::PrimCells {
                prim,
                at,
                block,
                node,
            } => {
                self.machine.vals.push(value);
                self.prim_cells(prim, block, u32::from(at) + 1, node)
            }
            Frame::HostCells {
                host,
                at,
                block,
                node,
            } => {
                self.machine.vals.push(value);
                self.host_cells(host, block, at + 1, node)
            }
            Frame::Case { node, env } => self.matching(node, env, 0, Some(value), 0),
            Frame::Match {
                node,
                env,
                arm,
                root,
            } => self.matching(node, env, arm, None, root),
            Frame::Select { node } => self.select(value, node),
            Frame::RecordUpdate { node, env } => self.record_update(value, node, env),
            Frame::Ratio { block, node } => self.ratio_to_float(block, node),
            Frame::ConcatHead { tail, node } => {
                self.concat_piece(value, node)?;
                match self.heap.cells[tail as usize] {
                    Cell::Done(list) => self.concat(list, node),
                    _ => {
                        self.machine.stack.push(Frame::ConcatTail { node });
                        self.enter(tail)
                    }
                }
            }
            Frame::ConcatTail { node } => self.concat(value, node),
        }
    }

    /// Call `function` with the arguments of the `App` node `node`.
    #[inline(always)]
    fn call(&mut self, function: V, node: NodeId, env: Env) -> Step {
        let Node::App { args, len, .. } = self.code.nodes[node as usize] else {
            unreachable!("the frame of an `App` node")
        };
        if let V::Closure(lam, captured) = function {
            let Lam { arity, slots, body } = self.code.lams[lam as usize];
            if arity == len {
                let frame = self.heap.frame(captured, slots);
                for index in 0..len {
                    let cell = self.delay(self.code.lists[(args + index) as usize], env);
                    self.heap.words[(frame + 1 + index) as usize] = cell;
                }
                return Ok(Ctl::Eval(body, frame));
            }
        }
        let block = self.delay_block(args, len, env);
        self.apply(function, block, 0, node)
    }
    /// Apply `function` to the cells of `block` from index `from` on. There
    /// is at least one.
    fn apply(&mut self, function: V, block: Block, from: u32, node: NodeId) -> Step {
        let supplied = self.heap.len(block) - from;
        let arity = match function {
            V::Closure(lam, _) => self.code.lams[lam as usize].arity,
            V::Prim(prim) => prim.arity() as u32,
            V::CtorFn(_, arity) => arity,
            V::Host(host) => self.code.hosts[host as usize].1,
            V::Partial(partial) => {
                // Apply the function of the partial application to its
                // arguments followed by these.
                let Partial {
                    function,
                    arguments,
                } = self.heap.partials[partial as usize];
                let before = self.heap.len(arguments);
                let merged = self.heap.block(before + supplied);
                for index in 0..before {
                    self.heap.words[(merged + 1 + index) as usize] =
                        self.heap.field(arguments, index);
                }
                for index in 0..supplied {
                    self.heap.words[(merged + 1 + before + index) as usize] =
                        self.heap.field(block, from + index);
                }
                return self.apply(function, merged, 0, node);
            }
            _ => return Err(self.invalid("application of non-function", node)),
        };
        if supplied < arity {
            let arguments = self.tail_block(block, from, supplied);
            self.heap.partials.push(Partial {
                function,
                arguments,
            });
            return Ok(Ctl::Ret(V::Partial(self.heap.partials.len() as u32 - 1)));
        }
        if supplied > arity {
            self.machine.stack.push(Frame::Apply {
                block,
                from: from + arity,
                node,
            });
        }
        match function {
            V::Closure(lam, captured) => {
                let Lam { slots, body, .. } = self.code.lams[lam as usize];
                let frame = self.heap.frame(captured, slots);
                for index in 0..arity {
                    self.heap.words[(frame + 1 + index) as usize] =
                        self.heap.field(block, from + index);
                }
                Ok(Ctl::Eval(body, frame))
            }
            V::CtorFn(ctor, _) => {
                let fields = self.tail_block(block, from, arity);
                Ok(Ctl::Ret(V::Ctor(ctor, fields)))
            }
            V::Prim(prim) => {
                let arguments = self.tail_block(block, from, arity);
                self.prim_cells(prim, arguments, 0, node)
            }
            V::Host(host) => {
                let arguments = self.tail_block(block, from, arity);
                self.host_cells(host, arguments, 0, node)
            }
            _ => unreachable!("`arity` returned for the other values"),
        }
    }
    /// Return a block of the `len` cells of `block` from index `from` on.
    fn tail_block(&mut self, block: Block, from: u32, len: u32) -> Block {
        if from == 0 && self.heap.len(block) == len {
            return block;
        }
        let tail = self.heap.block(len);
        for index in 0..len {
            self.heap.words[(tail + 1 + index) as usize] = self.heap.field(block, from + index);
        }
        tail
    }
    /// Call `prim` with the cells of `block`. A strict primitive takes the
    /// values of the cells: the first `at` are on `State::vals` already.
    fn prim_cells(&mut self, prim: Prim, block: Block, at: u32, node: NodeId) -> Step {
        if !prim.strict() {
            return self.prim_lazy(prim, block, node);
        }
        let arity = prim.arity() as u32;
        for index in at..arity {
            let cell = self.heap.field(block, index);
            match self.heap.cells[cell as usize] {
                Cell::Done(value) => self.machine.vals.push(value),
                _ => {
                    self.machine.stack.push(Frame::PrimCells {
                        prim,
                        at: index as u8,
                        block,
                        node,
                    });
                    return self.enter(cell);
                }
            }
        }
        self.prim_values(prim, node)
    }
    /// Call `prim` with the values on top of `State::vals`.
    fn prim_values(&mut self, prim: Prim, node: NodeId) -> Step {
        let mut arguments = [V::Unit; 3];
        let arity = prim.arity();
        let start = self.machine.vals.len() - arity;
        arguments[..arity].copy_from_slice(&self.machine.vals[start..]);
        self.machine.vals.truncate(start);
        self.prim_exec(prim, arguments, node)
    }
    #[inline(always)]
    fn prim1(&mut self, prim: Prim, a: V, node: NodeId) -> Step {
        match arith1(prim, a) {
            Some(value) => Ok(Ctl::Ret(value)),
            None => self.prim_exec(prim, [a, V::Unit, V::Unit], node),
        }
    }
    #[inline(always)]
    fn prim2(&mut self, prim: Prim, a: V, b: V, node: NodeId) -> Step {
        match self.arith2(prim, a, b) {
            Some(value) => Ok(Ctl::Ret(value)),
            None => self.prim_exec(prim, [a, b, V::Unit], node),
        }
    }

    /// Match the scrutinee of the `Case` node `node` against its arms from
    /// arm `arm` on, and continue with the body of the first that matches.
    /// `value` is the value of the scrutinee if the caller has it, and
    /// `cell` is the cell of the scrutinee or 0 if it has none yet.
    fn matching(
        &mut self,
        node: NodeId,
        env: Env,
        arm: u16,
        value: Option<V>,
        mut cell: CellId,
    ) -> Step {
        let Node::Case {
            scrutinee,
            arms,
            len,
            ..
        } = self.code.nodes[node as usize]
        else {
            unreachable!("the frame of a `Case` node")
        };
        for arm in arm..len {
            let (pattern, body) = self.code.arms[arms as usize + arm as usize];
            if cell == 0
                && matches!(
                    self.code.pats[pattern as usize],
                    Pat::Bind(_) | Pat::As(..)
                )
            {
                cell = self.root_cell(scrutinee, env, value);
            }
            match self.matches(pattern, value, cell, env)? {
                Matched::Yes => return Ok(Ctl::Eval(body, env)),
                Matched::No => {}
                Matched::Need(needed) => {
                    if cell == 0 {
                        cell = self.root_cell(scrutinee, env, value);
                    }
                    self.machine.stack.push(Frame::Match {
                        node,
                        env,
                        arm,
                        root: cell,
                    });
                    return self.enter(needed);
                }
            }
        }
        Err(self.fail(RuntimeErrorKind::NonExhaustive, node))
    }
    /// A cell that holds `value`, the value of `scrutinee` in `env`.
    fn root_cell(&mut self, scrutinee: NodeId, env: Env, value: Option<V>) -> CellId {
        match self.known_cell(scrutinee, env) {
            0 => self
                .heap
                .cell(Cell::Done(value.expect("a scrutinee without a cell has a value"))),
            cell => cell,
        }
    }
    /// Match `pattern` against `value`, or against the value of `cell` when
    /// `value` is `None`, and bind its locals in `env`.
    fn matches(
        &mut self,
        pattern: PatId,
        value: Option<V>,
        cell: CellId,
        env: Env,
    ) -> Result<Matched, Fault> {
        let pattern = self.code.pats[pattern as usize];
        match pattern {
            Pat::Wild => return Ok(Matched::Yes),
            Pat::Bind(slot) => {
                self.heap.set_slot(env, slot, cell);
                return Ok(Matched::Yes);
            }
            Pat::As(slot, inner) => {
                self.heap.set_slot(env, slot, cell);
                return self.matches(inner, value, cell, env);
            }
            _ => {}
        }
        let value = match value {
            Some(value) => value,
            None => match self.heap.cells[cell as usize] {
                Cell::Done(value) => value,
                Cell::Failed(error) => return Err(Fault::Runtime(error)),
                _ => return Ok(Matched::Need(cell)),
            },
        };
        let (patterns, len, fields) = match (pattern, value) {
            (Pat::Lit(literal), value) => {
                let same = match (&self.code.literals[literal as usize], value) {
                    (Literal::Float(a), V::Float(b)) => *a == b,
                    (Literal::Int(a), V::Int(b)) => *a == b,
                    (Literal::Integer(a), V::Integer(b)) => *a == self.heap.ints[b as usize],
                    (Literal::String(a), V::Str(b)) => **a == *self.heap.strs[b as usize],
                    (Literal::Unit, V::Unit) => true,
                    _ => false,
                };
                return Ok(if same { Matched::Yes } else { Matched::No });
            }
            (Pat::Ctor { ctor, args, len }, V::Ctor(found, fields)) if ctor == found => {
                (args, len, fields)
            }
            (Pat::Ctor { ctor, args, len }, V::Decimal(decimal))
                if ctor == self.code.prelude.ratio =>
            {
                (args, len, self.heap.decimals[decimal as usize].fields)
            }
            (Pat::Tuple { args, len }, V::Tuple(fields)) => (args, len, fields),
            (Pat::Record { fields, len }, V::Record(layout, block)) => {
                let layout = &self.code.layouts[layout as usize];
                if layout.dictionary {
                    return Ok(Matched::No);
                }
                for index in fields..fields + len {
                    let (field, slot) = self.code.pat_fields[index as usize];
                    let Some(at) = layout.find(field) else {
                        return Ok(Matched::No);
                    };
                    let cell = self.heap.field(block, at);
                    self.heap.set_slot(env, slot, cell);
                }
                return Ok(Matched::Yes);
            }
            _ => return Ok(Matched::No),
        };
        if self.heap.len(fields) != len {
            return Ok(Matched::No);
        }
        for index in 0..len {
            let inner = self.code.pat_lists[(patterns + index) as usize];
            let field = self.heap.field(fields, index);
            match self.matches(inner, None, field, env)? {
                Matched::Yes => {}
                other => return Ok(other),
            }
        }
        Ok(Matched::Yes)
    }

    /// Continue the `Select`, `SelectIndex` or `SelectCell` node `node` with
    /// the value of its base.
    fn select(&mut self, base: V, node: NodeId) -> Step {
        let found = match (self.code.nodes[node as usize], base) {
            (Node::Select { field, site, .. }, V::Record(layout, block)) => {
                let (seen, index) = self.machine.sites[site as usize];
                if seen == layout + 1 {
                    Some(self.heap.field(block, index))
                } else {
                    self.code.layouts[layout as usize].find(field).map(|index| {
                        self.machine.sites[site as usize] = (layout + 1, index);
                        self.heap.field(block, index)
                    })
                }
            }
            (Node::SelectCell { field, cache, .. }, V::Record(layout, block)) => {
                self.code.layouts[layout as usize].find(field).map(|index| {
                    let cell = self.heap.field(block, index);
                    self.machine.caches[cache as usize] = cell;
                    cell
                })
            }
            (Node::SelectIndex { index, .. }, V::Tuple(block)) => {
                (index < self.heap.len(block)).then(|| self.heap.field(block, index))
            }
            // A dictionary can hold a field of any kind.
            (Node::SelectIndex { index, .. }, V::Record(layout, block)) => {
                let layout = &self.code.layouts[layout as usize];
                layout
                    .fields
                    .iter()
                    .position(|field| {
                        self.code.fields[*field as usize] == Field::Index(index as usize)
                    })
                    .filter(|_| layout.dictionary)
                    .map(|at| self.heap.field(block, at as u32))
            }
            _ => None,
        };
        match found {
            Some(cell) => self.enter(cell),
            None => {
                let field = match self.code.nodes[node as usize] {
                    Node::Select { field, .. } | Node::SelectCell { field, .. } => {
                        self.code.fields[field as usize].clone()
                    }
                    Node::SelectIndex { index, .. } => Field::Index(index as usize),
                    _ => unreachable!("the frame of a selection"),
                };
                Err(self.invalid(&format!("missing field {field:?}"), node))
            }
        }
    }
    /// Continue the `RecordUpdate` node `node` with the value of its base.
    fn record_update(&mut self, base: V, node: NodeId, env: Env) -> Step {
        let Node::RecordUpdate { updates, len, .. } = self.code.nodes[node as usize] else {
            unreachable!("the frame of a `RecordUpdate` node")
        };
        let V::Record(layout, block) = base else {
            return Err(self.invalid("record update", node));
        };
        if self.code.layouts[layout as usize].dictionary {
            return Err(self.invalid("record update", node));
        }
        let fields = self.heap.len(block);
        let updated = self.heap.block(fields);
        for index in 0..fields {
            self.heap.words[(updated + 1 + index) as usize] = self.heap.field(block, index);
        }
        for index in updates..updates + len {
            let (field, value) = self.code.updates[index as usize];
            let Some(at) = self.code.layouts[layout as usize].find(field) else {
                return Err(self.invalid("unknown update field", node));
            };
            let cell = self.delay(value, env);
            self.heap.words[(updated + 1 + at) as usize] = cell;
        }
        Ok(Ctl::Ret(V::Record(layout, updated)))
    }

    /// Convert the `Ratio` whose fields are `block` to a `Float`, forcing
    /// the numerator and then the denominator first.
    pub(super) fn ratio_to_float(&mut self, block: Block, node: NodeId) -> Step {
        let mut parts = [0; 2];
        for (index, part) in parts.iter_mut().enumerate() {
            let cell = self.heap.field(block, index as u32);
            match self.heap.cells[cell as usize] {
                Cell::Done(V::Integer(n)) => *part = n,
                Cell::Done(_) => return Err(self.invalid("primitive argument type", node)),
                _ => {
                    self.machine.stack.push(Frame::Ratio { block, node });
                    return self.enter(cell);
                }
            }
        }
        let bits = self.heap.ints[parts[0] as usize].bits() + self.heap.ints[parts[1] as usize].bits();
        let bytes = bits.div_ceil(8) as usize;
        self.charge(bytes.saturating_add(256))?;
        self.charge_work((bytes as u64).saturating_mul(bytes as u64))?;
        let result = crate::numeric::ratio_to_float(
            &self.heap.ints[parts[0] as usize],
            &self.heap.ints[parts[1] as usize],
        );
        match result {
            Ok(f) => Ok(Ctl::Ret(V::Float(f))),
            Err(kind) => Err(self.fail(kind, node)),
        }
    }
    /// Join the strings of `list` onto the text on top of `State::buffers`
    /// and return the text when the list ends.
    pub(super) fn concat(&mut self, mut list: V, node: NodeId) -> Step {
        loop {
            let prelude = self.code.prelude;
            match list {
                V::Ctor(ctor, 0) if ctor == prelude.nil => {
                    let text = self.machine.buffers.pop().expect("the text so far");
                    return Ok(Ctl::Ret(self.heap.string(text.into())));
                }
                V::Ctor(ctor, block) if ctor == prelude.cons && self.heap.len(block) == 2 => {
                    let (head, tail) = (self.heap.field(block, 0), self.heap.field(block, 1));
                    match self.heap.cells[head as usize] {
                        Cell::Done(piece) => self.concat_piece(piece, node)?,
                        _ => {
                            self.machine.stack.push(Frame::ConcatHead { tail, node });
                            return self.enter(head);
                        }
                    }
                    match self.heap.cells[tail as usize] {
                        Cell::Done(rest) => list = rest,
                        _ => {
                            self.machine.stack.push(Frame::ConcatTail { node });
                            return self.enter(tail);
                        }
                    }
                }
                _ => return Err(self.invalid("String.concat expected a list", node)),
            }
        }
    }
    /// Append the string `piece` to the text on top of `State::buffers`.
    fn concat_piece(&mut self, piece: V, node: NodeId) -> Result<(), Fault> {
        let V::Str(piece) = piece else {
            return Err(self.invalid("primitive argument type", node));
        };
        let len = self.heap.strs[piece as usize].len();
        let buffer = self.machine.buffers.last().expect("the text so far").len();
        if buffer.saturating_add(len) > self.limits.primitive_bytes {
            return Err(Fault::Budget);
        }
        self.charge(len)?;
        let buffer = self.machine.buffers.last_mut().expect("the text so far");
        buffer.push_str(&self.heap.strs[piece as usize]);
        Ok(())
    }
}

/// The result of a unary primitive on a `Float` that cannot fail, or `None`
/// for any other primitive or argument.
#[inline(always)]
fn arith1(prim: Prim, a: V) -> Option<V> {
    let V::Float(a) = a else {
        return None;
    };
    Some(V::Float(match prim {
        Prim::FloatNegate => -a,
        Prim::FloatAbs => a.abs(),
        Prim::FloatSqrt => a.sqrt(),
        Prim::FloatSin => a.sin(),
        Prim::FloatCos => a.cos(),
        _ => return None,
    }))
}
