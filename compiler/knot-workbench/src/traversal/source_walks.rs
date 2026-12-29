//! The limits of the walks over source values.
//!
//! These walks follow an expression through the definitions that it uses, down
//! to the literals, without evaluating anything:
//!
//! | Walk | Purpose |
//! | --- | --- |
//! | `is_pinned` | whether an input takes no request |
//! | `all_decided` | whether passes have decided every source value that an expression reads |
//! | `hold_values` | mark those source values for the rest of a pass |
//!
//! A walk visits each definition once, because `xN = x(N-1) + x(N-1)` has 2^N
//! paths to `x0`. The walks return no `Result`: a walk that has to stop
//! records the reason, and `Walks::check` returns it as an error.
use super::*;
use std::{cell::Cell, collections::BTreeSet};

/// The reason why a walk stopped before its end. The answer of that walk is
/// not used.
#[derive(Clone, Copy)]
enum Stop {
    /// The expression nests deeper than 128 levels.
    TooDeep,
    /// The edit has used up `TraversalLimits::walked_expressions`.
    TooManyExpressions,
    Cancelled,
}

/// What the walks of one edit have recorded.
#[derive(Default)]
pub(super) struct Walks {
    stop: Cell<Option<Stop>>,
    /// The number of expressions that all the walks have visited.
    pub(super) expressions: Cell<usize>,
}

impl Walks {
    /// Record that a lookup of a pin went deeper than 128 levels.
    pub(super) fn stop_too_deep(&self) {
        if self.stop.get().is_none() {
            self.stop.set(Some(Stop::TooDeep));
        }
    }
    /// Return the error of the walk that stopped before its end, if one did.
    pub(super) fn check(&self) -> Result<(), EditError> {
        match self.stop.get() {
            None => Ok(()),
            Some(Stop::TooDeep) => out_of_budget(TOO_DEEP),
            Some(Stop::TooManyExpressions) => {
                out_of_budget("source walks exceeded their expression budget")
            }
            Some(Stop::Cancelled) => Err(twine::Outcome::Cancelled.into()),
        }
    }
    /// Forget that an expression nests too deep. The other reasons to stop
    /// hold for the whole edit.
    pub(super) fn forget_too_deep(&self) {
        if let Some(Stop::TooDeep) = self.stop.get() {
            self.stop.set(None);
        }
    }
}

/// The definitions that one walk has visited.
#[derive(Default)]
pub(super) struct Definitions {
    /// Local names, each with its scope.
    locals: BTreeSet<(usize, String)>,
    /// Top-level names, each with `Site::locked` of the site that used it.
    globals: BTreeSet<(GlobalName, bool)>,
}
impl Definitions {
    /// Returns true if the walk has not visited the definition of the local
    /// variable `name` at `site` before.
    pub(super) fn enter_local(&mut self, site: &Site, name: &str) -> bool {
        self.locals.insert((site.scope, name.into()))
    }
    /// Returns true if the walk has not visited the top-level definition
    /// `name` before, or if `site` has a type or projections. Such a site
    /// passes them on to the body, and pins are looked up with them.
    pub(super) fn enter_global(&mut self, site: &Site, name: &GlobalName) -> bool {
        site.ty.is_some()
            || !site.projections.is_empty()
            || self.globals.insert((name.clone(), site.locked))
    }
}

impl Walker<'_> {
    /// Count one expression of a walk, `depth` levels below its start. Returns
    /// false if the walk has to stop.
    pub(super) fn walk_expression(&self, depth: usize) -> bool {
        if self.walks.stop.get().is_some() {
            return false;
        }
        let limits = &self.probes.limits;
        let expressions = self.walks.expressions.get() + 1;
        self.walks.expressions.set(expressions);
        let stop = if depth > 128 {
            Stop::TooDeep
        } else if expressions > limits.traversal.walked_expressions {
            Stop::TooManyExpressions
        } else if limits
            .runtime
            .cancellation
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            Stop::Cancelled
        } else {
            return true;
        };
        self.walks.stop.set(Some(stop));
        false
    }
}
