//! Sharing of rows: one cell for each call of a function parameter with the
//! same argument cells.
//!
//! A row site is an expression in argument position that applies a lambda
//! parameter, such as `f x` in `map f xs = foldr (\x acc -> f x : acc) [] xs`.
//! Its value depends only on the cells of the locals it reads, here the cells
//! of `f` and `x`. A session with rows keeps a table from a row site and
//! those cells to the cell of the expression, and hands the same cell to
//! every later use with the same key. `closed.rs` does the same for
//! expressions that read no local at all.
//!
//! Within one run this shares the work of two equal calls. Its purpose is the
//! next run of a kept session (`Session::advance`): `map f xs` over a list in
//! which one element changed finds the cells of the other rows, evaluated or
//! not, and those cells in turn are the keys of the rows of the next `map`.
//! The call memo cannot do this: it returns the old result in a new cell, and
//! the next stage looks its rows up by cell.
//!
//! The table costs one lookup for each use of a row site and nothing for any
//! other expression: `Session::closed_cell` classifies an expression once and
//! stores the answer in the table that `delay` reads anyway.
use super::*;
use index_hash::{IndexHasher, WordHasher};
use std::hash::BuildHasherDefault;

/// The largest number of locals a row site reads. An expression that reads
/// more is not a row site.
pub(super) const MAX_FREE: usize = 4;
/// The largest number of expression nodes `site` visits to classify one
/// expression. A larger expression is not a row site.
const NODE_LIMIT: usize = 64;
const NO_CELL: usize = usize::MAX;

/// A row site and the cells of the locals it reads, in the order of
/// `Rows::sites`. Unused entries of `cells` hold `NO_CELL`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key {
    expr: usize,
    cells: [usize; MAX_FREE],
}
impl Key {
    /// The cells of the locals the row reads.
    #[cfg(not(any(feature = "incremental", feature = "compact-captures")))]
    pub(super) fn cells(&self) -> impl Iterator<Item = CellId> + '_ {
        self.cells
            .iter()
            .filter(|cell| **cell != NO_CELL)
            .map(|cell| CellId(*cell))
    }
}

/// The locals a row site reads.
#[derive(Clone, Copy)]
struct Site {
    free: [LocalId; MAX_FREE],
    len: usize,
}

/// The row table of a session.
#[derive(Default, Clone)]
pub(super) struct Rows {
    enabled: bool,
    /// One bit per local: set if a `Kind::Lam` binds it.
    parameters: Vec<u64>,
    /// The number of expressions of the program that `parameters` covers.
    scanned: usize,
    sites: HashMap<usize, Site, BuildHasherDefault<IndexHasher>>,
    cells: HashMap<Key, ThunkId, BuildHasherDefault<WordHasher>>,
}
impl Rows {
    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }
    pub(super) fn len(&self) -> usize {
        self.cells.len()
    }
    /// Record the parameters of the lambdas among the expressions of
    /// `program` that an earlier call did not see.
    fn scan(&mut self, program: &Program) {
        for expression in program.expressions.iter_from(self.scanned) {
            if let Kind::Lam(parameter, _) = &expression.kind {
                let word = parameter.0 / 64;
                if self.parameters.len() <= word {
                    self.parameters.resize(word + 1, 0);
                }
                self.parameters[word] |= 1 << (parameter.0 % 64);
            }
        }
        self.scanned = program.expressions.len();
    }
    fn is_parameter(&self, local: LocalId) -> bool {
        self.parameters
            .get(local.0 / 64)
            .is_some_and(|word| word & (1 << (local.0 % 64)) != 0)
    }
    /// Drop every row whose site is in `sites` or whose key holds a cell of
    /// `cells`. `cells` must be sorted.
    #[cfg(not(feature = "incremental"))]
    pub(super) fn forget<'a>(&mut self, sites: impl Iterator<Item = &'a ExprId>, cells: &[usize]) {
        if self.cells.is_empty() {
            return;
        }
        let sites: std::collections::HashSet<usize, BuildHasherDefault<IndexHasher>> =
            sites.map(|site| site.0).collect();
        self.cells.retain(|key, _| {
            !sites.contains(&key.expr)
                && !key.cells.iter().any(|cell| cells.binary_search(cell).is_ok())
        });
    }
    /// The rows of the table: each key with its cell.
    #[cfg(not(any(feature = "incremental", feature = "compact-captures")))]
    pub(super) fn entries(&self) -> Vec<(Key, ThunkId)> {
        self.cells.iter().map(|(key, cell)| (*key, *cell)).collect()
    }
    /// Replace every cell of the table with `moved` of it, and drop the rows
    /// that hold a cell for which `moved` returns `None`.
    #[cfg(not(any(feature = "incremental", feature = "compact-captures")))]
    pub(super) fn retain_moved(&mut self, moved: impl Fn(usize) -> Option<usize>) {
        self.cells = std::mem::take(&mut self.cells)
            .into_iter()
            .filter_map(|(mut key, cell)| {
                for cell in key.cells.iter_mut().filter(|cell| **cell != NO_CELL) {
                    *cell = moved(*cell)?;
                }
                Some((key, ThunkId(moved(cell.0)?)))
            })
            .collect();
    }
}

