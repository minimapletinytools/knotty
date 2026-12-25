//! Find the top-level bindings that a new revision of a program can affect.
//!
//! A binding is changed when its body differs from the body it had in the
//! previous revision. A binding is affected when it is changed or its body
//! names an affected binding. The value of every other binding is the same in
//! both revisions, because a body reaches another binding only through a
//! `Kind::Global` expression.
//!
//! `Baseline::advance` compares two revisions and returns a `Step`. The
//! program of a `Step` keeps the expression IDs of every unchanged body, so a
//! runtime that evaluated the previous revision can keep the values of the
//! bindings that the step does not list as affected.
//!
//! A changed body keeps the expression IDs of its unchanged parts too.
//! `Merge` walks the old and the new body together and appends only the
//! expressions on the path from the root to a difference. Where the two
//! bodies stop lining up, for example after an element is inserted in a list,
//! it looks for each closed subexpression of the new body among the closed
//! subexpressions of the old body. A runtime that keeps one cell per closed
//! expression therefore keeps the cells of the unchanged parts of a changed
//! body. `Step::dropped` and `Step::dependent` list the expressions whose
//! cells it must not keep.
use crate::*;
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::Arc,
};

/// A hasher for one expression ID or local ID. The IDs are small integers,
/// so one multiplication spreads them and no keyed hash is needed.
#[derive(Default)]
struct IdHasher(u64);
impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_usize(*byte as usize);
        }
    }
    fn write_usize(&mut self, id: usize) {
        self.0 = (self.0 ^ id as u64)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(26);
    }
}
type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;

/// The program a runtime last ran, and the dependency graph between its
/// globals.
pub struct Baseline {
    /// The program the runtime holds.
    program: Arc<Program>,
    /// The revision that `advance` last accepted. `program` computes the same
    /// values as `latest`.
    latest: Arc<Program>,
    /// Built by the first `advance` that compares bodies.
    index: Option<Index>,
}

/// The globals of `Baseline::program` by position in `Program::globals`.
struct Index {
    names: Vec<Global>,
    roots: Vec<ExprId>,
    position: HashMap<Global, u32>,
    /// The positions of the globals that the body of a global names. `None`
    /// until `advance` first compares that body.
    dependencies: Vec<Option<Arc<[u32]>>>,
    /// For each global, the smallest ID of an expression that names it, or
    /// `usize::MAX`.
    first_reference: Vec<usize>,
    /// The smallest ID of an expression that has a child with an ID at or
    /// above its own, or `usize::MAX`. Every expression below this ID has its
    /// whole subtree below its own ID.
    first_forward: usize,
}

/// The result of `Baseline::advance`: the program to run next and the globals
/// whose values the runtime must compute again.
pub struct Step {
    from: Arc<Program>,
    program: Arc<Program>,
    affected: Vec<Global>,
    dropped: Vec<ExprId>,
    dependent: Vec<ExprId>,
    /// The number of expressions the step appended for the changed bodies.
    pub appended: usize,
    /// The number of subexpressions of the changed bodies that the step
    /// found among the closed subexpressions of the old bodies, where the old
    /// and the new body did not line up.
    pub matched: usize,
    /// The number of globals whose body differs from the previous revision.
    pub changed: usize,
    /// The number of globals whose bodies `advance` compared. It skips the
    /// bodies that both revisions store in the same chunks.
    pub compared: usize,
    /// The number of globals of the program.
    pub globals: usize,
}
impl Step {
    /// Return true if `program` is the program this step starts from.
    pub fn continues(&self, program: &Arc<Program>) -> bool {
        Arc::ptr_eq(&self.from, program)
    }
    /// The program to run. It is the program the step starts from, with the
    /// changed parts of the changed bodies appended and their globals bound
    /// to the new roots. A new root reaches the unchanged parts of its old
    /// body at their old IDs. Appended expressions carry the origins of the
    /// new revision. Every other expression keeps the origin of the revision
    /// it came from.
    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }
    /// The number of expressions of the program the step starts from.
    pub fn prefix(&self) -> usize {
        self.from.expressions.len()
    }
    /// The changed globals and every global that names one of them, directly
    /// or through other globals.
    pub fn affected(&self) -> &[Global] {
        &self.affected
    }
    /// The expressions of the old changed bodies that the new bodies do not
    /// use. The program still holds them, and no global reaches them. The
    /// list can include an expression that another body still uses when two
    /// bodies share an expression.
    pub fn dropped(&self) -> &[ExprId] {
        &self.dropped
    }
    /// The expressions in the bodies of the affected globals that name an
    /// affected global, directly or in a subexpression. Their values can
    /// differ from the values they had before the step. Every other
    /// expression the program holds evaluates as before.
    pub fn dependent(&self) -> &[ExprId] {
        &self.dependent
    }
}

