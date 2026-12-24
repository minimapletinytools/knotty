//! Sharing of closed expressions in a `Provenance::ResultOnly` session.
//!
//! An expression is closed when it reads no local that is bound outside it
//! and cannot call a host function, either directly or through the globals it
//! names. Its value is then the same in every activation, so the session
//! evaluates it once and hands the same cell to every use.
use super::*;
use knot_core::host_reach::HostReach;

/// The largest number of expression nodes `closed` visits to classify one
/// expression. A larger expression is treated as open.
const NODE_LIMIT: usize = 64;

/// The state of one expression in `Cells`.
const UNKNOWN: usize = 0;
const OPEN: usize = 1;
const CLOSED: usize = 2;
/// The expression is a row site: see `rows.rs`.
const ROW: usize = 3;
/// A state of `CELL + n` means that thunk `n` is the expression's shared cell.
const CELL: usize = 4;

/// A table with one entry per expression: whether the expression is closed
/// or a row site, and the cell that every use of a closed expression shares
/// once one exists.
#[derive(Default, Clone)]
pub(super) struct Cells {
    states: Vec<usize>,
    /// A program and its `HostReach`. `Session::host_reach` computes the
    /// pair again when the session runs a different program.
    host_reach: Option<(Arc<Program>, Arc<HostReach>)>,
}
impl Cells {
    /// Drop the shared cell of `expr`. The next use allocates a new one.
    #[cfg(not(feature = "incremental"))]
    pub(super) fn forget(&mut self, expr: ExprId) {
        if let Some(state) = self.states.get_mut(expr.0).filter(|state| **state >= CELL) {
            *state = CLOSED;
        }
    }
    /// Record that `reach` is the `HostReach` of `program`, so that
    /// `Session::host_reach` does not compute it again.
    pub(super) fn remember_host_reach(&mut self, program: &Arc<Program>, reach: Arc<HostReach>) {
        self.host_reach = Some((program.clone(), reach));
    }
    /// The shared cells allocated so far.
    #[cfg(not(any(feature = "incremental", feature = "compact-captures")))]
    pub(super) fn cells(&self) -> impl Iterator<Item = ThunkId> + '_ {
        self.states
            .iter()
            .filter(|state| **state >= CELL)
            .map(|state| ThunkId(state - CELL))
    }
    /// Replace every shared cell with `thunk` of it.
    #[cfg(not(any(feature = "incremental", feature = "compact-captures")))]
    pub(super) fn remap(&mut self, thunk: impl Fn(ThunkId) -> ThunkId) {
        for state in self.states.iter_mut().filter(|state| **state >= CELL) {
            *state = CELL + thunk(ThunkId(*state - CELL)).0;
        }
    }
}

impl Session {
    /// Return the `HostReach` of this session's program: the globals that
    /// can call a host function and the arguments the program passes to
    /// them. The session computes it once per program.
    pub fn host_reach(&mut self) -> Arc<HostReach> {
        match &self.closed.host_reach {
            Some((program, reach)) if Arc::ptr_eq(program, &self.program) => reach.clone(),
            _ => {
                let reach = Arc::new(HostReach::of(&self.program));
                self.closed.host_reach = Some((self.program.clone(), reach.clone()));
                reach
            }
        }
    }
    /// Return the cell that every use of `expr` shares, or `None` if `expr` is
    /// not closed or is an argument of a global that can call a host function.
    /// Such an argument keeps a cell of its own in every activation: the
    /// application cache finds a call by the cell of its argument, and a
    /// shared cell would let one activation answer the call of another
    /// without calling the host. The first use of a closed expression allocates the cell in
    /// `env`; a closed expression evaluates to the same value in any
    /// environment.
    pub(super) fn closed_cell(&mut self, expr: ExprId, env: EnvId) -> Option<ThunkId> {
        if self.closed.states.len() <= expr.0 {
            // `extend_program` appends expressions to a running session.
            self.closed
                .states
                .resize(self.program.expressions.len(), UNKNOWN);
        }
        match self.closed.states[expr.0] {
            OPEN => return None,
            ROW => return Some(self.row_cell(expr, env)),
            UNKNOWN => {
                let mut nodes = NODE_LIMIT;
                let hosts = self.host_reach();
                if hosts.arguments.contains(&expr) {
                    self.closed.states[expr.0] = OPEN;
                    return None;
                }
                if !closed(&self.program, &hosts, expr, &mut Vec::new(), &mut nodes) {
                    if self.rows.enabled() && self.row_site(expr) {
                        self.closed.states[expr.0] = ROW;
                        return Some(self.row_cell(expr, env));
                    }
                    self.closed.states[expr.0] = OPEN;
                    return None;
                }
                self.closed.states[expr.0] = CLOSED;
            }
            CLOSED => {}
            cell => return Some(ThunkId(cell - CELL)),
        }
        let cell = self.delay_expression(expr, env);
        // An interrupted inspection truncates the thunks it allocated, so a
        // cell allocated during one must not outlive it in this table.
        if self.inspection.is_none() {
            self.closed.states[expr.0] = CELL + cell.0;
        }
        Some(cell)
    }
}

