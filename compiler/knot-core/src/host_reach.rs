//! The parts of a program whose evaluation can call a host function.
use crate::{ExprId, Global, Kind, Program};
use std::collections::{BTreeMap, BTreeSet};

/// The globals of one program that can call a host function, and the
/// arguments the program passes to them.
///
/// A host function may answer differently on each call, so a caller that
/// evaluates an expression once and shares the value must first check that
/// the expression names none of `globals`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HostReach {
    /// Every global whose definition contains a `Kind::Host` expression or
    /// names another global in this set.
    pub globals: BTreeSet<Global>,
    /// Every expression that is an argument of an application whose function
    /// is one of `globals`.
    pub arguments: BTreeSet<ExprId>,
}

impl HostReach {
    /// Compute the `HostReach` of `program`. The cost is one pass over the
    /// expressions for a program without host calls and three passes for a
    /// program with them.
    pub fn of(program: &Program) -> Self {
        if !program
            .expressions
            .iter()
            .any(|e| matches!(e.kind, Kind::Host(..)))
        {
            return Self::default();
        }
        // For each global, the globals whose definitions name it.
        let mut named_by: BTreeMap<&Global, Vec<&Global>> = BTreeMap::new();
        let mut pending = Vec::new();
        for (name, root) in program.globals.iter() {
            let mut calls_host = false;
            visit(program, *root, &mut |kind| match kind {
                Kind::Host(..) => calls_host = true,
                Kind::Global(named) => named_by.entry(named).or_default().push(name),
                _ => {}
            });
            if calls_host {
                pending.push(name);
            }
        }
        let mut globals = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if globals.insert(name.clone()) {
                pending.extend(named_by.get(name).into_iter().flatten().copied());
            }
        }
        let mut arguments = BTreeSet::new();
        for expr in program.expressions.iter() {
            if let Kind::App(function, applied) = &expr.kind {
                if matches!(&program.expressions[function.0].kind, Kind::Global(g) if globals.contains(g))
                {
                    arguments.extend(applied);
                }
            }
        }
        Self { globals, arguments }
    }
}

/// Call `f` with the kind of `root` and of every expression inside it.
fn visit<'a>(program: &'a Program, root: ExprId, f: &mut impl FnMut(&'a Kind)) {
    let mut stack = vec![root];
    while let Some(expr) = stack.pop() {
        let kind = &program.expressions[expr.0].kind;
        f(kind);
        match kind {
            Kind::Rational(_)
            | Kind::Lit(_)
            | Kind::Local(_)
            | Kind::Global(_)
            | Kind::Prim(_)
            | Kind::Host(..)
            | Kind::Ctor(..)
            | Kind::Unsupported(_) => {}
            Kind::Lam(_, body) => stack.push(*body),
            Kind::App(function, arguments) => {
                stack.push(*function);
                stack.extend(arguments);
            }
            Kind::Let(bindings, body) => {
                stack.extend(bindings.iter().map(|(_, e)| *e));
                stack.push(*body);
            }
            Kind::Case(scrutinee, arms) => {
                stack.push(*scrutinee);
                stack.extend(arms.iter().map(|(_, e)| *e));
            }
            Kind::Tuple(items) => stack.extend(items),
            Kind::Record(fields) => stack.extend(fields.iter().map(|(_, e)| *e)),
            Kind::Dict(fields) => stack.extend(fields.iter().map(|(_, e)| *e)),
            Kind::RecordUpdate(record, fields) => {
                stack.push(*record);
                stack.extend(fields.iter().map(|(_, e)| *e));
            }
            Kind::Select(record, _) => stack.push(*record),
        }
    }
}