impl Baseline {
    pub fn new(program: Arc<Program>) -> Self {
        Self {
            latest: program.clone(),
            program,
            index: None,
        }
    }
    /// The program the runtime holds after the steps accepted so far.
    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }
    /// Compare `next` with the revision accepted before it.
    ///
    /// Returns `None` when `next` does not define the same globals, when a
    /// body that the two programs share names an affected global, when the
    /// comparison runs out of budget, or when the appended bodies would make
    /// the program more than twice the size of `next`. The baseline is then
    /// unchanged and the caller must run `next` from scratch.
    pub fn advance(&mut self, next: &Arc<Program>) -> Option<Step> {
        if Arc::ptr_eq(next, &self.latest) {
            return Some(Step {
                from: self.program.clone(),
                program: self.program.clone(),
                affected: vec![],
                dropped: vec![],
                dependent: vec![],
                appended: 0,
                matched: 0,
                changed: 0,
                compared: 0,
                globals: next.globals.len(),
            });
        }
        let index = self.index.get_or_insert_with(|| Index::of(&self.program));
        let old = &self.program;
        let mut new_roots = Vec::with_capacity(index.names.len());
        let mut globals = next.globals.iter();
        for name in &index.names {
            match globals.next() {
                Some((global, root)) if global == name => new_roots.push(*root),
                _ => return None,
            }
        }
        if globals.next().is_some() {
            return None;
        }
        // Below `shared`, the two programs hold the same expressions, and a
        // root there has its whole body there.
        let shared = old
            .expressions
            .shared_prefix(&next.expressions)
            .min(index.first_forward);
        let mut budget = next
            .expressions
            .len()
            .max(old.expressions.len())
            .saturating_mul(8);
        let mut compared = vec![];
        let mut changed = vec![];
        let mut comparison = Comparison::default();
        for (position, (old_root, new_root)) in index.roots.iter().zip(&new_roots).enumerate() {
            if old_root == new_root && new_root.0 < shared {
                continue;
            }
            compared.push(position);
            if !comparison.same_body(old, *old_root, next, *new_root, &mut budget)? {
                changed.push(position);
            }
        }
        let total = index.names.len();
        if changed.is_empty() {
            self.latest = next.clone();
            return Some(Step {
                from: self.program.clone(),
                program: self.program.clone(),
                affected: vec![],
                dropped: vec![],
                dependent: vec![],
                appended: 0,
                matched: 0,
                changed: 0,
                compared: compared.len(),
                globals: total,
            });
        }
        let mut new_dependencies = Vec::with_capacity(changed.len());
        for position in &changed {
            new_dependencies.push(dependencies(
                next,
                new_roots[*position],
                &index.position,
                &mut budget,
            )?);
        }
        for position in &compared {
            if index.dependencies[*position].is_none() {
                index.dependencies[*position] = Some(dependencies(
                    old,
                    index.roots[*position],
                    &index.position,
                    &mut budget,
                )?);
            }
        }
        let mut readers: Vec<Vec<u32>> = vec![vec![]; total];
        let mut next_changed = changed.iter().zip(&new_dependencies).peekable();
        for position in &compared {
            let read = match next_changed.peek() {
                Some((changed, read)) if *changed == position => {
                    let read = *read;
                    next_changed.next();
                    read
                }
                _ => index.dependencies[*position].as_ref().unwrap(),
            };
            for dependency in read.iter() {
                readers[*dependency as usize].push(*position as u32);
            }
        }
        let mut is_affected = vec![false; total];
        let mut todo: Vec<u32> = changed.iter().map(|p| *p as u32).collect();
        for position in &todo {
            is_affected[*position as usize] = true;
        }
        while let Some(position) = todo.pop() {
            for reader in &readers[position as usize] {
                if !std::mem::replace(&mut is_affected[*reader as usize], true) {
                    todo.push(*reader);
                }
            }
        }
        let affected: Vec<usize> = (0..total).filter(|p| is_affected[*p]).collect();
        // `readers` lists only the compared bodies. A body below `shared`
        // that names an affected global would be affected too.
        if affected.iter().any(|p| index.first_reference[*p] < shared) {
            return None;
        }

        let mut patched = (**old).clone();
        let first_appended = patched.expressions.len();
        let mut patched_roots = Vec::with_capacity(changed.len());
        let mut merge = Merge::new(&mut patched, next, &mut comparison);
        for position in &changed {
            let root = merge.body(index.roots[*position], new_roots[*position], &mut budget)?;
            patched_roots.push(root);
        }
        let (dropped, matched) = merge.finish(&mut budget)?;
        for (position, root) in changed.iter().zip(&patched_roots) {
            patched.globals.insert(index.names[*position].clone(), *root);
        }
        if patched.expressions.len() > next.expressions.len().saturating_mul(2) {
            return None;
        }
        for ((position, root), read) in changed.iter().zip(patched_roots).zip(new_dependencies) {
            index.roots[*position] = root;
            index.dependencies[*position] = Some(read);
        }
        let mut dependent = vec![];
        for position in &affected {
            let read = index.dependencies[*position].as_ref().unwrap();
            if read.iter().any(|dependency| is_affected[*dependency as usize]) {
                dependents(
                    &patched,
                    index.roots[*position],
                    &index.position,
                    &is_affected,
                    &mut dependent,
                    &mut budget,
                )?;
            }
        }
        // An appended expression has its children below it or among the
        // expressions of the old program. `first_reference` needs no update:
        // `shared` never exceeds `first_forward`, and every appended
        // expression is at or above it.
        index.first_forward = index.first_forward.min(first_appended);
        let step = Step {
            from: self.program.clone(),
            appended: patched.expressions.len() - first_appended,
            program: Arc::new(patched),
            affected: affected.iter().map(|p| index.names[*p].clone()).collect(),
            dropped,
            dependent,
            matched,
            changed: changed.len(),
            compared: compared.len(),
            globals: total,
        };
        self.program = step.program.clone();
        self.latest = next.clone();
        Some(step)
    }
}

