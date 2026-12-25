//! Free the cells and the compiled code of a `fast::Session` that nothing
//! can reach any more.
//!
//! A session only appends to the vectors of `heap::Heap` and `code::Code`.
//! After `Session::advance` makes the affected globals unevaluated, their
//! old values and the code of their old bodies stay in those vectors with
//! nothing pointing at them. `Session::collect` copies every entry that the
//! session's roots reach into new vectors, rewrites every index the session
//! holds and drops the old vectors. It is `machine/collect.rs` for this
//! evaluator, except that it copies the reachable entries where that
//! collector moves them inside their tables: an entry here names other
//! entries by index in nine vectors, and copying rewrites an index at the
//! moment it copies the entry the index names.
//!
//! The roots are what a later run can reach:
//!
//! - the cell of every global and the compiled body of every global that
//!   has one;
//! - the cell of every closed expression in `compile::State::shared`;
//! - the node that `Session::invalid` names for a read of an unbound slot.
//!
//! A row of `eval::State::rows` is not a root: `collect` keeps it only when
//! the cells of its key are reachable without it, because no lookup can find
//! it otherwise. A `ValueHandle` or a `ThunkHandle` is not a root either:
//! `collect` forgets every handle, as `Session::advance` does.
//!
//! Compiled code is reachable from the cells and closures that name it, so
//! `collect` frees the code of a body that `advance` replaced together with
//! the constants and the cells of closed expressions that only that code
//! names.
use super::code::{Code, Node, NodeId, Pat, PatId, Row};
use super::eval::RowKey;
use super::heap::{Block, Cell, CellId, Decimal, Env, Heap, Io, Partial, Text, UNBOUND, V};
use super::Session;

/// What `Session::collect` did.
#[derive(Debug, Default, Clone, Copy)]
pub struct Collected {
    /// The heap entries the session holds after the collection, as
    /// `Session::heap_entries` counts them.
    pub kept: usize,
    /// The heap entries the collection freed.
    pub freed: usize,
}

/// The entry of a forwarding table for an entry that has no copy yet.
const NONE: u32 = u32::MAX;

/// A copied entry that still holds the indexes of the old vectors.
enum Item {
    Cell(CellId),
    Frame(Env),
    Block(Block),
    Node(NodeId),
    Lam(u32),
    Partial(u32),
    Io(u32),
    Decimal(u32),
}

/// The old vectors of a session, the new ones, and for each old vector a
/// table from the index of an entry to the index of its copy.
struct Collector {
    old: Heap,
    old_code: Code,
    old_caches: Vec<CellId>,
    old_sites: Vec<(u32, u32)>,
    heap: Heap,
    code: Code,
    caches: Vec<CellId>,
    sites: Vec<(u32, u32)>,
    cells: Vec<u32>,
    /// One entry per word of `Heap::words`. Only the entry of the first
    /// word of a frame or a block is used.
    words: Vec<u32>,
    strs: Vec<u32>,
    ints: Vec<u32>,
    partials: Vec<u32>,
    decimals: Vec<u32>,
    ios: Vec<u32>,
    errors: Vec<u32>,
    natives: Vec<u32>,
    nodes: Vec<u32>,
    lams: Vec<u32>,
    /// The copies whose contents `drain` has not rewritten yet.
    todo: Vec<Item>,
}

