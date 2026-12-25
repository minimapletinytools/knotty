//! Compile the body of a global from Core to `code::Node`s.
use super::code::{Lam, Layout, Node, NodeId, Pat, PatId, Row};
use super::heap::{Cell, CellId, Decimal, V};
use super::{Session, Shared};
use crate::machine::RuntimeErrorKind;
use crate::primitive::Prim;
use knot_core::host_reach::HostReach;
use knot_core::{ExprId, Field, Global, GlobalName, Kind, Literal, LocalId, Pattern};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The deepest nesting of expressions that `compile` follows. It compiles a
/// deeper expression to a node that raises `RuntimeErrorKind::Unsupported`,
/// so that its own recursion stays inside the native stack.
const MAX_DEPTH: u32 = 1500;
/// The largest number of locals a row site reads, and the largest number of
/// expressions a row site holds. `machine/rows.rs` uses the same bounds.
const ROW_FREE: usize = 4;
const ROW_NODES: usize = 64;
/// The largest number of expressions a closed expression holds for the
/// session to share its cell. `machine/closed.rs` uses the same bound, so
/// that both evaluators share the same expressions and report
/// `RuntimeErrorKind::Loop` for the same programs.
const CLOSED_NODES: u32 = 64;

const OPEN: u8 = 1;
const CLOSED: u8 = 2;

/// The locals of one frame: a global's body, a closed expression or a chain
/// of lambdas.
struct Scope {
    locals: HashMap<LocalId, u32>,
    slots: u32,
}

#[derive(Default)]
pub(super) struct State {
    /// The position of each global, and by position its body, its cell and
    /// its compiled body with the number of slots of its frame.
    pub global_index: HashMap<Global, u32>,
    pub global_roots: Vec<ExprId>,
    pub global_cells: Vec<CellId>,
    pub global_code: Vec<Option<(NodeId, u32)>>,
    ctor_index: HashMap<GlobalName, u32>,
    field_index: BTreeMap<Field, u32>,
    layout_index: HashMap<(bool, Vec<u32>), u32>,
    scopes: Vec<Scope>,
    /// `OPEN` or `CLOSED` for each expression that `analyse` has visited.
    closed: Vec<u8>,
    /// The nesting level of each local in scope during `analyse`.
    levels: HashMap<LocalId, u32>,
    /// The level that each binder `analyse` has entered replaced. Core binds
    /// one local in two nested scopes when it lowers a pattern of a `let`.
    outer_levels: Vec<(LocalId, Option<u32>)>,
    /// The slot that each binder of the innermost scope replaced.
    outer_slots: Vec<(LocalId, Option<u32>)>,
    /// One bit per local: set if a `Kind::Lam` binds it.
    parameters: Vec<u64>,
    /// The cell of each closed expression that the compiler met where the
    /// machine delays a node. A kept session finds the cell of an unchanged
    /// expression here when it compiles a changed body.
    pub shared: Shared,
    /// True if the session shares rows: see `Session::share_rows`.
    pub rows: bool,
    /// The globals that can call a host function and the arguments the
    /// program passes to them. Neither set holds anything for a program
    /// without host calls.
    pub host_reach: HostReach,
    host_index: HashMap<GlobalName, u32>,
    depth: u32,
}

/// What a field of an instance dictionary holds, when the compiler can tell
/// from the body of the instance.
enum Method {
    Prim(Prim),
    /// The global at this position.
    Global(u32),
    /// The global at this position applied to these globals.
    Applied(u32, Vec<u32>),
}