impl Index {
    fn of(program: &Program) -> Self {
        let names: Vec<Global> = program.globals.keys().cloned().collect();
        let roots: Vec<ExprId> = program.globals.values().copied().collect();
        let position: HashMap<Global, u32> = names
            .iter()
            .enumerate()
            .map(|(position, name)| (name.clone(), position as u32))
            .collect();
        let mut first_reference = vec![usize::MAX; names.len()];
        let mut first_forward = usize::MAX;
        for (id, expression) in program.expressions.iter().enumerate() {
            if let Kind::Global(global) = &expression.kind {
                if let Some(position) = position.get(global) {
                    let first = &mut first_reference[*position as usize];
                    *first = (*first).min(id);
                }
            }
            if first_forward == usize::MAX {
                children(&expression.kind, &mut |child| {
                    if child.0 >= id {
                        first_forward = id;
                    }
                });
            }
        }
        Self {
            dependencies: vec![None; names.len()],
            names,
            roots,
            position,
            first_reference,
            first_forward,
        }
    }
}

/// Return the positions of the globals that the body at `root` names, in
/// ascending order, or `None` when the walk runs out of `budget`.
fn dependencies(
    program: &Program,
    root: ExprId,
    position: &HashMap<Global, u32>,
    budget: &mut usize,
) -> Option<Arc<[u32]>> {
    let mut found = vec![];
    let mut todo = vec![root];
    while let Some(id) = todo.pop() {
        *budget = budget.checked_sub(1)?;
        let kind = &program.expressions.get(id.0)?.kind;
        if let Kind::Global(global) = kind {
            // A global outside `position` has no body in the program.
            if let Some(position) = position.get(global) {
                found.push(*position);
            }
        }
        children(kind, &mut |child| todo.push(child));
    }
    found.sort_unstable();
    found.dedup();
    Some(found.into())
}

/// Call `visit` with every expression that `kind` holds directly.
pub fn children(kind: &Kind, visit: &mut impl FnMut(ExprId)) {
    match kind {
        Kind::Lam(_, body) | Kind::Select(body, _) => visit(*body),
        Kind::App(function, arguments) => {
            visit(*function);
            arguments.iter().for_each(|a| visit(*a));
        }
        Kind::Let(bindings, body) => {
            bindings.iter().for_each(|(_, e)| visit(*e));
            visit(*body);
        }
        Kind::Case(scrutinee, arms) => {
            visit(*scrutinee);
            arms.iter().for_each(|(_, e)| visit(*e));
        }
        Kind::Tuple(items) => items.iter().for_each(|e| visit(*e)),
        Kind::Record(fields) => fields.iter().for_each(|(_, e)| visit(*e)),
        Kind::Dict(fields) => fields.iter().for_each(|(_, e)| visit(*e)),
        Kind::RecordUpdate(base, fields) => {
            visit(*base);
            fields.iter().for_each(|(_, e)| visit(*e));
        }
        Kind::Rational(_)
        | Kind::Lit(_)
        | Kind::Local(_)
        | Kind::Global(_)
        | Kind::Prim(_)
        | Kind::Host(..)
        | Kind::Ctor(..)
        | Kind::Unsupported(_) => {}
    }
}

/// Call `visit` with every local that `kind` binds.
fn binders(kind: &Kind, visit: &mut impl FnMut(LocalId)) {
    fn pattern(of: &Pattern, visit: &mut impl FnMut(LocalId)) {
        match of {
            Pattern::Bind(id) => visit(*id),
            Pattern::As(id, inner) => {
                visit(*id);
                pattern(inner, visit);
            }
            Pattern::Ctor(_, items) | Pattern::Tuple(items) => {
                items.iter().for_each(|p| pattern(p, visit))
            }
            Pattern::Record(fields) => fields.iter().for_each(|(_, id)| visit(*id)),
            Pattern::Wildcard | Pattern::Lit(_) => {}
        }
    }
    match kind {
        Kind::Lam(parameter, _) => visit(*parameter),
        Kind::Let(bindings, _) => bindings.iter().for_each(|(local, _)| visit(*local)),
        Kind::Case(_, arms) => arms.iter().for_each(|(p, _)| pattern(p, visit)),
        _ => {}
    }
}