impl Collector {
    fn cell(&mut self, old: CellId) -> CellId {
        let copy = self.cells[old as usize];
        if copy != NONE {
            return copy;
        }
        let copy = self.heap.cell(self.old.cells[old as usize]);
        self.cells[old as usize] = copy;
        self.todo.push(Item::Cell(copy));
        copy
    }
    fn env(&mut self, old: Env) -> Env {
        if old == 0 {
            return 0;
        }
        let copy = self.words[old as usize];
        if copy != NONE {
            return copy;
        }
        let slots = self.old.slots(old);
        let copy = self.heap.frame(0, slots);
        let (from, to) = (old as usize, copy as usize);
        self.heap.words[to..to + 1 + slots as usize]
            .copy_from_slice(&self.old.words[from..from + 1 + slots as usize]);
        self.words[from] = copy;
        self.todo.push(Item::Frame(copy));
        copy
    }
    fn block(&mut self, old: Block) -> Block {
        if old == 0 {
            return 0;
        }
        let copy = self.words[old as usize];
        if copy != NONE {
            return copy;
        }
        let copy = self.heap.block_of(self.old.fields(old));
        self.words[old as usize] = copy;
        self.todo.push(Item::Block(copy));
        copy
    }
    fn node(&mut self, old: NodeId) -> NodeId {
        let copy = self.nodes[old as usize];
        if copy != NONE {
            return copy;
        }
        let copy = self.code.nodes.len() as NodeId;
        self.code.nodes.push(self.old_code.nodes[old as usize]);
        self.code.exprs.push(self.old_code.exprs[old as usize]);
        self.nodes[old as usize] = copy;
        self.todo.push(Item::Node(copy));
        copy
    }
    fn lam(&mut self, old: u32) -> u32 {
        let copy = self.lams[old as usize];
        if copy != NONE {
            return copy;
        }
        let copy = self.code.lams.len() as u32;
        self.code.lams.push(self.old_code.lams[old as usize]);
        self.lams[old as usize] = copy;
        self.todo.push(Item::Lam(copy));
        copy
    }
    fn value(&mut self, value: V) -> V {
        match value {
            V::Float(_) | V::Int(_) | V::Unit | V::Prim(_) | V::CtorFn(..) | V::Host(_) => value,
            V::Native(old) => {
                if self.natives[old as usize] == NONE {
                    self.natives[old as usize] = self.heap.natives.len() as u32;
                    self.heap.natives.push(self.old.natives[old as usize].clone());
                }
                V::Native(self.natives[old as usize])
            }
            V::Str(old) => {
                if self.strs[old as usize] == NONE {
                    let text = std::mem::take(&mut self.old.strs[old as usize]);
                    let V::Str(copy) = self.heap.string(text) else {
                        unreachable!("`Heap::string` returns a string")
                    };
                    self.strs[old as usize] = copy;
                }
                V::Str(self.strs[old as usize])
            }
            V::Integer(old) => {
                if self.ints[old as usize] == NONE {
                    let n = std::mem::take(&mut self.old.ints[old as usize]);
                    let V::Integer(copy) = self.heap.integer(n) else {
                        unreachable!("`Heap::integer` returns an `Integer`")
                    };
                    self.ints[old as usize] = copy;
                }
                V::Integer(self.ints[old as usize])
            }
            V::Ctor(ctor, fields) => V::Ctor(ctor, self.block(fields)),
            V::Tuple(fields) => V::Tuple(self.block(fields)),
            V::Record(layout, fields) => V::Record(layout, self.block(fields)),
            V::Closure(lam, env) => V::Closure(self.lam(lam), self.env(env)),
            V::Decimal(old) => V::Decimal(self.decimal(old)),
            V::Partial(old) => {
                if self.partials[old as usize] == NONE {
                    let copy = self.heap.partials.len() as u32;
                    self.heap.partials.push(self.old.partials[old as usize]);
                    self.partials[old as usize] = copy;
                    self.todo.push(Item::Partial(copy));
                }
                V::Partial(self.partials[old as usize])
            }
            V::Io(old) => {
                if self.ios[old as usize] == NONE {
                    let copy = self.heap.ios.len() as u32;
                    self.heap.ios.push(self.old.ios[old as usize]);
                    self.ios[old as usize] = copy;
                    self.todo.push(Item::Io(copy));
                }
                V::Io(self.ios[old as usize])
            }
        }
    }
    fn decimal(&mut self, old: u32) -> u32 {
        if self.decimals[old as usize] == NONE {
            let copy = self.heap.decimals.len() as u32;
            let Decimal { literal, fields } = &self.old.decimals[old as usize];
            self.heap.decimals.push(Decimal {
                literal: literal.clone(),
                fields: *fields,
            });
            self.decimals[old as usize] = copy;
            self.todo.push(Item::Decimal(copy));
        }
        self.decimals[old as usize]
    }
    fn error(&mut self, old: u32) -> u32 {
        if old == UNBOUND {
            return UNBOUND;
        }
        if self.errors[old as usize] == NONE {
            self.heap.errors.push(self.old.errors[old as usize].clone());
            self.errors[old as usize] = self.heap.errors.len() as u32 - 1;
        }
        self.errors[old as usize]
    }
    /// Copy the nodes `lists[start..][..len]` of the old code and return
    /// where the copies start.
    fn list(&mut self, start: u32, len: u32) -> u32 {
        let copy = self.code.lists.len() as u32;
        for index in start..start + len {
            let node = self.node(self.old_code.lists[index as usize]);
            self.code.lists.push(node);
        }
        copy
    }
    fn pattern(&mut self, old: PatId) -> PatId {
        let pattern = match self.old_code.pats[old as usize] {
            pattern @ (Pat::Wild | Pat::Bind(_)) => pattern,
            Pat::As(slot, inner) => Pat::As(slot, self.pattern(inner)),
            Pat::Lit(literal) => {
                let literal = self.old_code.literals[literal as usize].clone();
                self.code.literals.push(literal);
                Pat::Lit(self.code.literals.len() as u32 - 1)
            }
            Pat::Ctor { ctor, args, len } => Pat::Ctor {
                ctor,
                args: self.patterns(args, len),
                len,
            },
            Pat::Tuple { args, len } => Pat::Tuple {
                args: self.patterns(args, len),
                len,
            },
            Pat::Record { fields, len } => {
                let copy = self.code.pat_fields.len() as u32;
                let range = fields as usize..(fields + len) as usize;
                self.code
                    .pat_fields
                    .extend_from_slice(&self.old_code.pat_fields[range]);
                Pat::Record { fields: copy, len }
            }
        };
        self.code.pats.push(pattern);
        self.code.pats.len() as PatId - 1
    }
    fn patterns(&mut self, start: u32, len: u32) -> u32 {
        let inner: Vec<PatId> = (start..start + len)
            .map(|index| self.pattern(self.old_code.pat_lists[index as usize]))
            .collect();
        let copy = self.code.pat_lists.len() as u32;
        self.code.pat_lists.extend(inner);
        copy
    }