/// Return true if every local that `expr` reads is in `bound` or is bound
/// inside `expr`, and `expr` neither calls a host function nor names a global
/// in `hosts.globals`. `nodes` is the number of nodes
/// the walk may still visit; the function returns false when it runs out.
fn closed(
    program: &Program,
    hosts: &HostReach,
    expr: ExprId,
    bound: &mut Vec<LocalId>,
    nodes: &mut usize,
) -> bool {
    if *nodes == 0 {
        return false;
    }
    *nodes -= 1;
    let scope = bound.len();
    let result = match &program.expressions[expr.0].kind {
        Kind::Local(local) => bound.contains(local),
        Kind::Rational(_) | Kind::Lit(_) | Kind::Prim(_) | Kind::Ctor(..) => true,
        Kind::Global(global) => !hosts.globals.contains(global),
        // A host function may answer differently on each call, and an
        // unsupported expression only raises its error.
        Kind::Host(..) | Kind::Unsupported(_) => false,
        Kind::Lam(parameter, body) => {
            bound.push(*parameter);
            closed(program, hosts, *body, bound, nodes)
        }
        Kind::App(function, arguments) => {
            closed(program, hosts, *function, bound, nodes)
                && all_closed(program, hosts, arguments.iter().copied(), bound, nodes)
        }
        Kind::Let(bindings, body) => {
            bound.extend(bindings.iter().map(|(local, _)| *local));
            all_closed(
                program,
                hosts,
                bindings.iter().map(|(_, e)| *e),
                bound,
                nodes,
            ) && closed(program, hosts, *body, bound, nodes)
        }
        Kind::Case(scrutinee, arms) => {
            closed(program, hosts, *scrutinee, bound, nodes)
                && arms.iter().all(|(pattern, body)| {
                    let scope = bound.len();
                    bind(pattern, bound);
                    let result = closed(program, hosts, *body, bound, nodes);
                    bound.truncate(scope);
                    result
                })
        }
        Kind::Tuple(items) => all_closed(program, hosts, items.iter().copied(), bound, nodes),
        Kind::Record(fields) => {
            all_closed(program, hosts, fields.iter().map(|(_, e)| *e), bound, nodes)
        }
        Kind::Dict(fields) => {
            all_closed(program, hosts, fields.iter().map(|(_, e)| *e), bound, nodes)
        }
        Kind::RecordUpdate(record, fields) => {
            closed(program, hosts, *record, bound, nodes)
                && all_closed(program, hosts, fields.iter().map(|(_, e)| *e), bound, nodes)
        }
        Kind::Select(record, _) => closed(program, hosts, *record, bound, nodes),
    };
    bound.truncate(scope);
    result
}

fn all_closed(
    program: &Program,
    hosts: &HostReach,
    mut exprs: impl Iterator<Item = ExprId>,
    bound: &mut Vec<LocalId>,
    nodes: &mut usize,
) -> bool {
    exprs.all(|e| closed(program, hosts, e, bound, nodes))
}

/// Push every local that `pattern` binds onto `bound`.
pub(super) fn bind(pattern: &Pattern, bound: &mut Vec<LocalId>) {
    match pattern {
        Pattern::Wildcard | Pattern::Lit(_) => {}
        Pattern::Bind(local) => bound.push(*local),
        Pattern::As(local, inner) => {
            bound.push(*local);
            bind(inner, bound);
        }
        Pattern::Ctor(_, patterns) | Pattern::Tuple(patterns) => {
            patterns.iter().for_each(|p| bind(p, bound))
        }
        Pattern::Record(fields) => bound.extend(fields.iter().map(|(_, local)| *local)),
    }
}