/// Replace every expression ID and local ID that `kind` holds directly.
fn rewrite(
    kind: &mut Kind,
    expression: &mut impl FnMut(&mut ExprId),
    local: &mut impl FnMut(&mut LocalId),
) {
    match kind {
        Kind::Local(id) => local(id),
        Kind::Lam(parameter, body) => {
            local(parameter);
            expression(body);
        }
        Kind::Select(body, _) => expression(body),
        Kind::App(function, arguments) => {
            expression(function);
            arguments.iter_mut().for_each(expression);
        }
        Kind::Let(bindings, body) => {
            for (name, value) in bindings {
                local(name);
                expression(value);
            }
            expression(body);
        }
        Kind::Case(scrutinee, arms) => {
            expression(scrutinee);
            for (pattern, body) in arms {
                rewrite_pattern(pattern, local);
                expression(body);
            }
        }
        Kind::Tuple(items) => items.iter_mut().for_each(expression),
        Kind::Record(fields) => fields.iter_mut().for_each(|(_, e)| expression(e)),
        Kind::Dict(fields) => fields.iter_mut().for_each(|(_, e)| expression(e)),
        Kind::RecordUpdate(base, fields) => {
            expression(base);
            fields.iter_mut().for_each(|(_, e)| expression(e));
        }
        Kind::Rational(_)
        | Kind::Lit(_)
        | Kind::Global(_)
        | Kind::Prim(_)
        | Kind::Host(..)
        | Kind::Ctor(..)
        | Kind::Unsupported(_) => {}
    }
}
fn rewrite_pattern(pattern: &mut Pattern, local: &mut impl FnMut(&mut LocalId)) {
    match pattern {
        Pattern::Bind(id) => local(id),
        Pattern::As(id, inner) => {
            local(id);
            rewrite_pattern(inner, local);
        }
        Pattern::Ctor(_, items) | Pattern::Tuple(items) => {
            items.iter_mut().for_each(|p| rewrite_pattern(p, local))
        }
        Pattern::Record(fields) => fields.iter_mut().for_each(|(_, id)| local(id)),
        Pattern::Wildcard | Pattern::Lit(_) => {}
    }
}

/// Append to `out` every expression of the body at `root` that names an
/// affected global, directly or in a subexpression. `position` gives the
/// position of a global and `is_affected` says whether the global at a
/// position is affected. Returns `None` when the walk runs out of `budget`.
fn dependents(
    program: &Program,
    root: ExprId,
    position: &HashMap<Global, u32>,
    is_affected: &[bool],
    out: &mut Vec<ExprId>,
    budget: &mut usize,
) -> Option<()> {
    // `visited[i]` is an expression, the index of its parent in `visited`,
    // and whether `out` already lists it.
    let mut visited: Vec<(ExprId, usize, bool)> = vec![];
    let mut todo = vec![(root, usize::MAX)];
    while let Some((id, parent)) = todo.pop() {
        *budget = budget.checked_sub(1)?;
        let kind = &program.expressions.get(id.0)?.kind;
        let here = visited.len();
        visited.push((id, parent, false));
        if let Kind::Global(global) = kind {
            if position.get(global).is_some_and(|p| is_affected[*p as usize]) {
                let mut at = here;
                while at != usize::MAX && !visited[at].2 {
                    visited[at].2 = true;
                    out.push(visited[at].0);
                    at = visited[at].1;
                }
            }
        }
        children(kind, &mut |child| todo.push((child, here)));
    }
    Some(())
}

/// What `analyse` found about one expression.
#[derive(Clone, Copy)]
struct Shape {
    /// A hash of the expression that ignores expression IDs and local IDs.
    /// Two expressions that `Comparison::same_body` calls the same have the
    /// same hash.
    hash: u64,
    /// True if the expression reads no local that is bound outside it.
    closed: bool,
}