impl Session {
    /// Make this session share rows from now on. Only a
    /// `Provenance::ResultOnly` session shares them.
    pub(super) fn share_rows(&mut self) {
        self.rows.enabled = true;
        self.rows.scan(&self.program);
    }
    /// Record the lambdas of the expressions that `Session::advance` added.
    #[cfg(not(feature = "incremental"))]
    pub(super) fn scan_rows(&mut self) {
        if self.rows.enabled {
            self.rows.scan(&self.program);
        }
    }
    /// Return true and record the locals `expr` reads if `expr` is a row
    /// site: a call of a lambda parameter that reads at most `MAX_FREE`
    /// locals.
    pub(super) fn row_site(&mut self, expr: ExprId) -> bool {
        let Kind::App(function, _) = &self.program.expressions[expr.0].kind else {
            return false;
        };
        let Kind::Local(function) = &self.program.expressions[function.0].kind else {
            return false;
        };
        if !self.rows.is_parameter(*function) {
            return false;
        }
        let mut site = Site {
            free: [LocalId(0); MAX_FREE],
            len: 0,
        };
        let mut nodes = NODE_LIMIT;
        if !free_locals(&self.program, expr, &mut Vec::new(), &mut nodes, &mut site) {
            return false;
        }
        self.rows.sites.insert(expr.0, site);
        true
    }
    /// Return the cell that every use of row site `expr` with the cells that
    /// `env` binds to its locals shares. The first such use allocates it.
    pub(super) fn row_cell(&mut self, expr: ExprId, env: EnvId) -> ThunkId {
        let site = self.rows.sites[&expr.0];
        let mut key = Key {
            expr: expr.0,
            cells: [NO_CELL; MAX_FREE],
        };
        for (cell, local) in key.cells.iter_mut().zip(&site.free[..site.len]) {
            match self.local(env, *local) {
                Some(thunk) => *cell = self.cell_id(thunk).0,
                // Evaluation reports the unbound local.
                None => return self.delay_expression(expr, env),
            }
        }
        if let Some(cell) = self.rows.cells.get(&key) {
            self.stats.row_hits += 1;
            return *cell;
        }
        let cell = self.delay_expression(expr, env);
        // An interrupted inspection truncates the thunks it allocated.
        if self.inspection.is_none() {
            self.stats.row_cells += 1;
            self.rows.cells.insert(key, cell);
        }
        cell
    }
}

/// Add to `site` every local that `expr` reads and that is not in `bound` or
/// bound inside `expr`. Returns false when `expr` reads more than `MAX_FREE`
/// such locals, holds a host call or an unsupported expression, or has more
/// nodes than `nodes`.
fn free_locals(
    program: &Program,
    expr: ExprId,
    bound: &mut Vec<LocalId>,
    nodes: &mut usize,
    site: &mut Site,
) -> bool {
    if *nodes == 0 {
        return false;
    }
    *nodes -= 1;
    let scope = bound.len();
    let mut all = |exprs: &mut dyn Iterator<Item = ExprId>, bound: &mut Vec<LocalId>| {
        for e in exprs {
            if !free_locals(program, e, bound, nodes, site) {
                return false;
            }
        }
        true
    };
    let result = match &program.expressions[expr.0].kind {
        Kind::Local(local) => {
            if bound.contains(local) || site.free[..site.len].contains(local) {
                true
            } else if site.len == MAX_FREE {
                false
            } else {
                site.free[site.len] = *local;
                site.len += 1;
                true
            }
        }
        Kind::Rational(_) | Kind::Lit(_) | Kind::Global(_) | Kind::Prim(_) | Kind::Ctor(..) => true,
        Kind::Host(..) | Kind::Unsupported(_) => false,
        Kind::Lam(parameter, body) => {
            bound.push(*parameter);
            all(&mut [*body].into_iter(), bound)
        }
        Kind::App(function, arguments) => {
            all(&mut std::iter::once(*function).chain(arguments.iter().copied()), bound)
        }
        Kind::Let(bindings, body) => {
            bound.extend(bindings.iter().map(|(local, _)| *local));
            all(
                &mut bindings.iter().map(|(_, e)| *e).chain(std::iter::once(*body)),
                bound,
            )
        }
        Kind::Case(scrutinee, arms) => {
            all(&mut std::iter::once(*scrutinee), bound)
                && arms.iter().all(|(pattern, body)| {
                    let scope = bound.len();
                    closed::bind(pattern, bound);
                    let result = all(&mut std::iter::once(*body), bound);
                    bound.truncate(scope);
                    result
                })
        }
        Kind::Tuple(items) => all(&mut items.iter().copied(), bound),
        Kind::Record(fields) => all(&mut fields.iter().map(|(_, e)| *e), bound),
        Kind::Dict(fields) => all(&mut fields.iter().map(|(_, e)| *e), bound),
        Kind::RecordUpdate(record, fields) => all(
            &mut std::iter::once(*record).chain(fields.iter().map(|(_, e)| *e)),
            bound,
        ),
        Kind::Select(record, _) => all(&mut std::iter::once(*record), bound),
    };
    bound.truncate(scope);
    result
}