    /// Rewrite the contents of every copy in `todo`, copying what they name.
    fn drain(&mut self) {
        while let Some(item) = self.todo.pop() {
            match item {
                Item::Cell(id) => {
                    let cell = match self.heap.cells[id as usize] {
                        Cell::Done(value) => Cell::Done(self.value(value)),
                        Cell::Delayed(node, env) => Cell::Delayed(self.node(node), self.env(env)),
                        Cell::Global(index) => Cell::Global(index),
                        Cell::Evaluating(node) => Cell::Evaluating(self.node(node)),
                        Cell::Failed(error) => Cell::Failed(self.error(error)),
                        Cell::DecimalPart(decimal, part) => {
                            Cell::DecimalPart(self.decimal(decimal), part)
                        }
                        Cell::Text(text) => {
                            let Text {
                                source,
                                separator,
                                offset,
                            } = &self.old.texts[text as usize];
                            self.heap.texts.push(Text {
                                source: source.clone(),
                                separator: separator.clone(),
                                offset: *offset,
                            });
                            Cell::Text(self.heap.texts.len() as u32 - 1)
                        }
                    };
                    self.heap.cells[id as usize] = cell;
                }
                Item::Frame(env) => {
                    let parent = self.env(self.heap.words[env as usize]);
                    self.heap.words[env as usize] = parent;
                    for slot in 0..self.heap.slots(env) {
                        let cell = self.cell(self.heap.slot(env, 0, slot));
                        self.heap.set_slot(env, slot, cell);
                    }
                }
                Item::Block(block) => {
                    for index in 0..self.heap.len(block) {
                        let cell = self.cell(self.heap.field(block, index));
                        self.heap.words[(block + 1 + index) as usize] = cell;
                    }
                }
                Item::Node(id) => {
                    let node = self.node_contents(self.code.nodes[id as usize]);
                    self.code.nodes[id as usize] = node;
                }
                Item::Lam(lam) => {
                    let body = self.node(self.code.lams[lam as usize].body);
                    self.code.lams[lam as usize].body = body;
                }
                Item::Partial(partial) => {
                    let Partial {
                        function,
                        arguments,
                    } = self.heap.partials[partial as usize];
                    self.heap.partials[partial as usize] = Partial {
                        function: self.value(function),
                        arguments: self.block(arguments),
                    };
                }
                Item::Io(io) => {
                    let (action, node) = self.heap.ios[io as usize];
                    let action = match action {
                        Io::Pure(cell) => Io::Pure(self.cell(cell)),
                        Io::Bind(first, then) => Io::Bind(self.cell(first), self.cell(then)),
                        Io::PutLine(cell) => Io::PutLine(self.cell(cell)),
                        Io::GetLine => Io::GetLine,
                    };
                    self.heap.ios[io as usize] = (action, self.node(node));
                }
                Item::Decimal(decimal) => {
                    let fields = self.block(self.heap.decimals[decimal as usize].fields);
                    self.heap.decimals[decimal as usize].fields = fields;
                }
            }
        }
    }
    /// Return `node`, which holds indexes of the old code, with the indexes
    /// of the copies of what it names.
    fn node_contents(&mut self, node: Node) -> Node {
        match node {
            Node::Local { .. } | Node::Prim0(_) | Node::Host0(_) => node,
            Node::Const(constant) => {
                let (value, cell) = self.old_code.consts[constant as usize];
                let copy = (self.value(value), self.cell(cell));
                self.code.consts.push(copy);
                Node::Const(self.code.consts.len() as u32 - 1)
            }
            Node::Cell(cell) => Node::Cell(self.cell(cell)),
            Node::Lam(lam) => Node::Lam(self.lam(lam)),
            Node::App {
                function,
                args,
                len,
            } => Node::App {
                function: self.node(function),
                args: self.list(args, len),
                len,
            },
            Node::Prim1 { prim, a } => Node::Prim1 {
                prim,
                a: self.node(a),
            },
            Node::Prim2 { prim, a, b } => Node::Prim2 {
                prim,
                a: self.node(a),
                b: self.node(b),
            },
            Node::PrimN { prim, args, len } => Node::PrimN {
                prim,
                args: self.list(args, len),
                len,
            },
            Node::Construct { ctor, args, len } => Node::Construct {
                ctor,
                args: self.list(args, len),
                len,
            },
            Node::Tuple { args, len } => Node::Tuple {
                args: self.list(args, len),
                len,
            },
            Node::Record { layout, args } => {
                let len = self.code.layouts[layout as usize].fields.len() as u32;
                Node::Record {
                    layout,
                    args: self.list(args, len),
                }
            }
            Node::RecordUpdate { base, updates, len } => {
                let base = self.node(base);
                let copy = self.code.updates.len() as u32;
                for index in updates..updates + len {
                    let (field, value) = self.old_code.updates[index as usize];
                    let value = self.node(value);
                    self.code.updates.push((field, value));
                }
                Node::RecordUpdate {
                    base,
                    updates: copy,
                    len,
                }
            }
            Node::Let {
                bindings,
                len,
                body,
            } => {
                let copy = self.code.lets.len() as u32;
                for index in bindings..bindings + len {
                    let (slot, binding) = self.old_code.lets[index as usize];
                    let binding = self.node(binding);
                    self.code.lets.push((slot, binding));
                }
                Node::Let {
                    bindings: copy,
                    len,
                    body: self.node(body),
                }
            }
            Node::Case {
                scrutinee,
                arms,
                len,
                strict,
            } => {
                let compiled: Vec<(PatId, NodeId)> = (arms..arms + u32::from(len))
                    .map(|index| {
                        let (pattern, body) = self.old_code.arms[index as usize];
                        (self.pattern(pattern), self.node(body))
                    })
                    .collect();
                let copy = self.code.arms.len() as u32;
                self.code.arms.extend(compiled);
                Node::Case {
                    scrutinee: self.node(scrutinee),
                    arms: copy,
                    len,
                    strict,
                }
            }
            Node::Select { base, field, site } => {
                self.sites.push(self.old_sites[site as usize]);
                Node::Select {
                    base: self.node(base),
                    field,
                    site: self.sites.len() as u32 - 1,
                }
            }
            Node::SelectIndex { base, index } => Node::SelectIndex {
                base: self.node(base),
                index,
            },
            Node::SelectCell { cell, field, cache } => {
                // A cache holds a field of the value its global has now:
                // `Session::advance` empties every cache when it makes a
                // global unevaluated.
                let cached = self.cell(self.old_caches[cache as usize]);
                self.caches.push(cached);
                Node::SelectCell {
                    cell: self.cell(cell),
                    field,
                    cache: self.caches.len() as u32 - 1,
                }
            }
            Node::Row(site) => {
                let Row { node, free, len } = self.old_code.rows[site as usize];
                let row = Row {
                    node: self.node(node),
                    free,
                    len,
                };
                self.code.rows.push(row);
                Node::Row(self.code.rows.len() as u32 - 1)
            }
            Node::Fail(kind) => {
                let kind = self.old_code.fails[kind as usize].clone();
                self.code.fails.push(kind);
                Node::Fail(self.code.fails.len() as u32 - 1)
            }
        }
    }
}