/// Record the `Shape` of every expression of the body at `root` in `shapes`.
/// A local bound outside `root` counts as bound outside every expression.
/// Returns `None` when the walk runs out of `budget`.
fn analyse(
    program: &Program,
    root: ExprId,
    shapes: &mut IdMap<ExprId, Shape>,
    budget: &mut usize,
) -> Option<()> {
    // The walk numbers expressions in the order it enters them, from 1. A
    // binder is entered before the expressions inside it, so an expression
    // is closed when every local it reads was bound at its own number or
    // later.
    let mut entered: IdMap<ExprId, u32> = IdMap::default();
    let mut bound_at: IdMap<LocalId, u32> = IdMap::default();
    // The binders the walk is inside, each with the number of entries of
    // `shadowed` before it, and what `bound_at` held for each local they
    // bind. Two binders of one body can bind the same local after `Merge`
    // has kept an old expression inside a new one.
    let mut scopes: Vec<(ExprId, usize)> = vec![];
    let mut shadowed: Vec<(LocalId, Option<u32>)> = vec![];
    // The lowest `bound_at` of the locals an expression reads.
    let mut lowest: IdMap<ExprId, u32> = IdMap::default();
    let mut next = 1;
    let mut todo = vec![(root, false)];
    while let Some((id, leaving)) = todo.pop() {
        let kind = &program.expressions.get(id.0)?.kind;
        if !leaving {
            *budget = budget.checked_sub(1)?;
            if entered.contains_key(&id) {
                continue;
            }
            entered.insert(id, next);
            let scope = shadowed.len();
            binders(kind, &mut |local| shadowed.push((local, bound_at.insert(local, next))));
            if shadowed.len() > scope {
                scopes.push((id, scope));
            }
            next += 1;
            todo.push((id, true));
            children(kind, &mut |child| todo.push((child, false)));
            continue;
        }
        if let Some((_, scope)) = scopes.pop_if(|(binder, _)| *binder == id) {
            for (local, previous) in shadowed.drain(scope..).rev() {
                match previous {
                    Some(previous) => bound_at.insert(local, previous),
                    None => bound_at.remove(&local),
                };
            }
        }
        let mut hash = HashState::default();
        let mut low = u32::MAX;
        match kind {
            Kind::Rational(decimal) => {
                hash.word(1);
                hash.hashed(decimal.significand());
                hash.hashed(decimal.exponent());
            }
            Kind::Lit(literal) => {
                hash.word(2);
                match literal {
                    Literal::Float(value) => hash.word(value.to_bits()),
                    Literal::Int(value) => hash.word(*value as u64),
                    Literal::String(text) => hash.text(text),
                    Literal::Integer(value) => hash.hashed(value),
                    Literal::Unit => {}
                }
            }
            Kind::Local(local) => {
                hash.word(3);
                low = bound_at.get(local).copied().unwrap_or(0);
            }
            Kind::Global(global) => {
                hash.word(4);
                hash.hashed(global);
            }
            Kind::Prim(name) => {
                hash.word(5);
                hash.text(name);
            }
            Kind::Host(name, _) => {
                hash.word(6);
                hash.hashed(name);
            }
            Kind::Ctor(name, arity) => {
                hash.word(7);
                hash.hashed(name);
                hash.word(*arity as u64);
            }
            Kind::Lam(..) => hash.word(8),
            Kind::App(_, arguments) => {
                hash.word(9);
                hash.word(arguments.len() as u64);
            }
            Kind::Let(bindings, _) => {
                hash.word(10);
                hash.word(bindings.len() as u64);
            }
            Kind::Case(_, arms) => {
                hash.word(11);
                hash.word(arms.len() as u64);
            }
            Kind::Tuple(items) => {
                hash.word(12);
                hash.word(items.len() as u64);
            }
            Kind::Record(fields) => {
                hash.word(13);
                fields.iter().for_each(|(name, _)| hash.text(name));
            }
            Kind::RecordUpdate(_, fields) => {
                hash.word(14);
                fields.iter().for_each(|(name, _)| hash.text(name));
            }
            Kind::Select(_, field) => {
                hash.word(15);
                match field {
                    Field::Named(name) | Field::Super(name) => hash.text(name),
                    Field::Index(index) => hash.word(*index as u64),
                    Field::Method(interface, name) => {
                        hash.text(interface);
                        hash.text(name);
                    }
                }
            }
            Kind::Dict(fields) => {
                hash.word(16);
                hash.word(fields.len() as u64);
            }
            Kind::Unsupported(_) => hash.word(17),
        }
        children(kind, &mut |child| {
            if let Some(shape) = shapes.get(&child) {
                hash.word(shape.hash);
            }
            low = low.min(lowest.get(&child).copied().unwrap_or(u32::MAX));
        });
        lowest.insert(id, low);
        shapes.insert(
            id,
            Shape {
                hash: hash.0,
                closed: low >= entered[&id],
            },
        );
    }
    Some(())
}

/// The running hash of one expression in `analyse`.
#[derive(Default)]
struct HashState(u64);
impl HashState {
    fn word(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn text(&mut self, text: &str) {
        self.hashed(text);
    }
    fn hashed<T: std::hash::Hash + ?Sized>(&mut self, value: &T) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut hasher);
        self.word(hasher.finish());
    }
}

/// Return true if `kind` holds no expressions. A cell for such an expression
/// costs as much to make as to keep.
fn is_leaf(kind: &Kind) -> bool {
    let mut leaf = true;
    children(kind, &mut |_| leaf = false);
    leaf
}

/// A step of `Merge`.
enum Task {
    /// Find or build the expression of `target` for an expression of
    /// `source`. The first field is the expression of the old body at the
    /// same place, if the two bodies line up there.
    Visit(Option<ExprId>, ExprId),
    /// Every child of the `source` expression has an expression of `target`.
    /// Keep the old expression if its children are those, or append a new
    /// one. The last field is the number of entries of `Merge::pairs` before
    /// the pairs of this expression's children.
    Build(Option<ExprId>, ExprId, usize),
}

/// The largest expression, in nodes, that `Merge` looks up among the closed
/// expressions of the old body when the two bodies line up at its place.
const LOOKUP_NODES: u32 = 256;

