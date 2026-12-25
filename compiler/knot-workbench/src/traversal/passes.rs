//! Solving one request in passes, for branches that converge.
//!
//! One request can branch (a rule with several inputs asks something of each)
//! and converge again on a shared source value, with each branch asking that
//! value for something different. A single traversal cannot reconcile them:
//! both demands were worked out from the original values.
//!
//! So each pass decides one source value. It unravels from the output with the
//! current values and stops at the first value it changes. That source value
//! is pinned, the program is evaluated again, and the next pass starts from
//! the output. An input whose source values are all pinned is itself pinned,
//! so an unravel with several inputs can send its request the other way. A pass that
//! changes nothing has satisfied the request.
//!
//! A pass that snags below an input of an unravel pins that input and runs
//! again, as an unravel outside the passes does (see `Walker::snag`).
use super::*;
use crate::unravel::LiteralPatch;

/// More passes than a real edit decides values.
const MAX_PASSES: usize = 64;

type Solved = (Arc<ProjectSnapshot>, Vec<LiteralPatch>);

fn retryable(error: &EditError) -> bool {
    matches!(
        error,
        EditError::RuleFailed | EditError::ValidationFailed | EditError::ConflictingRequests
    )
}

impl Walker<'_> {
    /// Try deciding values in traversal order, then once in the other order.
    pub(super) fn solve_in_passes(
        &mut self,
        output: &(Site, TypedValue, Ty),
        roots: &[std::path::PathBuf],
        libraries: &knot_core::Program,
    ) -> Result<Solved, EditError> {
        let mut failure = EditError::ValidationFailed;
        // Each order starts with the pins the request arrived with: a snag
        // found while deciding values one way says nothing about the other.
        let pins = self.snag_pins.clone();
        for reversed in [false, true] {
            self.restart_attempt(libraries)?;
            self.snag_pins = pins.clone();
            self.stepping = true;
            self.reversed = reversed;
            let result = self.passes(output, roots, libraries);
            self.stepping = false;
            self.reversed = false;
            self.step_proposals.clear();
            match result {
                Ok(solved) => return Ok(solved),
                Err(error) if retryable(&error) => failure = error,
                Err(error) => return Err(error),
            }
        }
        self.snag_pins = pins;
        Err(failure)
    }

    fn passes(
        &mut self,
        (site, request, ty): &(Site, TypedValue, Ty),
        roots: &[std::path::PathBuf],
        libraries: &knot_core::Program,
    ) -> Result<Solved, EditError> {
        // The requests that the pinned source values must still fit at the end.
        let mut pinned_values: Vec<(Site, TypedValue, Ty)> = Vec::new();
        for _ in 0..MAX_PASSES {
            // Requests retained by the last pass came from stale values.
            self.obligations = pinned_values.clone();
            // Branch guards are kept: which branch the original program took
            // must still hold at the end, whatever later passes walk through.
            self.pending.clear();
            self.proposals.clear();
            self.step_proposals.clear();
            self.stepped = false;
            self.release_held();
            *self.snag.lock().unwrap() = None;
            match self.walk(site.clone(), request.clone(), ty.clone()) {
                // A snag below an input of an unravel: pin that input and
                // run this pass again, so the unravel can ask another input.
                Err(EditError::RuleFailed) if !self.stepped => {
                    let input = self.snag.lock().unwrap().take();
                    match input {
                        Some(_) if self.snag_pins.len() >= lash::MAX_SNAG_PINS => {
                            return out_of_budget(lash::TOO_MANY_PINS);
                        }
                        Some(input) if self.snag_pins.insert(input.clone()) => {}
                        _ => return Err(EditError::RuleFailed),
                    }
                    continue;
                }
                result => result?,
            }
            if !self.stepped {
                // Nothing left to change: every request of this pass was
                // worked out from current values, so check them all.
                let (candidate, patches, _, _) = self.install_candidate(roots, libraries, true)?;
                return Ok((candidate, patches));
            }
            self.install_candidate(roots, libraries, false)?;
            // Pin what this pass settled: the value it changed, and each
            // expression on the way whose request now fits.
            for (site, request, ty) in std::mem::take(&mut self.step_proposals) {
                if self.fits(&site, &request, &ty)? {
                    self.proposals.push(site);
                }
            }
            self.obligations.clear();
            self.pin_solutions()?;
            pinned_values.append(&mut self.obligations);
        }
        out_of_budget("converging requests were not settled in 64 passes")
    }

    /// Hold every source value this expression depends on for the rest of
    /// the pass: its request already fits.
    pub(super) fn hold_values(&mut self, s: &Site, depth: usize) {
        if depth > 128 {
            self.too_deep.set(true);
            return;
        }
        let children: Vec<Site> = match &s.expr.node {
            CExpr::IntLit(_) | CExpr::FloatLit(_) | CExpr::StringLit(_) => {
                self.hold_node(s);
                return;
            }
            CExpr::Var(Ref::Local(name)) => {
                self.scopes[s.scope].get(name).cloned().into_iter().collect()
            }
            CExpr::Var(reference) => {
                let name = syntax::reference(reference, &s.module);
                match self.definition(&name) {
                    Some(f) if f.params.is_empty() && self.own(&name, &f) => vec![Site {
                        expr: Arc::new(f.body),
                        module: name.module,
                        scope: 0,
                        ..s.clone()
                    }],
                    // A use of a `@splice` value is itself what would be replaced.
                    Some(f) if f.params.is_empty() && lash::has(&f.annotations, "splice") => {
                        self.hold_node(s);
                        return;
                    }
                    _ => return,
                }
            }
            CExpr::App(a, b) | CExpr::BinOp(_, a, b) => vec![s.child(a), s.child(b)],
            CExpr::Annotated(_, e)
            | CExpr::Negate(e)
            | CExpr::Section(_, _, e)
            | CExpr::FieldAccess(e, _) => {
                vec![s.child(e)]
            }
            CExpr::List(es) | CExpr::Tuple(es) => es.iter().map(|e| s.child(e)).collect(),
            CExpr::Record(_, fields) => fields.iter().map(|(_, e)| s.child(e)).collect(),
            CExpr::If(c, t, f) => vec![s.child(c), s.child(t), s.child(f)],
            _ => return,
        };
        for child in children {
            self.hold_values(&child, depth + 1);
        }
    }

    /// Whether every source value this expression depends on is decided, so
    /// that nothing in this edit can change its value any more.
    pub(super) fn all_decided(&self, s: &Site, depth: usize) -> bool {
        if depth > 128 {
            self.too_deep.set(true);
            return false;
        }
        if s.fixed || self.solver_pinned(s) || self.source_value_pinned(s) {
            return true;
        }
        let all = |parts: &mut dyn Iterator<Item = &Spanned<CExpr>>| {
            for e in parts {
                if !self.all_decided(&s.child(e), depth + 1) {
                    return false;
                }
            }
            true
        };
        match &s.expr.node {
            // A literal that has not been pinned can still be replaced.
            CExpr::IntLit(_) | CExpr::FloatLit(_) | CExpr::StringLit(_) => false,
            CExpr::Unit | CExpr::Ctor(_) => true,
            CExpr::Var(Ref::Local(name)) => self.scopes[s.scope]
                .get(name)
                .is_none_or(|bound| self.all_decided(bound, depth + 1)),
            CExpr::Var(reference) => {
                let name = syntax::reference(reference, &s.module);
                match self.definition(&name) {
                    // A function is code, and code stays as it is.
                    Some(f) if !f.params.is_empty() => true,
                    Some(f) if self.own(&name, &f) => self.all_decided(
                        &Site {
                            expr: Arc::new(f.body),
                            module: name.module,
                            scope: 0,
                            ..s.clone()
                        },
                        depth + 1,
                    ),
                    // A use of a `@splice` value can be replaced where it is used.
                    Some(f) => !lash::has(&f.annotations, "splice"),
                    None => true,
                }
            }
            CExpr::App(a, b) | CExpr::BinOp(_, a, b) => all(&mut [&**a, &**b].into_iter()),
            CExpr::Annotated(_, e)
            | CExpr::Negate(e)
            | CExpr::Section(_, _, e)
            | CExpr::FieldAccess(e, _) => {
                all(&mut std::iter::once(&**e))
            }
            CExpr::List(es) | CExpr::Tuple(es) => all(&mut es.iter()),
            CExpr::Record(_, fields) => all(&mut fields.iter().map(|(_, e)| e)),
            // Skip the condition: unravel follows the branch that ran and
            // asks the condition for nothing. The branch that did not run
            // still counts.
            CExpr::If(_, t, f) => all(&mut [&**t, &**f].into_iter()),
            CExpr::Case(value, arms) => {
                let mut bound = std::collections::BTreeSet::new();
                for (pattern, _) in arms {
                    syntax::bind_names(&pattern.node, &mut bound);
                }
                // A pattern that binds a name passes requests on to the
                // matched value. Skip that value only when it is matched
                // against and nothing more.
                (bound.is_empty() || self.all_decided(&s.child(value), depth + 1))
                    && all(&mut arms.iter().map(|(_, body)| body))
            }
            // A lambda is code, like a top-level function: a call to it is
            // decided once its arguments are, and its body is not read.
            CExpr::Lambda(_, _) => true,
            // A `let`-bound function is a lambda, so only bound values and
            // the body count. A name the body reads that is not in scope yet
            // counts as decided: its binding is checked here.
            CExpr::Let(bindings, body) => {
                all(&mut bindings.iter().map(|(_, e)| e)) && all(&mut std::iter::once(&**body))
            }
            // Anything else may still have a free value inside.
            _ => false,
        }
    }
}