impl Session {
    /// Free every cell and every compiled node that the session's roots do
    /// not reach, and return the counts. The module documentation lists the
    /// roots. Returns `None` and changes nothing when the session is
    /// abandoned.
    ///
    /// Every `ValueHandle` and `ThunkHandle` taken before the call belongs
    /// to no session afterwards: the readers answer `Outcome::ForeignValue`.
    ///
    /// The time is proportional to what the session keeps, plus one word
    /// for each entry it held before the call.
    pub fn collect(&mut self) -> Option<Collected> {
        if self.abandoned {
            return None;
        }
        // The machine holds no frame and no value between two evaluations.
        self.machine.assert_idle();
        let before = self.heap_entries();
        let old = std::mem::replace(&mut self.heap, Heap::new());
        let mut old_code = std::mem::take(&mut self.code);
        let code = Code {
            layouts: std::mem::take(&mut old_code.layouts),
            ctors: std::mem::take(&mut old_code.ctors),
            fields: std::mem::take(&mut old_code.fields),
            hosts: std::mem::take(&mut old_code.hosts),
            prelude: old_code.prelude,
            ..Code::default()
        };
        let table = |len: usize| vec![NONE; len];
        let mut collector = Collector {
            cells: table(old.cells.len()),
            words: table(old.words.len()),
            strs: table(old.strs.len()),
            ints: table(old.ints.len()),
            partials: table(old.partials.len()),
            decimals: table(old.decimals.len()),
            ios: table(old.ios.len()),
            errors: table(old.errors.len()),
            natives: table(old.natives.len()),
            nodes: table(old_code.nodes.len()),
            lams: table(old_code.lams.len()),
            old,
            old_code,
            old_caches: std::mem::take(&mut self.machine.caches),
            old_sites: std::mem::take(&mut self.machine.sites),
            heap: Heap::new(),
            code,
            caches: vec![],
            sites: vec![],
            todo: vec![],
        };
        // Cell 0 of a new heap is the unbound cell already.
        collector.cells[0] = 0;
        // `Session::invalid` reports a read of an unbound slot at node 0.
        if !collector.old_code.nodes.is_empty() {
            collector.node(0);
        }
        for cell in &mut self.compiler.global_cells {
            *cell = collector.cell(*cell);
        }
        for (node, _) in self.compiler.global_code.iter_mut().flatten() {
            *node = collector.node(*node);
        }
        for cell in self.compiler.shared.values_mut() {
            *cell = collector.cell(*cell);
        }
        collector.drain();
        // A row whose key cells all have a copy can still be found. Copying
        // its cell can reach the key cells of another row, so repeat until
        // a pass copies nothing.
        let mut waiting: Vec<(RowKey, CellId)> = self.machine.rows.drain().collect();
        loop {
            let before = waiting.len();
            waiting.retain(|(key, cell)| {
                if key.cells.iter().any(|c| collector.cells[*c as usize] == NONE) {
                    return true;
                }
                let key = RowKey {
                    site: key.site,
                    cells: key.cells.map(|c| collector.cells[c as usize]),
                };
                let cell = collector.cell(*cell);
                self.machine.rows.insert(key, cell);
                false
            });
            if waiting.len() == before {
                break;
            }
            collector.drain();
        }
        self.heap = collector.heap;
        self.code = collector.code;
        self.machine.caches = collector.caches;
        self.machine.sites = collector.sites;
        self.forget_handles();
        let kept = self.heap_entries();
        Some(Collected {
            kept,
            freed: before.saturating_sub(kept),
        })
    }
}