/// The state of building the changed bodies of `source`, the new revision,
/// in `target`, a copy of the program the runtime holds.
struct Merge<'a> {
    target: &'a mut Program,
    source: &'a Program,
    /// `backward` maps each local of `source` seen so far to the local of
    /// `target` that stands for it: the local of the old body where the two
    /// bodies line up, and a new local elsewhere.
    comparison: &'a mut Comparison,
    /// The expression of `target` that stands for each expression of
    /// `source` visited so far, and the number of nodes of that expression.
    copies: IdMap<ExprId, (ExprId, u32)>,
    /// The pairs of children of the lined-up expressions whose `Task::Build`
    /// has not run yet.
    pairs: Vec<(ExprId, ExprId)>,
    first_local: usize,
    /// The new locals of `target` and the locals of `source` they stand for.
    names: Vec<(LocalId, LocalId)>,
    /// The old expressions that a new expression replaced.
    replaced: Vec<ExprId>,
    /// The roots of the old subtrees that line up with nothing.
    unpaired: Vec<ExprId>,
    /// The old expressions that stand for a new expression at another place.
    matched: Vec<ExprId>,
    /// The number of places of the current body where the old and the new
    /// expression differ in kind or in a literal. An edit of one literal
    /// gives one. An inserted or removed list element gives one for every
    /// element after it, because each lines up with its neighbour.
    differences: usize,
    /// The shapes of the new expressions that `find` has looked up.
    new_shapes: IdMap<ExprId, Shape>,
    /// The closed expressions of the old body by hash. `None` until the
    /// first lookup in the current body.
    old_closed: Option<HashMap<u64, Vec<ExprId>>>,
    old_root: ExprId,
    lookup: Comparison,
}
impl<'a> Merge<'a> {
    fn new(target: &'a mut Program, source: &'a Program, comparison: &'a mut Comparison) -> Self {
        comparison.reset();
        Self {
            first_local: target.next_local,
            target,
            source,
            comparison,
            copies: IdMap::default(),
            pairs: vec![],
            names: vec![],
            replaced: vec![],
            unpaired: vec![],
            matched: vec![],
            differences: 0,
            new_shapes: IdMap::default(),
            old_closed: None,
            old_root: ExprId(0),
            lookup: Comparison::default(),
        }
    }

    /// Return the expression of `target` that is the body at `new_root` of
    /// `source`. `old_root` is the body the same global has in `target`.
    /// Returns `None` when the walk runs out of `budget`.
    fn body(&mut self, old_root: ExprId, new_root: ExprId, budget: &mut usize) -> Option<ExprId> {
        self.old_root = old_root;
        self.old_closed = None;
        self.differences = 0;
        let mut todo = vec![Task::Visit(Some(old_root), new_root)];
        while let Some(task) = todo.pop() {
            *budget = budget.checked_sub(1)?;
            match task {
                Task::Visit(old, new) => {
                    if self.copies.contains_key(&new) {
                        self.unpaired.extend(old);
                        continue;
                    }
                    let kind = &self.source.expressions.get(new.0)?.kind;
                    let lined_up = match old {
                        Some(old) => self.comparison.pair(&self.target.expressions[old.0].kind, kind),
                        None => false,
                    };
                    if lined_up {
                        todo.push(Task::Build(old, new, self.pairs.len()));
                        for (old, new) in self.comparison.todo.drain(..) {
                            self.pairs.push((old, new));
                            todo.push(Task::Visit(Some(old), new));
                        }
                        continue;
                    }
                    if old.is_some() {
                        self.differences += 1;
                        self.unpaired.extend(old);
                    }
                    if let Some(found) = self.find(new, budget)? {
                        self.copies.insert(new, (found, LOOKUP_NODES + 1));
                        self.matched.push(found);
                        continue;
                    }
                    todo.push(Task::Build(None, new, self.pairs.len()));
                    children(kind, &mut |child| todo.push(Task::Visit(None, child)));
                }
                Task::Build(old, new, pairs) => {
                    let original = &self.source.expressions[new.0];
                    let mut nodes = 1u32;
                    children(&original.kind, &mut |child| {
                        nodes = nodes.saturating_add(self.copies[&child].1)
                    });
                    if let Some(old) = old {
                        // `pair` found the two expressions the same up to
                        // their children.
                        let same = self.pairs[pairs..]
                            .iter()
                            .all(|(old, new)| self.copies[new].0 == *old);
                        self.pairs.truncate(pairs);
                        if same {
                            self.copies.insert(new, (old, nodes));
                            continue;
                        }
                        self.replaced.push(old);
                        // After a second difference the two bodies are
                        // probably shifted against each other, and this
                        // expression can be at another place of the old one.
                        if self.differences > 1 && nodes <= LOOKUP_NODES {
                            if let Some(found) = self.find(new, budget)? {
                                self.copies.insert(new, (found, nodes));
                                self.matched.push(found);
                                continue;
                            }
                        }
                    }
                    let mut kind = original.kind.clone();
                    let (copies, locals) = (&self.copies, &mut self.comparison.backward);
                    let (first_local, names) = (self.first_local, &mut self.names);
                    rewrite(
                        &mut kind,
                        &mut |id| *id = copies[id].0,
                        &mut |id| {
                            *id = *locals.entry(*id).or_insert_with(|| {
                                let fresh = LocalId(first_local + names.len());
                                names.push((fresh, *id));
                                fresh
                            });
                        },
                    );
                    let id = self.target.push(original.origin, kind);
                    self.copies.insert(new, (id, nodes));
                }
            }
        }
        self.copies.get(&new_root).map(|(id, _)| *id)
    }

