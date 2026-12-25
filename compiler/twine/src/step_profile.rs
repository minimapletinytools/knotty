//! Count and time machine transitions per expression, per machine operation
//! and per primitive, for `knot-bench floor`. Built only with the
//! `step-profile` feature. The profile belongs to the thread.
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The transitions the machine made on this thread since the last `take`.
#[derive(Default)]
pub struct Profile {
    /// The number of transitions, indexed by the expression that `Eval`
    /// entered most recently.
    pub transitions_by_expr: Vec<u64>,
    /// The steps those transitions charged beyond one each.
    pub charges_by_expr: Vec<u64>,
    /// The nanoseconds those transitions took.
    pub nanos_by_expr: Vec<u64>,
    /// The number of times `Eval` entered each expression.
    pub evals_by_expr: Vec<u64>,
    /// Transitions, extra charged steps and nanoseconds by machine operation.
    pub operations: BTreeMap<&'static str, (u64, u64, u64)>,
    /// The number of calls of each primitive, by its `Debug` name.
    pub primitives: BTreeMap<String, u64>,
}
thread_local! {
    static PROFILE: RefCell<Profile> = RefCell::new(Profile::default());
}
/// Add one transition to the profile. `expr` is the expression `Eval`
/// entered most recently, `entered` is true if this transition entered it,
/// and `charges` counts the steps charged beyond the transition's own.
pub fn record(expr: usize, entered: bool, operation: &'static str, charges: u64, nanos: u64) {
    PROFILE.with(|p| {
        let mut p = p.borrow_mut();
        if p.transitions_by_expr.len() <= expr {
            p.transitions_by_expr.resize(expr + 1, 0);
            p.charges_by_expr.resize(expr + 1, 0);
            p.nanos_by_expr.resize(expr + 1, 0);
            p.evals_by_expr.resize(expr + 1, 0);
        }
        p.transitions_by_expr[expr] += 1;
        p.charges_by_expr[expr] += charges;
        p.nanos_by_expr[expr] += nanos;
        if entered {
            p.evals_by_expr[expr] += 1;
        }
        let entry = p.operations.entry(operation).or_default();
        entry.0 += 1;
        entry.1 += charges;
        entry.2 += nanos;
    });
}
/// Count one call of the primitive `name`.
pub fn primitive(name: String) {
    PROFILE.with(|p| *p.borrow_mut().primitives.entry(name).or_default() += 1);
}
/// Return the profile of this thread and start an empty one.
pub fn take() -> Profile {
    PROFILE.with(|p| std::mem::take(&mut *p.borrow_mut()))
}