impl Session {
    pub(super) fn intern_prelude(&mut self) {
        let names = &*crate::machine::constructors::PRELUDE;
        self.code.prelude = super::code::Prelude {
            true_: self.ctor(&names.true_),
            false_: self.ctor(&names.false_),
            lt: self.ctor(&names.lt),
            eq: self.ctor(&names.eq),
            gt: self.ctor(&names.gt),
            nil: self.ctor(&names.nil),
            cons: self.ctor(&names.cons),
            ratio: self.ctor(&names.ratio),
            nothing: self.ctor(&names.nothing),
            just: self.ctor(&names.just),
        };
    }
    /// Give every global of the program a position and an unevaluated cell.
    pub(super) fn bind_globals(&mut self) {
        let program = self.program.clone();
        for (name, root) in program.globals.iter() {
            let index = self.compiler.global_roots.len() as u32;
            self.compiler.global_index.insert(name.clone(), index);
            self.compiler.global_roots.push(*root);
            self.compiler.global_code.push(None);
            let cell = self.heap.cell(Cell::Global(index));
            self.compiler.global_cells.push(cell);
        }
    }
    fn ctor(&mut self, name: &GlobalName) -> u32 {
        if let Some(index) = self.compiler.ctor_index.get(name) {
            return *index;
        }
        let index = self.code.ctors.len() as u32;
        self.code.ctors.push(Arc::new(name.clone()));
        self.compiler.ctor_index.insert(name.clone(), index);
        index
    }
    fn field(&mut self, field: &Field) -> u32 {
        if let Some(index) = self.compiler.field_index.get(field) {
            return *index;
        }
        let index = self.code.fields.len() as u32;
        self.code.fields.push(field.clone());
        self.compiler.field_index.insert(field.clone(), index);
        index
    }
    /// Return the layout that holds `fields`, which must be sorted.
    fn layout(&mut self, dictionary: bool, fields: &[&Field]) -> u32 {
        let ids: Vec<u32> = fields.iter().map(|f| self.field(f)).collect();
        if let Some(index) = self.compiler.layout_index.get(&(dictionary, ids.clone())) {
            return *index;
        }
        let index = self.code.layouts.len() as u32;
        self.code.layouts.push(Layout {
            fields: ids.clone(),
            names: fields
                .iter()
                .filter_map(|f| match f {
                    Field::Named(name) if !dictionary => Some(name.clone()),
                    _ => None,
                })
                .collect(),
            dictionary,
        });
        self.compiler.layout_index.insert((dictionary, ids), index);
        index
    }
    fn kind(&self, e: ExprId) -> &Kind {
        &self.program.expressions[e.0].kind
    }
    fn push(&mut self, node: Node, e: ExprId) -> NodeId {
        self.stats.compiled_nodes += 1;
        self.code.nodes.push(node);
        self.code.exprs.push(e.0 as u32);
        self.code.nodes.len() as NodeId - 1
    }
    fn list(&mut self, nodes: Vec<NodeId>) -> (u32, u32) {
        let start = self.code.lists.len() as u32;
        let len = nodes.len() as u32;
        self.code.lists.extend(nodes);
        (start, len)
    }
    fn fail_node(&mut self, kind: RuntimeErrorKind, e: ExprId) -> NodeId {
        self.code.fails.push(kind);
        self.push(Node::Fail(self.code.fails.len() as u32 - 1), e)
    }
    /// Return a node for the constant `value`, with a cell that holds it.
    fn constant(&mut self, value: V, e: ExprId) -> NodeId {
        let cell = self.heap.cell(Cell::Done(value));
        self.code.consts.push((value, cell));
        self.push(Node::Const(self.code.consts.len() as u32 - 1), e)
    }

    /// Return the compiled body of the global at `index` and the number of
    /// slots its frame needs, compiling the body on the first call.
    pub(super) fn global_code(&mut self, index: u32) -> (NodeId, u32) {
        if let Some(code) = self.compiler.global_code[index as usize] {
            return code;
        }
        let started = std::time::Instant::now();
        let root = self.compiler.global_roots[index as usize];
        self.analyse(root, 0, 0);
        let code = self.compile_root(root);
        self.stats.compile_nanos += started.elapsed().as_nanos() as u64;
        self.stats.compiled_globals += 1;
        self.compiler.global_code[index as usize] = Some(code);
        code
    }