    /// Return a closed expression of the old body that is the same as the
    /// expression `new` of `source`, or `Some(None)` if there is none.
    /// Returns `None` when a walk runs out of `budget`.
    fn find(&mut self, new: ExprId, budget: &mut usize) -> Option<Option<ExprId>> {
        if is_leaf(&self.source.expressions[new.0].kind) {
            return Some(None);
        }
        if !self.new_shapes.contains_key(&new) {
            analyse(self.source, new, &mut self.new_shapes, budget)?;
        }
        let shape = self.new_shapes[&new];
        if !shape.closed {
            return Some(None);
        }
        if self.old_closed.is_none() {
            let mut shapes = IdMap::default();
            analyse(self.target, self.old_root, &mut shapes, budget)?;
            let mut closed: HashMap<u64, Vec<ExprId>> = HashMap::new();
            for (id, shape) in shapes {
                if shape.closed && !is_leaf(&self.target.expressions[id.0].kind) {
                    closed.entry(shape.hash).or_default().push(id);
                }
            }
            // The order of a `HashMap` differs between runs.
            closed.values_mut().for_each(|ids| ids.sort_unstable());
            self.old_closed = Some(closed);
        }
        let Some(candidates) = self.old_closed.as_ref().unwrap().get(&shape.hash) else {
            return Some(None);
        };
        for candidate in candidates {
            if self
                .lookup
                .same_body(self.target, *candidate, self.source, new, budget)?
            {
                return Some(Some(*candidate));
            }
        }
        Some(None)
    }

    /// Name the new locals and return the expressions of the old bodies that
    /// the new bodies do not use, with the number of expressions `find`
    /// found. Returns `None` when a walk runs out of `budget`.
    fn finish(self, budget: &mut usize) -> Option<(Vec<ExprId>, usize)> {
        for (fresh, original) in &self.names {
            if let Some(name) = self.source.local_names.get(original) {
                self.target.local_names.insert(*fresh, name.clone());
            }
        }
        self.target.next_local = self.first_local + self.names.len();
        // An expression that `find` returned is in use, with everything
        // below it, although its old place lined up with nothing.
        let mut used: IdMap<ExprId, ()> = IdMap::default();
        let mut todo = self.matched.clone();
        while let Some(id) = todo.pop() {
            *budget = budget.checked_sub(1)?;
            if used.insert(id, ()).is_none() {
                children(&self.target.expressions[id.0].kind, &mut |child| todo.push(child));
            }
        }
        let mut dropped: Vec<ExprId> = self
            .replaced
            .into_iter()
            .filter(|id| !used.contains_key(id))
            .collect();
        let mut todo = self.unpaired;
        while let Some(id) = todo.pop() {
            *budget = budget.checked_sub(1)?;
            if !used.contains_key(&id) {
                dropped.push(id);
                children(&self.target.expressions[id.0].kind, &mut |child| todo.push(child));
            }
        }
        Some((dropped, self.matched.len()))
    }
}

