//! Solving the requests of an edit in passes, for branches that converge.
//!
//! One request can branch (a rule with several inputs asks something of each)
//! and converge again on a shared source value, with each branch asking that
//! value for something different. A single traversal cannot reconcile them:
//! both demands were worked out from the original values. The requests for
//! several outputs are branches too, as the elements of a request for a tuple
//! of those outputs are.
//!
//! So each pass decides one source value. It unravels every request from its
//! output with the current values and stops at the first value it changes.
//! That source value is pinned, the program is evaluated again, and the next
//! pass starts from every output. An input whose source values are all pinned
//! is itself pinned, so an unravel with several inputs can send its request the
//! other way. A pass that changes nothing has satisfied every request.
//!
//! An application keeps a value with a request that already fits. During a
//! pass, the engine holds the source values under a request that fits so that
//! later requests do not change them:
//!
//! | Orders | Requests | Held from |
//! | --- | --- | --- |
//! | all | each request that a pass visits, for an output or below one, if it names one value (`Walker::names_one_value`) or a whole value (`Site::whole`) | the visit |
//! | the last two, after the first two fail | every request for an output that fits (`Walker::kept_outputs`) | the start of the pass |
//!
//! A pass that snags below an input of an unravel pins that input and runs
//! again, as an unravel outside the passes does (see `Walker::snag`). A request
//! that a pinned or held source value does not fit is such a snag.
use super::*;
use crate::unravel::LiteralPatch;
use source_walks::Definitions;

/// More passes than a real edit decides values.
const MAX_PASSES: usize = 64;

/// The edit that an order of the passes found.
pub(super) struct Solved {
    pub(super) candidate: Arc<ProjectSnapshot>,
    pub(super) patches: Vec<LiteralPatch>,
    pub(super) program: Arc<knot_core::Program>,
}