    /// Record for `e` and every expression inside it whether it is closed:
    /// whether every local it reads is bound inside it, and it holds at most
    /// `CLOSED_NODES` expressions, none of them a `Kind::Unsupported`.
    /// `level` is the number of binding expressions around `e` that this
    /// walk has entered. Returns the lowest level of a local that `e` reads,
    /// where a local bound outside the walk has level 0, and the number of
    /// expressions `e` holds.
    fn analyse(&mut self, e: ExprId, level: u32, depth: u32) -> (u32, u32) {
        const NONE: u32 = u32::MAX;
        if self.compiler.closed.len() <= e.0 {
            let len = self.program.expressions.len();
            self.compiler.closed.resize(len, 0);
        }
        if depth > MAX_DEPTH * 2 {
            self.compiler.closed[e.0] = OPEN;
            return (0, u32::MAX);
        }
        let program = self.program.clone();
        let mut lowest = NONE;
        let mut size = 1u32;
        let mut inside = |session: &mut Self, child: ExprId, level: u32, lowest: &mut u32| {
            let (low, nodes) = session.analyse(child, level, depth + 1);
            *lowest = (*lowest).min(low);
            size = size.saturating_add(nodes);
        };
        match &program.expressions[e.0].kind {
            Kind::Local(local) => {
                lowest = self.compiler.levels.get(local).copied().unwrap_or(0);
            }
            // An unsupported expression only raises its error, and a host
            // function can answer differently on each call.
            Kind::Unsupported(_) | Kind::Host(..) => lowest = 0,
            // A `crate::Session` does not share an expression that names a
            // global that can call a host function.
            Kind::Global(global) if self.compiler.host_reach.globals.contains(global) => lowest = 0,
            Kind::Lam(parameter, body) => {
                let word = parameter.0 / 64;
                if self.compiler.parameters.len() <= word {
                    self.compiler.parameters.resize(word + 1, 0);
                }
                self.compiler.parameters[word] |= 1 << (parameter.0 % 64);
                let mark = self.compiler.outer_levels.len();
                self.bind_level(*parameter, level + 1);
                inside(self, *body, level + 1, &mut lowest);
                self.leave_levels(mark);
            }
            Kind::Let(bindings, body) => {
                let mark = self.compiler.outer_levels.len();
                for (local, _) in bindings {
                    self.bind_level(*local, level + 1);
                }
                for (_, binding) in bindings {
                    inside(self, *binding, level + 1, &mut lowest);
                }
                inside(self, *body, level + 1, &mut lowest);
                self.leave_levels(mark);
            }
            Kind::Case(scrutinee, arms) => {
                inside(self, *scrutinee, level, &mut lowest);
                for (pattern, body) in arms {
                    let mark = self.compiler.outer_levels.len();
                    self.bind_levels(pattern, level + 1);
                    inside(self, *body, level + 1, &mut lowest);
                    self.leave_levels(mark);
                }
            }
            kind => knot_core::affected::children(kind, &mut |child| {
                inside(self, child, level, &mut lowest);
            }),
        }
        let closed = lowest > level && size <= CLOSED_NODES;
        self.compiler.closed[e.0] = if closed { CLOSED } else { OPEN };
        (lowest, size)
    }
    fn bind_level(&mut self, local: LocalId, level: u32) {
        let outer = self.compiler.levels.insert(local, level);
        self.compiler.outer_levels.push((local, outer));
    }
    /// Give back the level of every local bound since `outer_levels` had
    /// `mark` entries.
    fn leave_levels(&mut self, mark: usize) {
        while self.compiler.outer_levels.len() > mark {
            let (local, outer) = self.compiler.outer_levels.pop().expect("an entry");
            match outer {
                Some(level) => self.compiler.levels.insert(local, level),
                None => self.compiler.levels.remove(&local),
            };
        }
    }
    fn bind_levels(&mut self, pattern: &Pattern, level: u32) {
        match pattern {
            Pattern::Wildcard | Pattern::Lit(_) => {}
            Pattern::Bind(local) => self.bind_level(*local, level),
            Pattern::As(local, inner) => {
                self.bind_level(*local, level);
                self.bind_levels(inner, level);
            }
            Pattern::Ctor(_, inner) | Pattern::Tuple(inner) => {
                inner.iter().for_each(|p| self.bind_levels(p, level))
            }
            Pattern::Record(fields) => {
                for (_, local) in fields {
                    self.bind_level(*local, level);
                }
            }
        }
    }
    fn is_parameter(&self, local: LocalId) -> bool {
        self.compiler
            .parameters
            .get(local.0 / 64)
            .is_some_and(|word| word & (1 << (local.0 % 64)) != 0)
    }

    /// Compile `e` as the body of a new frame without a parent. Return its
    /// node and the number of slots the frame needs.
    fn compile_root(&mut self, e: ExprId) -> (NodeId, u32) {
        let saved = std::mem::take(&mut self.compiler.scopes);
        let outer = std::mem::take(&mut self.compiler.outer_slots);
        self.compiler.scopes.push(Scope {
            locals: HashMap::new(),
            slots: 0,
        });
        let node = self.compile(e);
        let slots = self.compiler.scopes[0].slots;
        self.compiler.scopes = saved;
        self.compiler.outer_slots = outer;
        (node, slots)
    }
    fn bind(&mut self, local: LocalId) -> u32 {
        let scope = self.compiler.scopes.last_mut().expect("a scope");
        let slot = scope.slots;
        scope.slots += 1;
        let outer = scope.locals.insert(local, slot);
        self.compiler.outer_slots.push((local, outer));
        slot
    }
    /// Give back the slot of every local bound since `outer_slots` had
    /// `mark` entries. The frame keeps the slots.
    fn leave(&mut self, mark: usize) {
        let scope = self.compiler.scopes.last_mut().expect("a scope");
        while self.compiler.outer_slots.len() > mark {
            let (local, outer) = self.compiler.outer_slots.pop().expect("an entry");
            match outer {
                Some(slot) => scope.locals.insert(local, slot),
                None => scope.locals.remove(&local),
            };
        }
    }
    /// The depth and slot of `local`, or `None` if no scope binds it.
    fn resolve(&self, local: LocalId) -> Option<(u32, u32)> {
        self.compiler
            .scopes
            .iter()
            .rev()
            .enumerate()
            .find_map(|(depth, scope)| Some((depth as u32, *scope.locals.get(&local)?)))
    }