/// The state of one comparison of two bodies. `advance` uses one value for
/// every body so the maps keep their storage.
#[derive(Default)]
struct Comparison {
    todo: Vec<(ExprId, ExprId)>,
    /// The local of the new body that stands for each local of the old body.
    forward: IdMap<LocalId, LocalId>,
    backward: IdMap<LocalId, LocalId>,
    /// The pairs of locals that `bind` recorded, in order.
    bound: Vec<(LocalId, LocalId)>,
}
impl Comparison {
    /// Return true if the two bodies are the same expression up to the IDs of
    /// their expressions and of the locals they bind. Origins do not count.
    /// Returns `None` when the walk runs out of `budget`.
    fn same_body(
        &mut self,
        old: &Program,
        old_root: ExprId,
        new: &Program,
        new_root: ExprId,
        budget: &mut usize,
    ) -> Option<bool> {
        self.reset();
        self.todo.push((old_root, new_root));
        while let Some((a, b)) = self.todo.pop() {
            *budget = budget.checked_sub(1)?;
            let (Some(a), Some(b)) = (old.expressions.get(a.0), new.expressions.get(b.0)) else {
                return Some(false);
            };
            if !self.same_kind(&a.kind, &b.kind) {
                return Some(false);
            }
        }
        Some(true)
    }
    fn reset(&mut self) {
        self.todo.clear();
        self.forward.clear();
        self.backward.clear();
        self.bound.clear();
    }
    /// Return true if `a` and `b` are the same expression up to the IDs of
    /// their children and of the locals they bind. Then `todo` holds the
    /// pairs of their children and the comparison has recorded the pairs of
    /// their locals. Otherwise the comparison is as it was before the call.
    fn pair(&mut self, a: &Kind, b: &Kind) -> bool {
        let bound = self.bound.len();
        self.todo.clear();
        if self.same_kind(a, b) {
            return true;
        }
        self.todo.clear();
        for (a, b) in self.bound.drain(bound..) {
            self.forward.remove(&a);
            self.backward.remove(&b);
        }
        false
    }
    /// Record that `a` and `b` are the same local. Returns false if either
    /// already stands for another local.
    fn bind(&mut self, a: LocalId, b: LocalId) -> bool {
        match (self.forward.get(&a), self.backward.get(&b)) {
            (None, None) => {
                self.forward.insert(a, b);
                self.backward.insert(b, a);
                self.bound.push((a, b));
                true
            }
            (Some(x), Some(y)) => *x == b && *y == a,
            _ => false,
        }
    }
    fn pairs<'a>(
        &mut self,
        a: impl ExactSizeIterator<Item = &'a ExprId>,
        b: impl ExactSizeIterator<Item = &'a ExprId>,
    ) -> bool {
        if a.len() != b.len() {
            return false;
        }
        self.todo.extend(a.copied().zip(b.copied()));
        true
    }
    fn fields<Name: PartialEq>(&mut self, a: &[(Name, ExprId)], b: &[(Name, ExprId)]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|((name, x), (other, y))| {
                self.todo.push((*x, *y));
                name == other
            })
    }
    fn same_kind(&mut self, a: &Kind, b: &Kind) -> bool {
        match (a, b) {
            (Kind::Lit(a), Kind::Lit(b)) => same_literal(a, b),
            // A use comes after its binder: `same_body` visits a binder
            // before the expressions inside it.
            (Kind::Local(a), Kind::Local(b)) => self.forward.get(a) == Some(b),
            (Kind::Lam(a, x), Kind::Lam(b, y)) => {
                self.todo.push((*x, *y));
                self.bind(*a, *b)
            }
            (Kind::Select(x, a), Kind::Select(y, b)) => {
                self.todo.push((*x, *y));
                a == b
            }
            (Kind::App(f, xs), Kind::App(g, ys)) => {
                self.todo.push((*f, *g));
                self.pairs(xs.iter(), ys.iter())
            }
            (Kind::Let(xs, x), Kind::Let(ys, y)) => {
                self.todo.push((*x, *y));
                xs.len() == ys.len()
                    && xs.iter().zip(ys).all(|((a, x), (b, y))| {
                        self.todo.push((*x, *y));
                        self.bind(*a, *b)
                    })
            }
            (Kind::Case(x, xs), Kind::Case(y, ys)) => {
                self.todo.push((*x, *y));
                xs.len() == ys.len()
                    && xs.iter().zip(ys).all(|((p, x), (q, y))| {
                        self.todo.push((*x, *y));
                        self.same_pattern(p, q)
                    })
            }
            (Kind::Tuple(xs), Kind::Tuple(ys)) => self.pairs(xs.iter(), ys.iter()),
            (Kind::Record(xs), Kind::Record(ys)) => self.fields(xs, ys),
            (Kind::Dict(xs), Kind::Dict(ys)) => self.fields(xs, ys),
            (Kind::RecordUpdate(x, xs), Kind::RecordUpdate(y, ys)) => {
                self.todo.push((*x, *y));
                self.fields(xs, ys)
            }
            (Kind::Rational(a), Kind::Rational(b)) => a == b,
            (Kind::Global(a), Kind::Global(b)) => a == b,
            (Kind::Prim(a), Kind::Prim(b)) => a == b,
            (Kind::Host(a, s), Kind::Host(b, t)) => a == b && s == t,
            (Kind::Ctor(a, m), Kind::Ctor(b, n)) => a == b && m == n,
            (Kind::Unsupported(a), Kind::Unsupported(b)) => a == b,
            _ => false,
        }
    }
    fn same_pattern(&mut self, a: &Pattern, b: &Pattern) -> bool {
        match (a, b) {
            (Pattern::Wildcard, Pattern::Wildcard) => true,
            (Pattern::Bind(a), Pattern::Bind(b)) => self.bind(*a, *b),
            (Pattern::As(a, p), Pattern::As(b, q)) => self.bind(*a, *b) && self.same_pattern(p, q),
            (Pattern::Lit(a), Pattern::Lit(b)) => same_literal(a, b),
            (Pattern::Ctor(a, ps), Pattern::Ctor(b, qs)) => a == b && self.same_patterns(ps, qs),
            (Pattern::Tuple(ps), Pattern::Tuple(qs)) => self.same_patterns(ps, qs),
            (Pattern::Record(xs), Pattern::Record(ys)) => {
                xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys)
                        .all(|((name, a), (other, b))| name == other && self.bind(*a, *b))
            }
            _ => false,
        }
    }
    fn same_patterns(&mut self, a: &[Pattern], b: &[Pattern]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.same_pattern(a, b))
    }
}
/// Compare floats by their bits, so that a NaN equals itself and 0.0 differs
/// from -0.0.
fn same_literal(a: &Literal, b: &Literal) -> bool {
    match (a, b) {
        (Literal::Float(a), Literal::Float(b)) => a.to_bits() == b.to_bits(),
        _ => a == b,
    }
}