impl Walker<'_> {
    /// Try deciding values in traversal order, then once in the other order.
    /// For several requests, then try both orders again with the source values
    /// under `kept_outputs` held from the start of each pass. An error in one
    /// order says nothing about the others:
    ///
    /// | Error in an order | Next | Result if every order fails |
    /// | --- | --- | --- |
    /// | one that `ends_edit` returns true for | none | the error |
    /// | `Check`: the candidate does not check | the next order | the first such error |
    /// | `RuleFailed` at a cleat that a lasher has been written after | none: the lasher did not take the request | `None` |
    /// | any other, such as a runtime error or an expression that nests too deep | the next order | `None`: the caller reports the failure from before the passes |
    ///
    /// If the edit of the first order replaces a use of a `#splice` definition
    /// after a snag, also try the other order, and prefer its edit if it
    /// replaces none: unravelling comes before splicing.
    pub(super) fn solve_in_passes(
        &mut self,
        outputs: &[(Site, TypedValue, Ty)],
        roots: &[std::path::PathBuf],
        libraries: &knot_core::Program,
    ) -> Result<Option<Solved>, EditError> {
        let mut unchecked = None;
        let mut with_splice = None;
        let mut kept = Vec::new();
        for (keep, reversed) in [(false, false), (false, true), (true, false), (true, true)] {
            if keep && (outputs.len() == 1 || with_splice.is_some()) {
                break;
            }
            self.restart_attempt(libraries)?;
            if keep && !reversed {
                kept = self.kept_outputs(outputs)?;
            }
            if keep && kept.is_empty() {
                break;
            }
            // Forget the snags of the traversals before this order: they came
            // from values that this order can change.
            self.snag_pins.clear();
            self.splice_first.clear();
            self.splice_again = None;
            self.stepping = true;
            // A pass collects its proposals in `step_proposals`.
            self.collect_proposals = false;
            self.reversed = reversed;
            let result = self
                .passes(outputs, &kept, roots, libraries)
                .and_then(|solved| self.walks.check().map(|()| solved));
            self.stepping = false;
            self.reversed = false;
            self.step_proposals.clear();
            match result {
                Ok(solved) if self.spliced_calls.is_empty() && self.splice_first.is_empty() => {
                    return Ok(Some(solved))
                }
                Ok(solved) => {
                    with_splice.get_or_insert(solved);
                }
                // The first order has an edit: the other one can run out of
                // the budget that they share.
                Err(EditError::OutOfBudget(_) | EditError::Runtime(twine::Outcome::BudgetExhausted))
                    if with_splice.is_some() =>
                {
                    break
                }
                Err(error) if self.ends_edit(&error) => return Err(error),
                Err(_) if self.lasher_passed => break,
                Err(error) => {
                    self.walks.forget_too_deep();
                    if matches!(error, EditError::Check(_)) {
                        unchecked.get_or_insert(error);
                    }
                }
            }
        }
        // The caller reports the failure of an earlier attempt, and the snags
        // of the passes are not snags of that attempt.
        *self.snag.lock().unwrap() = None;
        self.splice_first.clear();
        match (with_splice, unchecked) {
            (Some(solved), _) => Ok(Some(solved)),
            (None, Some(error)) => Err(error),
            (None, None) => Ok(None),
        }
    }

    /// Return true if no other order can be tried after `error`: the edit is
    /// cancelled, a file of the project has changed since the engine loaded it,
    /// the engine itself is at fault, or the edit has used up a budget that all
    /// its attempts share.
    ///
    /// | Limit | Ends |
    /// | --- | --- |
    /// | runtime steps and heap | the edit |
    /// | queries, visited sites, walked expressions, retained and materialized values | the edit |
    /// | nesting depth, number of passes, inputs pinned after a snag | one order |
    /// | candidate revisions, bytes of compiled candidates | one order. All attempts share these two, so the next order fails at the first value that it changes. |
    fn ends_edit(&self, error: &EditError) -> bool {
        match error {
            EditError::Runtime(twine::Outcome::Cancelled | twine::Outcome::BudgetExhausted)
            | EditError::StaleRevision
            | EditError::Internal(_) => true,
            EditError::OutOfBudget(_) => {
                let limits = &self.probes.limits.traversal;
                self.visits > limits.source_sites
                    || self.walks.expressions.get() > limits.walked_expressions
                    || self.probes.budget_spent()
            }
            _ => false,
        }
    }

    /// Return true if the attempt recorded a snag below an input that is not
    /// pinned yet. After `RuleFailed`, `SourceEditor::unravel` pins that input
    /// and runs the requests again.
    pub(super) fn has_snag_to_pin(&self) -> bool {
        let snag = self.snag.lock().unwrap();
        snag.as_ref()
            .is_some_and(|input| !self.snag_pins.contains(input))
    }

    /// The requests in `outputs` that the current values fit. An output that
    /// cannot be evaluated is not one of them.
    fn kept_outputs(
        &mut self,
        outputs: &[(Site, TypedValue, Ty)],
    ) -> Result<Vec<(Site, TypedValue, Ty)>, EditError> {
        let mut kept = Vec::new();
        for (site, request, ty) in outputs {
            match self.fits(site, request, ty) {
                Ok(true) => kept.push((site.clone(), request.clone(), ty.clone())),
                Ok(false) => {}
                Err(error) if self.ends_edit(&error) => return Err(error),
                Err(_) => {}
            }
        }
        Ok(kept)
    }

    /// Run passes over the requests in `outputs` until one changes nothing.
    /// Each pass first holds the source values under the requests in `kept`.
    fn passes(
        &mut self,
        outputs: &[(Site, TypedValue, Ty)],
        kept: &[(Site, TypedValue, Ty)],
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
            for (site, request, ty) in kept {
                if self.fits(site, request, ty)? {
                    self.hold_values(site);
                }
            }
            match self.walk_all(outputs.to_vec()) {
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
            // An earlier pass changed source values through a call that this
            // pass replaced. Start the order again and replace the call when a
            // request first reaches it, so that those changes are not made.
            if let Some(call) = self.splice_again.take() {
                self.restart_attempt(libraries)?;
                self.snag_pins.clear();
                self.splice_first.insert(call);
                pinned_values.clear();
                continue;
            }
            if !self.stepped {
                // Nothing left to change: every request of this pass was
                // worked out from current values, so check them all.
                let (candidate, patches, _, _) = self.install_candidate(roots, libraries, true)?;
                let program = self.probes.candidate_program();
                return Ok(Solved {
                    candidate,
                    patches,
                    program,
                });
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
    pub(super) fn hold_values(&mut self, s: &Site) {
        self.walk_held(s, 0, &mut Definitions::default());
    }
    fn walk_held(&mut self, s: &Site, depth: usize, seen: &mut Definitions) {
        if !self.walk_expression(depth) {
            return;
        }
        let children: Vec<Site> = match &s.expr.node {
            CExpr::IntLit(_) | CExpr::FloatLit(_) | CExpr::StringLit(_) => {
                self.hold_node(s);
                return;
            }
            CExpr::Var(Ref::Local(name)) => {
                if !seen.enter_local(s, name) {
                    return;
                }
                self.scopes[s.scope]
                    .get(name)
                    .cloned()
                    .into_iter()
                    .collect()
            }
            CExpr::Var(reference) => {
                let name = syntax::reference(reference, &s.module);
                match self.definition(&name) {
                    Some(f) if f.params.is_empty() && self.own(&name, &f) => {
                        if !seen.enter_global(s, &name) {
                            return;
                        }
                        vec![Site {
                            expr: Arc::new(f.body),
                            module: name.module,
                            scope: 0,
                            ..s.clone()
                        }]
                    }
                    // A use of a `#splice` value is itself what would be replaced.
                    Some(f) if f.params.is_empty() && lash::has(&f.annotations, "splice") => {
                        self.hold_node(s);
                        return;
                    }
                    _ => return,
                }
            }
            CExpr::App(a, b) | CExpr::BinOp(_, a, b) => vec![s.child(a), s.child(b)],
            CExpr::TypeApp(..) => vec![s.clone().without_type_arguments()],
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
            self.walk_held(&child, depth + 1, seen);
        }
    }

    /// Whether every source value this expression depends on is decided, so
    /// that nothing in this edit can change its value any more. A definition
    /// that `seen` contains gives true, as in `walk_pins`.
    pub(super) fn all_decided(&self, s: &Site, depth: usize, seen: &mut Definitions) -> bool {
        if !self.walk_expression(depth) {
            return false;
        }
        if s.fixed || self.solver_pinned(s) || self.source_value_pinned(s) {
            return true;
        }
        let mut all = |parts: &mut dyn Iterator<Item = &Spanned<CExpr>>| {
            for e in parts {
                if !self.all_decided(&s.child(e), depth + 1, seen) {
                    return false;
                }
            }
            true
        };
        match &s.expr.node {
            // A literal that has not been pinned can still be replaced.
            CExpr::IntLit(_) | CExpr::FloatLit(_) | CExpr::StringLit(_) => false,
            CExpr::Unit | CExpr::Ctor(_) => true,
            CExpr::Var(Ref::Local(name)) => {
                !seen.enter_local(s, name)
                    || self.scopes[s.scope]
                        .get(name)
                        .is_none_or(|bound| self.all_decided(bound, depth + 1, seen))
            }
            CExpr::Var(reference) => {
                let name = syntax::reference(reference, &s.module);
                match self.definition(&name) {
                    // A function is code, and code stays as it is.
                    Some(f) if !f.params.is_empty() => true,
                    Some(f) if self.own(&name, &f) => {
                        !seen.enter_global(s, &name)
                            || self.all_decided(
                                &Site {
                                    expr: Arc::new(f.body),
                                    module: name.module,
                                    scope: 0,
                                    ..s.clone()
                                },
                                depth + 1,
                                seen,
                            )
                    }
                    // A use of a `#splice` value can be replaced where it is used.
                    Some(f) => !lash::has(&f.annotations, "splice"),
                    None => true,
                }
            }
            CExpr::App(a, b) | CExpr::BinOp(_, a, b) => all(&mut [&**a, &**b].into_iter()),
            CExpr::Annotated(_, e)
            | CExpr::Negate(e)
            | CExpr::Section(_, _, e)
            | CExpr::TypeApp(e, _)
            | CExpr::FieldAccess(e, _) => all(&mut std::iter::once(&**e)),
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
                (bound.is_empty() || all(&mut std::iter::once(&**value)))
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