    /// Compile `e` for a position where the machine delays the node: an
    /// argument, a field or a lazily matched scrutinee. The binding of a
    /// `let` is not such a position: `compile` compiles it as it is.
    ///
    /// A closed expression gets one cell for the session. An expression
    /// that calls a lambda parameter becomes a row site if the session
    /// shares rows.
    fn compile_delayed(&mut self, e: ExprId) -> NodeId {
        if matches!(self.kind(e), Kind::Local(_) | Kind::Global(_)) {
            return self.compile(e);
        }
        if let Some(node) = self.shared_node(e) {
            return node;
        }
        if self.compiler.host_reach.arguments.contains(&e) {
            return self.compile(e);
        }
        if self.compiler.rows {
            if let Some(free) = self.row_site(e) {
                let node = self.compile(e);
                let mut row = Row {
                    node,
                    free: [(0, 0); ROW_FREE],
                    len: free.len() as u8,
                };
                row.free[..free.len()].copy_from_slice(&free);
                self.code.rows.push(row);
                return self.push(Node::Row(self.code.rows.len() as u32 - 1), e);
            }
        }
        self.compile(e)
    }
    /// Compile `e` for a position where the machine evaluates the node at
    /// once: an argument of a strict primitive or a scrutinee whose first
    /// pattern needs its value.
    ///
    /// A closed expression gets the cell that `compile_delayed` gives it. A
    /// `crate::Session` delays these positions too, so a closed expression
    /// here that demands itself raises `RuntimeErrorKind::Loop` in both.
    fn compile_strict(&mut self, e: ExprId) -> NodeId {
        if matches!(
            self.kind(e),
            Kind::Local(_) | Kind::Global(_) | Kind::Lit(_) | Kind::Rational(_)
        ) {
            return self.compile(e);
        }
        match self.shared_node(e) {
            Some(node) => node,
            None => self.compile(e),
        }
    }
    /// Return a node for the cell that every use of `e` shares, or `None`
    /// if `e` is not closed or is an argument of a global that can call a
    /// host function, which has a cell of its own in every activation in a
    /// `crate::Session` too.
    fn shared_node(&mut self, e: ExprId) -> Option<NodeId> {
        if self.compiler.closed.get(e.0) == Some(&CLOSED)
            && !self.compiler.host_reach.arguments.contains(&e)
        {
            let cell = match self.compiler.shared.get(&e) {
                Some(cell) => *cell,
                None => {
                    let (node, slots) = self.compile_root(e);
                    let cell = match self.code.nodes[node as usize] {
                        Node::Const(constant) => self.code.consts[constant as usize].1,
                        Node::Cell(cell) => cell,
                        Node::Lam(lam) => self.heap.cell(Cell::Done(V::Closure(lam, 0))),
                        _ => {
                            let env = match slots {
                                0 => 0,
                                slots => self.heap.frame(0, slots),
                            };
                            self.heap.cell(Cell::Delayed(node, env))
                        }
                    };
                    self.compiler.shared.insert(e, cell);
                    cell
                }
            };
            return Some(self.push(Node::Cell(cell), e));
        }
        None
    }
    /// Return the depth and slot of each local that `e` reads if `e` is a
    /// row site: a call of a lambda parameter that reads at most `ROW_FREE`
    /// locals and holds at most `ROW_NODES` expressions.
    fn row_site(&self, e: ExprId) -> Option<Vec<(u32, u32)>> {
        let Kind::App(function, _) = self.kind(e) else {
            return None;
        };
        let Kind::Local(function) = self.kind(*function) else {
            return None;
        };
        if !self.is_parameter(*function) {
            return None;
        }
        let mut free = vec![];
        let mut nodes = ROW_NODES;
        self.free_locals(e, &mut vec![], &mut nodes, &mut free)?;
        free.into_iter().map(|local| self.resolve(local)).collect()
    }
    /// Add to `free` every local that `e` reads and that is not in `bound`
    /// or bound inside `e`. Returns `None` if there are more than `ROW_FREE`
    /// or if `e` holds more than `nodes` expressions.
    fn free_locals(
        &self,
        e: ExprId,
        bound: &mut Vec<LocalId>,
        nodes: &mut usize,
        free: &mut Vec<LocalId>,
    ) -> Option<()> {
        if *nodes == 0 {
            return None;
        }
        *nodes -= 1;
        let scope = bound.len();
        match self.kind(e) {
            Kind::Local(local) => {
                if !bound.contains(local) && !free.contains(local) {
                    if free.len() == ROW_FREE {
                        return None;
                    }
                    free.push(*local);
                }
            }
            Kind::Host(..) | Kind::Unsupported(_) => return None,
            Kind::Lam(parameter, body) => {
                bound.push(*parameter);
                self.free_locals(*body, bound, nodes, free)?;
            }
            Kind::Let(bindings, body) => {
                bound.extend(bindings.iter().map(|(local, _)| *local));
                for (_, binding) in bindings {
                    self.free_locals(*binding, bound, nodes, free)?;
                }
                self.free_locals(*body, bound, nodes, free)?;
            }
            Kind::Case(scrutinee, arms) => {
                self.free_locals(*scrutinee, bound, nodes, free)?;
                for (pattern, body) in arms {
                    let scope = bound.len();
                    bind_pattern(pattern, bound);
                    self.free_locals(*body, bound, nodes, free)?;
                    bound.truncate(scope);
                }
            }
            kind => {
                let mut result = Some(());
                knot_core::affected::children(kind, &mut |child| {
                    if result.is_some() {
                        result = self.free_locals(child, bound, nodes, free);
                    }
                });
                result?;
            }
        }
        bound.truncate(scope);
        Some(())
    }

    /// What field `field` of the instance dictionary `global` holds, when the
    /// body of the instance says so directly.
    fn method(&self, global: &Global, field: &Field) -> Option<Method> {
        let this = *self.compiler.global_index.get(global)?;
        let root = |index: u32| self.compiler.global_roots[index as usize];
        // An instance is `let self = { .. } in self`, so that its default
        // methods can take the dictionary itself.
        let (own, fields) = match self.kind(root(this)) {
            Kind::Dict(fields) => (None, fields),
            Kind::Let(bindings, body) => match (&bindings[..], self.kind(*body)) {
                ([(local, dictionary)], Kind::Local(named)) if local == named => {
                    match self.kind(*dictionary) {
                        Kind::Dict(fields) => (Some(*local), fields),
                        _ => return None,
                    }
                }
                _ => return None,
            },
            _ => return None,
        };
        let mut e = fields.iter().find(|(f, _)| f == field)?.1;
        for _ in 0..8 {
            match self.kind(e) {
                Kind::Prim(name) => return Prim::from_name(name).map(Method::Prim),
                Kind::Global(next) => {
                    let index = *self.compiler.global_index.get(next)?;
                    match self.kind(root(index)) {
                        Kind::Prim(_) | Kind::Global(_) => e = root(index),
                        _ => return Some(Method::Global(index)),
                    }
                }
                Kind::App(function, prefix) => {
                    let Kind::Global(function) = self.kind(*function) else {
                        return None;
                    };
                    let function = *self.compiler.global_index.get(function)?;
                    let mut globals = vec![];
                    for argument in prefix {
                        globals.push(match self.kind(*argument) {
                            Kind::Global(g) => *self.compiler.global_index.get(g)?,
                            Kind::Local(local) if Some(*local) == own => this,
                            _ => return None,
                        });
                    }
                    // The dictionary shares the value of this application
                    // between its uses. Calling the function with all the
                    // arguments at once computes the same only if the
                    // function does no work before it has more arguments
                    // than `prefix`.
                    let mut parameters = 0;
                    let mut body = root(function);
                    while let Kind::Lam(_, inner) = self.kind(body) {
                        parameters += 1;
                        body = *inner;
                    }
                    if parameters <= globals.len() {
                        return None;
                    }
                    return Some(Method::Applied(function, globals));
                }
                _ => return None,
            }
        }
        None
    }
    /// Compile a strict primitive applied to all its arguments. `e` is the
    /// application that supplies the last argument.
    fn prim_call(&mut self, prim: Prim, args: &[ExprId], e: ExprId) -> NodeId {
        let args: Vec<NodeId> = args.iter().map(|a| self.compile_strict(*a)).collect();
        if let [a] = args[..] {
            if let Node::Const(constant) = self.code.nodes[a as usize] {
                // A numeric literal reaches its type through one of these
                // conversions. Convert it once, here.
                if matches!(
                    prim,
                    Prim::IntegerToFloat | Prim::IntegerToInt | Prim::RationalToFloat
                ) {
                    let value = self.code.consts[constant as usize].0;
                    if let Some(folded) = self.fold(prim, value) {
                        return self.constant(folded, e);
                    }
                }
            }
        }
        match args[..] {
            [a] => self.push(Node::Prim1 { prim, a }, e),
            [a, b] => self.push(Node::Prim2 { prim, a, b }, e),
            _ => {
                let (args, len) = self.list(args);
                self.push(Node::PrimN { prim, args, len }, e)
            }
        }
    }
    fn delayed_list(&mut self, args: impl Iterator<Item = ExprId>) -> (u32, u32) {
        let nodes: Vec<NodeId> = args.map(|a| self.compile_delayed(a)).collect();
        self.list(nodes)
    }
    fn global_node(&mut self, index: u32, e: ExprId) -> NodeId {
        self.push(Node::Cell(self.compiler.global_cells[index as usize]), e)
    }
    fn compile(&mut self, e: ExprId) -> NodeId {
        if self.compiler.depth >= MAX_DEPTH {
            return self.fail_node(
                RuntimeErrorKind::Unsupported("fast evaluator: expression nesting".into()),
                e,
            );
        }
        self.compiler.depth += 1;
        let node = self.compile_kind(e);
        self.compiler.depth -= 1;
        node
    }
    fn compile_kind(&mut self, e: ExprId) -> NodeId {
        let program = self.program.clone();
        match &program.expressions[e.0].kind {
            Kind::Lit(literal) => {
                let value = match literal {
                    Literal::Float(f) => V::Float(*f),
                    Literal::Int(n) => V::Int(*n),
                    Literal::Integer(n) => self.heap.integer(n.clone()),
                    Literal::String(s) => self.heap.string(s.as_str().into()),
                    Literal::Unit => V::Unit,
                };
                self.constant(value, e)
            }
            Kind::Rational(literal) => {
                let index = self.heap.decimals.len() as u32;
                let fields = self.heap.block(2);
                for part in 0..2 {
                    let cell = self.heap.cell(Cell::DecimalPart(index, part));
                    self.heap.words[(fields + 1 + u32::from(part)) as usize] = cell;
                }
                self.heap.decimals.push(Decimal {
                    literal: Arc::new(literal.clone()),
                    fields,
                });
                self.constant(V::Decimal(index), e)
            }
            Kind::Local(local) => match self.resolve(*local) {
                Some((depth, slot)) => self.push(Node::Local { depth, slot }, e),
                None => self.fail_node(RuntimeErrorKind::InvalidCore("unbound local".into()), e),
            },
            Kind::Global(global) => match self.compiler.global_index.get(global) {
                Some(index) => self.global_node(*index, e),
                None => self.fail_node(
                    RuntimeErrorKind::InvalidCore(format!("missing global {global:?}")),
                    e,
                ),
            },
            Kind::Prim(name) => match Prim::from_name(name) {
                Some(prim) if prim.arity() > 0 => self.constant(V::Prim(prim), e),
                Some(prim) => self.push(Node::Prim0(prim), e),
                None => self.fail_node(RuntimeErrorKind::Unsupported(format!("primitive {name}")), e),
            },
            Kind::Host(name, signature) => match self.hosts.function(name) {
                None => self.fail_node(
                    RuntimeErrorKind::Host(format!("missing host function {name:?}")),
                    e,
                ),
                Some(function) if &function.signature != signature => self.fail_node(
                    RuntimeErrorKind::InvalidCore("host signature mismatch".into()),
                    e,
                ),
                Some(_) => {
                    let arity = signature.parameters.len() as u32;
                    let host = match self.compiler.host_index.get(name) {
                        Some(host) => *host,
                        None => {
                            self.code.hosts.push((name.clone(), arity));
                            let host = self.code.hosts.len() as u32 - 1;
                            self.compiler.host_index.insert(name.clone(), host);
                            host
                        }
                    };
                    match arity {
                        0 => self.push(Node::Host0(host), e),
                        _ => self.constant(V::Host(host), e),
                    }
                }
            },
            Kind::Unsupported(reason) => {
                self.fail_node(RuntimeErrorKind::Unsupported(reason.clone()), e)
            }
            Kind::Ctor(name, arity) => {
                let ctor = self.ctor(name);
                self.constant(
                    match arity {
                        0 => V::Ctor(ctor, 0),
                        arity => V::CtorFn(ctor, *arity as u32),
                    },
                    e,
                )
            }
            Kind::Lam(..) => {
                let mut parameters = vec![];
                let mut body = e;
                while let Kind::Lam(parameter, inner) = self.kind(body) {
                    parameters.push(*parameter);
                    body = *inner;
                }
                self.compiler.scopes.push(Scope {
                    locals: HashMap::new(),
                    slots: 0,
                });
                let outer = std::mem::take(&mut self.compiler.outer_slots);
                for parameter in &parameters {
                    self.bind(*parameter);
                }
                let body = self.compile(body);
                let scope = self.compiler.scopes.pop().expect("the scope pushed above");
                self.compiler.outer_slots = outer;
                self.code.lams.push(Lam {
                    arity: parameters.len() as u32,
                    slots: scope.slots,
                    body,
                });
                self.push(Node::Lam(self.code.lams.len() as u32 - 1), e)
            }
            Kind::App(function, args) => {
                // `(f a) b` supplies the same arguments as `f a b`.
                let (mut function, mut args) = (*function, args.clone());
                while let Kind::App(inner, first) = self.kind(function) {
                    args.splice(0..0, first.iter().copied());
                    function = *inner;
                }
                match &program.expressions[function.0].kind {
                    Kind::Ctor(name, arity) if *arity == args.len() => {
                        let ctor = self.ctor(name);
                        let (args, len) = self.delayed_list(args.iter().copied());
                        return self.push(Node::Construct { ctor, args, len }, e);
                    }
                    Kind::Prim(name) => {
                        if let Some(prim) = Prim::from_name(name) {
                            if prim.strict() && prim.arity() == args.len() {
                                return self.prim_call(prim, &args, e);
                            }
                        }
                    }
                    Kind::Select(dictionary, field) => {
                        if let Kind::Global(global) = &program.expressions[dictionary.0].kind {
                            match self.method(global, field) {
                                Some(Method::Prim(prim))
                                    if prim.strict() && prim.arity() == args.len() =>
                                {
                                    return self.prim_call(prim, &args, e);
                                }
                                Some(Method::Global(index)) => {
                                    let function = self.global_node(index, function);
                                    let (args, len) = self.delayed_list(args.iter().copied());
                                    return self.push(Node::App { function, args, len }, e);
                                }
                                Some(Method::Applied(index, prefix)) => {
                                    let callee = self.global_node(index, function);
                                    let mut nodes: Vec<NodeId> = prefix
                                        .into_iter()
                                        .map(|global| self.global_node(global, function))
                                        .collect();
                                    for arg in &args {
                                        nodes.push(self.compile_delayed(*arg));
                                    }
                                    let (args, len) = self.list(nodes);
                                    return self.push(
                                        Node::App {
                                            function: callee,
                                            args,
                                            len,
                                        },
                                        e,
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                let function = self.compile(function);
                let (args, len) = self.delayed_list(args.iter().copied());
                self.push(Node::App { function, args, len }, e)
            }
            Kind::Let(bindings, body) => {
                let mark = self.compiler.outer_slots.len();
                let slots: Vec<u32> = bindings.iter().map(|(local, _)| self.bind(*local)).collect();
                let compiled: Vec<(u32, NodeId)> = slots
                    .into_iter()
                    .zip(bindings)
                    // A `crate::Session` gives a binding a cell of its own
                    // in every activation, closed or not.
                    .map(|(slot, (_, binding))| (slot, self.compile(*binding)))
                    .collect();
                let body = self.compile(*body);
                self.leave(mark);
                let start = self.code.lets.len() as u32;
                let len = compiled.len() as u32;
                self.code.lets.extend(compiled);
                self.push(
                    Node::Let {
                        bindings: start,
                        len,
                        body,
                    },
                    e,
                )
            }
            Kind::Case(scrutinee, arms) => {
                let compiled: Vec<(PatId, NodeId)> = arms
                    .iter()
                    .map(|(pattern, body)| {
                        let mark = self.compiler.outer_slots.len();
                        let pattern = self.pattern(pattern);
                        let body = self.compile(*body);
                        self.leave(mark);
                        (pattern, body)
                    })
                    .collect();
                let strict = compiled
                    .first()
                    .is_some_and(|(pattern, _)| self.forces(*pattern));
                let scrutinee = if strict {
                    self.compile_strict(*scrutinee)
                } else {
                    self.compile_delayed(*scrutinee)
                };
                let start = self.code.arms.len() as u32;
                let len = compiled.len() as u16;
                self.code.arms.extend(compiled);
                self.push(
                    Node::Case {
                        scrutinee,
                        arms: start,
                        len,
                        strict,
                    },
                    e,
                )
            }
            Kind::Tuple(items) => {
                let (args, len) = self.delayed_list(items.iter().copied());
                self.push(Node::Tuple { args, len }, e)
            }
            Kind::Record(fields) => {
                let mut fields: Vec<(Field, ExprId)> = fields
                    .iter()
                    .map(|(name, e)| (Field::Named(name.clone()), *e))
                    .collect();
                self.record(false, &mut fields, e)
            }
            Kind::Dict(fields) => self.record(true, &mut fields.clone(), e),
            Kind::RecordUpdate(base, fields) => {
                let base = self.compile(*base);
                let compiled: Vec<(u32, NodeId)> = fields
                    .iter()
                    .map(|(name, e)| {
                        (
                            self.field(&Field::Named(name.clone())),
                            self.compile_delayed(*e),
                        )
                    })
                    .collect();
                let updates = self.code.updates.len() as u32;
                let len = compiled.len() as u32;
                self.code.updates.extend(compiled);
                self.push(Node::RecordUpdate { base, updates, len }, e)
            }
            Kind::Select(base, field) => {
                if let Field::Index(index) = field {
                    let base = self.compile(*base);
                    return self.push(
                        Node::SelectIndex {
                            base,
                            index: *index as u32,
                        },
                        e,
                    );
                }
                let field = self.field(field);
                if let Kind::Global(global) = self.kind(*base) {
                    if let Some(index) = self.compiler.global_index.get(global) {
                        let cell = self.compiler.global_cells[*index as usize];
                        let cache = self.machine.new_cache();
                        return self.push(Node::SelectCell { cell, field, cache }, e);
                    }
                }
                let base = self.compile(*base);
                let site = self.machine.new_site();
                self.push(Node::Select { base, field, site }, e)
            }
        }
    }
    /// Compile a record or dictionary. A later duplicate of a field replaces
    /// an earlier one, as inserting into a map does.
    fn record(&mut self, dictionary: bool, fields: &mut Vec<(Field, ExprId)>, e: ExprId) -> NodeId {
        fields.reverse();
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        fields.dedup_by(|later, first| later.0 == first.0);
        let layout = {
            let names: Vec<&Field> = fields.iter().map(|(field, _)| field).collect();
            self.layout(dictionary, &names)
        };
        let (args, _) = self.delayed_list(fields.iter().map(|(_, e)| *e));
        self.push(Node::Record { layout, args }, e)
    }
    fn pattern(&mut self, pattern: &Pattern) -> PatId {
        let pat = match pattern {
            Pattern::Wildcard => Pat::Wild,
            Pattern::Bind(local) => Pat::Bind(self.bind(*local)),
            Pattern::As(local, inner) => {
                let slot = self.bind(*local);
                Pat::As(slot, self.pattern(inner))
            }
            Pattern::Lit(literal) => {
                self.code.literals.push(literal.clone());
                Pat::Lit(self.code.literals.len() as u32 - 1)
            }
            Pattern::Ctor(name, inner) => {
                let ctor = self.ctor(name);
                let inner: Vec<PatId> = inner.iter().map(|p| self.pattern(p)).collect();
                let args = self.code.pat_lists.len() as u32;
                let len = inner.len() as u32;
                self.code.pat_lists.extend(inner);
                Pat::Ctor { ctor, args, len }
            }
            Pattern::Tuple(inner) => {
                let inner: Vec<PatId> = inner.iter().map(|p| self.pattern(p)).collect();
                let args = self.code.pat_lists.len() as u32;
                let len = inner.len() as u32;
                self.code.pat_lists.extend(inner);
                Pat::Tuple { args, len }
            }
            Pattern::Record(fields) => {
                let compiled: Vec<(u32, u32)> = fields
                    .iter()
                    .map(|(name, local)| {
                        (self.field(&Field::Named(name.clone())), self.bind(*local))
                    })
                    .collect();
                let start = self.code.pat_fields.len() as u32;
                let len = compiled.len() as u32;
                self.code.pat_fields.extend(compiled);
                Pat::Record { fields: start, len }
            }
        };
        self.code.pats.push(pat);
        self.code.pats.len() as PatId - 1
    }
    /// True if matching `pattern` needs the value it matches.
    fn forces(&self, pattern: PatId) -> bool {
        match self.code.pats[pattern as usize] {
            Pat::Wild | Pat::Bind(_) => false,
            Pat::As(_, inner) => self.forces(inner),
            _ => true,
        }
    }
}

/// Push every local that `pattern` binds onto `bound`.
fn bind_pattern(pattern: &Pattern, bound: &mut Vec<LocalId>) {
    match pattern {
        Pattern::Wildcard | Pattern::Lit(_) => {}
        Pattern::Bind(local) => bound.push(*local),
        Pattern::As(local, inner) => {
            bound.push(*local);
            bind_pattern(inner, bound);
        }
        Pattern::Ctor(_, patterns) | Pattern::Tuple(patterns) => {
            patterns.iter().for_each(|p| bind_pattern(p, bound))
        }
        Pattern::Record(fields) => bound.extend(fields.iter().map(|(_, local)| *local)),
    }
}
