//! Bounded source-directed pullbacks. Read-only definitions may be inspected;
//! edits belong to original entry-file expressions, never generated helpers.
mod body;
mod call_frame;
pub use body::CallbackBody;
mod callbacks;
mod candidates;
mod higher_order;
mod lash;
pub use lash::Lashing;
use lash::{cleat_name, has, input_key};
mod list_route;
mod locate;
pub use locate::Located;
mod passes;
mod materialization;
mod places;
mod recipes;
mod records;
mod replacements;
mod request_range;
mod solver_pins;
mod source_walks;
mod source_pins;
mod unravel_cache;
pub use higher_order::CallbackFactory;
mod constructor_rules;
mod conversions;
pub use constructor_rules::ConstructorRule;
mod expr_keys;
mod growth;
mod maybe_requests;
mod probe;
mod products;
pub use products::ProductRule;
use products::RegisteredProduct;
mod projection_updates;
mod projections;
mod values;
mod whole_values;
use whole_values::Whole;
mod worklist;
use projections::ProjectionKind;
mod syntax;
mod template;
mod type_arguments;
use crate::operation::TypedValue;
use crate::{
    edit_domain::{CheckedSourceChange, EditDomain},
    project::ProjectSnapshot,
    unravel::{EditError, EditLimits, LiteralPatch},
};
use knot_canonical::ast::{CDecl, CExpr, CFnDef, CPattern, CType, Ref};
use knot_core::{Field, GlobalName};
use knot_syntax::{ast::expr::SectionSide, span::Spanned};
pub use probe::Data;
use probe::{global_source, indent, quoted, ProbeContext, Probes, Ty};
use std::{collections::BTreeMap, sync::Arc, time::Instant};
use syntax::{reference, Scopes, Site};

fn unsupported<T>(message: &str) -> Result<T, EditError> {
    Err(EditError::Unsupported(message.into()))
}
/// Fail the edit because it ran into a limit. No caller may answer this by
/// pinning an input or trying another route: see `EditError::OutOfBudget`.
fn out_of_budget<T>(message: &str) -> Result<T, EditError> {
    Err(EditError::OutOfBudget(message.into()))
}
/// The message of the `OutOfBudget` error for an expression that nests deeper
/// than the engine follows.
const TOO_DEEP: &str = "source expression nests deeper than 128 levels";

/// A request expression is checked in an internal module which imports the
/// project's modules by their full names. Callers must quote untrusted data.
pub struct Request {
    pub expression: String,
    pub type_name: String,
}
/// One entry in an ordered transaction. Request/value types may differ between
/// entries; their checked validators and lazy values remain separate.
#[derive(Clone, Copy)]
pub struct OutputRequest<'a> {
    pub output: &'a str,
    pub request: &'a Request,
}
pub struct SourceEditor {
    lashing: Lashing,
    callbacks: Vec<CallbackFactory>,
    bodies: Vec<CallbackBody>,
    constructor_rules: Vec<ConstructorRule>,
    products: Vec<ProductRule>,
    libraries: knot_core::Program,
    bundled: Vec<knot_checker::program::TypedProgram>,
    /// The query environment of the snapshot `context` last saw. The next
    /// one takes from it what the two snapshots have in common.
    last_context: std::sync::Mutex<Option<Arc<ProbeContext>>>,
}
/// Reusable checked-query environment, scoped to one immutable snapshot.
/// Retains bounded checked code and optionally an immutable runtime baseline.
/// Requests and candidate validation belong to each transaction.
#[derive(Clone)]
pub struct PreparedContext {
    list_hints: Option<Arc<std::sync::Mutex<Vec<knot_syntax::Span>>>>,
    reuse_route: bool,
    snapshot: String,
    edit_domain: EditDomain,
    probes: Arc<ProbeContext>,
    expr_keys: Arc<std::sync::Mutex<expr_keys::ExprKeys>>,
    baseline: BaselineStats,
}
/// Preparation is paid once per context, separately from each edit's budget.
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct BaselineStats {
    pub work: u64,
    pub shared_heap_pages: usize,
    pub reused_globals: usize,
}
impl PreparedContext {
    /// Keep one bounded linked baseline for successive picks in a preview.
    pub fn with_route_reuse(mut self) -> Self {
        self.reuse_route = true;
        self
    }

    /// Learn list element positions from accepted edits against this baseline.
    pub fn with_list_routes(mut self) -> Self {
        self.list_hints = Some(Arc::default());
        self
    }

    pub fn edit_domain(&self) -> &EditDomain {
        &self.edit_domain
    }
    /// Install prospective permissions before running a transaction. Runtime
    /// evidence remains fully enabled until an executable summary is supported.
    pub fn with_edit_domain(mut self, domain: EditDomain) -> Result<Self, EditError> {
        if domain.snapshot() != self.snapshot {
            return Err(EditError::StaleRevision);
        }
        self.edit_domain = domain;
        Ok(self)
    }
    pub fn baseline_stats(&self) -> BaselineStats {
        self.baseline
    }

    pub fn snapshot(&self) -> &str {
        &self.snapshot
    }
}
impl SourceEditor {
    pub fn new() -> Result<Self, EditError> {
        Ok(Self {
            callbacks: vec![],
            bodies: vec![],
            lashing: Lashing::default(),
            constructor_rules: vec![],
            products: vec![],
            bundled: knot_canonical::prelude::library_modules()
                .iter()
                .map(|(name, _)| {
                    knot_checker::check::check_library_program(name)
                        .map_err(|e| EditError::Check(format!("{e:?}")))
                })
                .collect::<Result<_, _>>()?,
            libraries: crate::libraries::Libraries::bundled(None)
                .map_err(EditError::Check)?
                .core,
            last_context: Default::default(),
        })
    }
    /// What requests say about lashing: see [`Lashing`].
    pub fn with_lashing(mut self, lashing: Lashing) -> Self {
        self.lashing = lashing;
        self
    }
    pub fn set_lashing(&mut self, lashing: Lashing) {
        self.lashing = lashing;
    }
    /// Ordinary unravel contracts, in attachment order for each constructor.
    pub fn with_constructor_rules(mut self, rules: Vec<ConstructorRule>) -> Self {
        self.constructor_rules = rules;
        self
    }
    /// Ordinary field-feed rules for a concrete tuple or record type.
    pub fn with_product_rules(mut self, rules: Vec<ProductRule>) -> Self {
        self.products = rules;
        self
    }
    /// Explicit unravel factories for fixed callback positions of named calls.
    /// Factories receive the actual source callback. They return an unravel
    /// function; the engine supplies the matching forward field itself.
    pub fn with_callback_factories(mut self, callbacks: Vec<CallbackFactory>) -> Self {
        self.callbacks = callbacks;
        self
    }
    /// Compile callback bodies under an explicit type witness. Generated
    /// companions retain guarded candidates and require Eq on the input.
    pub fn with_callback_bodies(mut self, bodies: Vec<CallbackBody>) -> Self {
        self.bodies = bodies;
        self
    }
    pub fn prepare(
        &self,
        snapshot: &ProjectSnapshot,
        output: &str,
        request: &Request,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        self.prepare_many(
            snapshot,
            &[OutputRequest { output, request }],
            roots,
            limits,
        )
    }
    pub fn prepare_many(
        &self,
        snapshot: &ProjectSnapshot,
        requests: &[OutputRequest<'_>],
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        if snapshot.sources()[snapshot.entry_path()].len() > limits.source_bytes {
            return Err(EditError::SourceTooLarge);
        }
        if limits
            .runtime
            .cancellation
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(twine::Outcome::Cancelled.into());
        }
        let started = Instant::now();
        let context = self.context(snapshot)?;
        let context_ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut edit = self.prepare_many_in(snapshot, &context, requests, roots, limits)?;
        edit.timings.setup_ms += context_ms;
        edit.timings.total_ms += context_ms;
        Ok(edit)
    }
    fn probe_context(&self, snapshot: &ProjectSnapshot) -> Result<ProbeContext, EditError> {
        let previous = self.last_context.lock().unwrap().clone();
        ProbeContext::new_reusing(snapshot, &self.libraries, previous.as_deref())
    }
    /// Build the query environment of `snapshot`.
    ///
    /// The libraries linked for queries, and the interfaces and linked code
    /// of the modules before the entry, come from the environment of the
    /// snapshot this editor last built one for when those modules are the
    /// same checked programs. Only the entry module is lowered and linked.
    /// The checked queries come with them when `snapshot` keeps that
    /// snapshot's interface. A snapshot with other modules gets all of it
    /// built for itself.
    pub fn context(&self, snapshot: &ProjectSnapshot) -> Result<PreparedContext, EditError> {
        let probes = Arc::new(self.probe_context(snapshot)?);
        *self.last_context.lock().unwrap() = Some(probes.clone());
        Ok(PreparedContext {
            list_hints: None,
            reuse_route: false,
            snapshot: snapshot.id().into(),
            edit_domain: EditDomain::entry(snapshot, usize::MAX)?,
            probes,
            expr_keys: Arc::default(),
            baseline: BaselineStats::default(),
        })
    }
    /// Prepare an optional immutable runtime baseline against this exact checked
    /// snapshot. Compatibility misses leave a fresh context. Preparation has its
    /// own explicit budget; exhaustion/cancellation return an error, never a
    /// silently renewed allowance. Each later edit pays for its own fork.
    #[cfg(feature = "incremental")]
    pub fn context_reusing(
        &self,
        snapshot: &ProjectSnapshot,
        previous: &crate::operation::OperationSession,
        limits: twine::Limits,
    ) -> Result<PreparedContext, EditError> {
        if limits
            .cancellation
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(twine::Outcome::Cancelled.into());
        }
        let mut probes = self.probe_context(snapshot)?;
        let baseline = probes.seed(previous, limits)?;
        let probes = Arc::new(probes);
        *self.last_context.lock().unwrap() = Some(probes.clone());
        Ok(PreparedContext {
            list_hints: None,
            reuse_route: false,
            snapshot: snapshot.id().into(),
            edit_domain: EditDomain::entry(snapshot, usize::MAX)?,
            probes,
            expr_keys: Arc::default(),
            baseline,
        })
    }
    pub fn prepare_in(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        output: &str,
        request: &Request,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        self.prepare_many_in(
            snapshot,
            context,
            &[OutputRequest { output, request }],
            roots,
            limits,
        )
    }
    /// Apply a checked request constructor to a separately checked input value.
    /// The constructor's type_name describes its result, just as for prepare_in.
    pub fn prepare_call_in(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        output: &str,
        constructor: &Request,
        argument: &Request,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        self.prepare_requests(
            snapshot,
            context,
            &[OutputRequest {
                output,
                request: constructor,
            }],
            Some(argument),
            roots,
            limits,
        )
    }
    // Preloading reserves an initial block of internal module and export names.
    // Use ordinary linking for clients whose code mentions that namespace.
    fn can_preload_queries(
        &self,
        snapshot: &ProjectSnapshot,
        output: OutputRequest<'_>,
        input: Option<&Request>,
    ) -> bool {
        let reserved =
            |s: &str| s.contains("TwineTraversalLive") || s.contains("twineLiveOperation");
        !std::iter::once(output.request)
            .chain(input)
            .any(|r| reserved(&r.expression) || reserved(&r.type_name))
            && !reserved(output.output)
            && !snapshot.sources().values().any(|s| reserved(s))
            && !self.callbacks.iter().any(|c| reserved(&c.expression))
            && !self.bodies.iter().any(|b| reserved(&b.contract))
            && !self
                .constructor_rules
                .iter()
                .any(|r| reserved(&r.expression))
            && !self
                .products
                .iter()
                .any(|p| reserved(&p.expression) || reserved(&p.value_type))
    }
    pub fn prepare_many_in(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        self.prepare_requests(snapshot, context, requests, None, roots, limits)
    }
    fn prepare_requests(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        let started = Instant::now();
        let mut edit = self.prepare_lashing(snapshot, context, requests, argument, roots, limits)?;
        // `edit.timings` describes the traversal that produced the edit.
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        edit.timings.earlier_attempts_ms = (total_ms - edit.timings.total_ms).max(0.0);
        edit.timings.total_ms = total_ms;
        Ok(edit)
    }
    #[allow(clippy::too_many_arguments)]
    fn prepare_requests_once(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
        snag_pins: &std::collections::BTreeSet<syntax::Input>,
        snag: &lash::Slot<syntax::Input>,
        growth: &lash::Slot<lash::LashPoint>,
        halt: Option<&lash::Halt>,
    ) -> Result<SourceEdit, EditError> {
        let walks = std::rc::Rc::new(source_walks::Walks::default());
        let started = Instant::now();
        let mut result = self.prepare_requests_with_walks(
            snapshot, context, requests, argument, roots, limits, snag_pins, snag, growth, halt,
            &walks,
        );
        if let Ok(edit) = &mut result {
            // The traversal dropped its `Walker` after it took `total_ms`.
            let total_ms = started.elapsed().as_secs_f64() * 1000.0;
            edit.timings.teardown_ms = (total_ms - edit.timings.total_ms).max(0.0);
            edit.timings.total_ms = total_ms;
        }
        // Whatever the attempt came to, part of it rested on a walk that
        // stopped before its end.
        walks.check()?;
        result
    }
    /// A traversal of `snapshot` that has visited nothing and holds no pins.
    fn walker<'a>(
        &'a self,
        snapshot: &'a ProjectSnapshot,
        context: &'a PreparedContext,
        limits: &EditLimits,
        walks: &std::rc::Rc<source_walks::Walks>,
    ) -> Walker<'a> {
        Walker {
            policies: growth::Policies::default(),
            list_hints: vec![],
            list_route_hits: 0,
            list_route_misses: 0,
            snapshot,
            edit_domain: &context.edit_domain,
            callback_factories: &self.callbacks,
            callback_bodies: &self.bodies,
            constructor_rules: &self.constructor_rules,
            source_pins: Default::default(),
            solver_pins: Default::default(),
            proposals: vec![],
            collect_proposals: false,
            products: vec![],
            bundled: &self.bundled,
            probes: Probes::from_context(context.probes.clone(), limits.clone()),
            scopes: vec![BTreeMap::new()],
            patches: BTreeMap::new(),
            replacements: BTreeMap::new(),
            recipes: BTreeMap::new(),
            patch_locations: BTreeMap::new(),
            changed_spans: Default::default(),
            visits: 0,
            body_nodes: 0,
            body_depth: 0,
            pending: vec![],
            source_values: Default::default(),
            expr_keys: &context.expr_keys,
            site_summaries: Default::default(),
            unravel_cache: Default::default(),
            obligations: vec![],
            spliced: Default::default(),
            spliced_calls: vec![],
            splice_first: Default::default(),
            splice_again: None,
            patch_via: BTreeMap::new(),
            snag: Default::default(),
            snag_pins: Default::default(),
            halt: None,
            lasher_passed: false,
            growth: Default::default(),
            stepping: false,
            stepped: false,
            reversed: false,
            step_proposals: vec![],
            guards: vec![],
            walks: walks.clone(),
            entry_nodes: Default::default(),
            locating: None,
        }
    }
    /// One attempt at the requests. `walks` records that a walk over source
    /// values stopped before its end; the caller then discards the result.
    #[allow(clippy::too_many_arguments)]
    fn prepare_requests_with_walks(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
        snag_pins: &std::collections::BTreeSet<syntax::Input>,
        snag: &lash::Slot<syntax::Input>,
        growth: &lash::Slot<lash::LashPoint>,
        halt: Option<&lash::Halt>,
        walks: &std::rc::Rc<source_walks::Walks>,
    ) -> Result<SourceEdit, EditError> {
        if requests.is_empty() {
            return unsupported("a source transaction needs at least one output request");
        }
        if requests.len() > limits.traversal.source_sites {
            return out_of_budget("output requests exceed the source site budget");
        }
        if context.snapshot != snapshot.id() {
            return Err(EditError::StaleRevision);
        }
        let started = Instant::now();
        let original = &snapshot.sources()[snapshot.entry_path()];
        if original.len() > limits.source_bytes {
            return Err(EditError::SourceTooLarge);
        }
        let list_hints = context
            .list_hints
            .as_ref()
            .filter(|_| requests.len() == 1);
        let mut w = self.walker(snapshot, context, &limits, walks);
        w.list_hints = list_hints
            .map(|h| h.lock().unwrap().clone())
            .unwrap_or_default();
        w.snag = snag.clone();
        w.snag_pins = snag_pins.clone();
        w.halt = halt.cloned();
        w.growth = growth.clone();
        if context.reuse_route
            && requests.len() == 1
            && self.can_preload_queries(snapshot, requests[0], argument)
        {
            w.probes.enable_route()?;
        }
        w.prepare_rules(self)?;
        // Check all roots against the immutable revision. Function-bearing
        // request values keep their original captures through final validation.
        let outputs = requests
            .iter()
            .map(|output| w.prepare_output(*output, argument))
            .collect::<Result<Vec<_>, _>>()?;
        let setup_ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut route_ms = 0.0;
        let mut candidate_check_ms = 0.0;
        let mut validation_ms = 0.0;
        let mut passes_ms = 0.0;
        let attempts = if outputs.len() > 1 {
            limits.traversal.solve_attempts.min(2)
        } else {
            limits.traversal.solve_attempts.min(1)
        };
        if attempts == 0 {
            return unsupported("source solving needs at least one attempt");
        }
        let mut accepted = None;
        let mut program = None;
        let mut failure = None;
        for attempt in 0..attempts {
            if attempt > 0 {
                w.restart_attempt(&self.libraries)?;
            }
            let mut order = (0..outputs.len()).collect::<Vec<_>>();
            if attempt > 0 {
                order.reverse();
            }
            let result = (|| {
                let mut latest = None;
                for (position, index) in order.into_iter().enumerate() {
                    let phase = Instant::now();
                    let (site, request, ty) = &outputs[index];
                    w.collect_proposals = position + 1 < outputs.len();
                    let routed = w.walk(site.clone(), request.clone(), ty.clone());
                    route_ms += phase.elapsed().as_secs_f64() * 1000.0;
                    routed?;
                    let (candidate, patches, check, validation) =
                        w.validate_candidate(roots, &self.libraries)?;
                    candidate_check_ms += check;
                    validation_ms += validation;
                    if w.collect_proposals {
                        let phase = Instant::now();
                        w.pin_solutions()?;
                        validation_ms += phase.elapsed().as_secs_f64() * 1000.0;
                    }
                    latest = Some((candidate, patches));
                }
                Ok(latest.unwrap())
            })();
            match result {
                Ok(candidate) => {
                    accepted = Some(candidate);
                    break;
                }
                Err(
                    error @ (EditError::RuleFailed
                    | EditError::ValidationFailed
                    | EditError::ConflictingRequests),
                ) => failure = Some(error),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        let (candidate, patches) = match accepted {
            Some(accepted) => accepted,
            None => {
                let failure = failure.unwrap_or(EditError::ValidationFailed);
                // Branches of the requests may have converged on a shared
                // value with different demands. Solve again one value at a
                // time. If that fails too, report the original failure:
                //
                // | Failure | Cause |
                // | --- | --- |
                // | a conflict | two requests for one literal |
                // | a failed check | a later change broke a request that held when it was visited, as in a drag that moves x and asks y to stay |
                // | a snag | an unravel divides a request by a value that another request changes first, or needs an input pinned that only a pass pins |
                //
                // Return a snag that `SourceEditor::unravel` pins: it runs
                // these requests again and comes back here. Return at a cleat
                // too: the lashers go first. Return if a request reached a
                // cleat inside a lasher: the lasher did not take the request,
                // and a pass could fit it by an edit somewhere else.
                let halted = halt.is_some_and(|halt| halt.found.lock().unwrap().is_some());
                let converged = match failure {
                    EditError::ConflictingRequests | EditError::ValidationFailed => true,
                    EditError::RuleFailed => !w.has_snag_to_pin(),
                    _ => false,
                } && !halted
                    && !w.lasher_passed;
                if !converged {
                    return Err(failure);
                }
                // The passes start only from checks that reached their end.
                w.walks.check()?;
                let phase = Instant::now();
                let solved = w.solve_in_passes(&outputs, roots, &self.libraries);
                passes_ms = phase.elapsed().as_secs_f64() * 1000.0;
                match solved {
                    Ok(Some(solved)) => {
                        program = Some(solved.program);
                        (solved.candidate, solved.patches)
                    }
                    Ok(None) => return Err(failure),
                    // This error says more than the failure that led here:
                    // see `solve_in_passes`.
                    Err(error) => return Err(error),
                }
            }
        };
        let source_change = context
            .edit_domain
            .certify(snapshot, &candidate, &patches)?;
        w.probes.publish_route();
        if let Some(hints) = list_hints {
            *hints.lock().unwrap() = patches.iter().take(32).map(|p| p.span).collect();
        }
        Ok(SourceEdit {
            snapshot: snapshot.id().into(),
            source_change,
            candidate,
            candidate_program: program.unwrap_or_else(|| w.probes.candidate_program()),
            patches,
            usage: w.probes.usage,
            timings: SourceTimings {
                total_ms: started.elapsed().as_secs_f64() * 1000.0,
                setup_ms,
                route_ms,
                candidate_check_ms,
                validation_ms,
                passes_ms,
                teardown_ms: 0.0,
                earlier_attempts_ms: 0.0,
                query_check_ms: w.probes.check_ms,
                query_link_ms: w.probes.link_ms,
                query_run_ms: w.probes.run_ms,
                runtime_forks: w.probes.runtime_forks,
                runtime_fork_work: w.probes.runtime_fork_work,
                queries: w.probes.count,
                query_cache_hits: w.probes.cache_hits,
                query_checks: w.probes.checks,
                query_links: w.probes.links,
                linked_route_hits: w.probes.route_hits,
                result_cache_hits: 0,
                unravel_cache_hits: w.unravel_cache.hits,
                validation_cache_hits: w.probes.validation_cache_hits(),
                list_route_hits: w.list_route_hits,
                list_route_misses: w.list_route_misses,
                sites: w.visits,
                walked_expressions: w.walks.expressions.get(),
            },
        })
    }
}

fn preserve_types(
    old: &knot_checker::program::TypedProgram,
    new: &knot_checker::program::TypedProgram,
) -> Result<(), EditError> {
    let mut a = old.substitution.clone();
    let mut b = new.substitution.clone();
    for binding in old.bindings.values().filter(|b| b.global.is_some()) {
        let name = &binding.name;
        let key = knot_checker::solve::SchemeKey::TopLevel(name.clone());
        if let Some(next) = new.schemes.get(&key) {
            if knot_checker::print::print_scheme(&mut a, &binding.scheme)
                != knot_checker::print::print_scheme(&mut b, next)
            {
                return Err(EditError::Check(format!(
                    "edit changes inferred type of {name}"
                )));
            }
        }
    }
    Ok(())
}
/// Wall-clock timings of one request, in milliseconds.
///
/// `total_ms` is the whole request. `setup_ms`, `route_ms`,
/// `candidate_check_ms`, `validation_ms`, `passes_ms`, `teardown_ms` and
/// `earlier_attempts_ms` are its phases: they do not overlap, and they add
/// up to `total_ms` less the short stretches between them. The three
/// `query_*_ms` subtotals overlap the phases.
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct SourceTimings {
    pub total_ms: f64,
    pub setup_ms: f64,
    pub route_ms: f64,
    pub candidate_check_ms: f64,
    pub validation_ms: f64,
    /// Time spent solving in passes (see `passes.rs`), which the engine does
    /// after the first traversal ends in a conflict or a snag, or fails validation.
    /// The routing, candidate checks and validation of the passes count
    /// here and not in the three fields above.
    pub passes_ms: f64,
    /// Time spent freeing the query session and the other state of the
    /// traversal that produced the edit.
    pub teardown_ms: f64,
    /// Time spent on traversals of this request whose result the engine
    /// discarded: one that ended in a snag and was run again with an input
    /// pinned, one that stopped at a cleat, and one whose lasher or maker
    /// was not kept. The other phases describe the traversal that produced
    /// the edit.
    pub earlier_attempts_ms: f64,
    // Query subtotals overlap the phases above; they are not additional phases.
    pub query_check_ms: f64,
    pub query_link_ms: f64,
    pub query_run_ms: f64,
    /// Query sessions forked from an immutable checked runtime baseline.
    pub runtime_forks: usize,
    /// Includes successful and missed attempts; already charged in EditUsage.
    pub runtime_fork_work: u64,
    pub queries: usize,
    pub query_cache_hits: usize,
    /// The number of queries the request type checked. Every other query
    /// found its checked program in the cache.
    pub query_checks: usize,
    /// The number of queries the request linked into its session. Every
    /// other query called an operation that the session already held.
    pub query_links: usize,
    pub linked_route_hits: usize,
    /// Compatibility counter: decoded-result replay is retired; always zero.
    pub result_cache_hits: usize,
    /// Completed shared-global reverse expansions reused in the same wave.
    pub unravel_cache_hits: usize,
    /// Successful validation batches reused after exact dependency checks.
    pub validation_cache_hits: usize,
    pub list_route_hits: usize,
    pub list_route_misses: usize,
    pub sites: usize,
    /// The number of expressions that the walks over source values visited
    /// (see `source_walks.rs`).
    pub walked_expressions: usize,
}
/// Private construction guarantees validation precedes publication. The caller
/// owns file saving and must compare the complete snapshot immediately before it.
pub struct SourceEdit {
    snapshot: String,
    source_change: CheckedSourceChange,
    candidate: Arc<ProjectSnapshot>,
    candidate_program: Arc<knot_core::Program>,
    patches: Vec<LiteralPatch>,
    usage: crate::unravel::EditUsage,
    timings: SourceTimings,
}
impl SourceEdit {
    /// Exact source confinement for this accepted transition. This token does
    /// not establish executable equivalence or permit importing runtime values.
    pub fn source_change(&self) -> &CheckedSourceChange {
        &self.source_change
    }
    pub fn timings(&self) -> SourceTimings {
        self.timings
    }
    pub fn snapshot(&self) -> &str {
        &self.snapshot
    }
    pub fn candidate_source(&self) -> &str {
        &self.candidate.sources()[self.candidate.entry_path()]
    }
    /// The exact checked project that passed final validation, including its
    /// generated exports. Consumers can render it without checking source again.
    /// This does not publish the edit or prove that disk sources are still current.
    pub fn candidate_snapshot(&self) -> &Arc<ProjectSnapshot> {
        &self.candidate
    }
    /// Linked code for `candidate_snapshot`, without transaction query helpers
    /// or speculative runtime state. A receiving runtime must independently
    /// validate any reuse; this code does not authorize importing old handles.
    pub fn candidate_program(&self) -> &Arc<knot_core::Program> {
        &self.candidate_program
    }
    /// Typed exports of the exact validated candidate. No unchecked Core or
    /// caller-provided types can replace the candidate's code/type association.
    pub fn candidate_operations(
        &self,
        names: &[&str],
    ) -> Result<crate::operation::PreparedOperations, String> {
        crate::operation::PreparedOperations::from_linked(
            self.candidate_program.clone(),
            &self.candidate.graph.entry().program,
            names,
        )
    }
    pub fn patches(&self) -> &[LiteralPatch] {
        &self.patches
    }
    pub fn usage(&self) -> crate::unravel::EditUsage {
        self.usage
    }
}

struct Walker<'a> {
    list_hints: Vec<knot_syntax::Span>,
    list_route_hits: usize,
    list_route_misses: usize,
    edit_domain: &'a EditDomain,
    callback_factories: &'a [CallbackFactory],
    callback_bodies: &'a [CallbackBody],
    source_pins: source_pins::SourcePins,
    solver_pins: solver_pins::Pins,
    proposals: Vec<Site>,
    collect_proposals: bool,
    constructor_rules: &'a [ConstructorRule],
    products: Vec<RegisteredProduct>,
    snapshot: &'a ProjectSnapshot,
    bundled: &'a [knot_checker::program::TypedProgram],
    probes: Probes,
    scopes: Scopes,
    patches: BTreeMap<(u32, u32), LiteralPatch>,
    replacements: BTreeMap<(u32, u32), Spanned<CExpr>>,
    recipes: BTreeMap<(u32, u32), recipes::PendingRecipe>,
    patch_locations: recipes::Locations,
    changed_spans: std::collections::BTreeSet<(u32, u32)>,
    visits: usize,
    body_nodes: usize,
    body_depth: usize,
    pending: Vec<worklist::Work>,
    source_values: values::SourceValues,
    /// Summaries of child expressions, kept by the `PreparedContext`.
    expr_keys: &'a std::sync::Mutex<expr_keys::ExprKeys>,
    /// Summaries of the expressions of this request's sites, at most
    /// `expr_keys::MAX_REMEMBERED` of them.
    site_summaries: std::cell::RefCell<expr_keys::Remembered>,
    unravel_cache: unravel_cache::UnravelCache,
    // Retain each input obligation, including unchanged siblings and pins.
    obligations: Vec<(Site, TypedValue, Ty)>,
    guards: Vec<(Site, String)>,
    /// Spans of calls replaced as a whole. Patches inside them are dropped.
    spliced: std::collections::BTreeSet<(u32, u32)>,
    /// Those calls: what is reached through one is not unravelled further.
    spliced_calls: Vec<Arc<syntax::Caller>>,
    /// The uses of `#splice` definitions that this order of the passes
    /// replaces without unravelling into them, by their spans.
    splice_first: std::collections::BTreeSet<(u32, u32)>,
    /// The span of a use that the current pass replaced and that an earlier
    /// pass changed a source value through. `passes` moves it to
    /// `splice_first` and starts the order again.
    splice_again: Option<(u32, u32)>,
    /// The call each literal patch was reached through, if any.
    patch_via: BTreeMap<(u32, u32), Arc<syntax::Caller>>,
    /// Where a lasher could be added after the first snag of this attempt.
    snag: lash::Slot<syntax::Input>,
    /// Rule inputs pinned because unravelling below them snagged before.
    snag_pins: std::collections::BTreeSet<syntax::Input>,
    /// This request lashes: stop at the first cleat it reaches.
    halt: Option<lash::Halt>,
    /// True once a request reached a cleat that a lasher has been written
    /// after: the lasher did not take the request.
    lasher_passed: bool,
    /// The functions that choose a value where a list grows (`growth.rs`).
    policies: growth::Policies,
    /// The first list literal this attempt added an element to.
    growth: lash::Slot<lash::LashPoint>,
    /// Solving in passes: each pass stops at the first source value it
    /// changes, so the next starts from fresh values. See `passes.rs`.
    stepping: bool,
    stepped: bool,
    reversed: bool,
    step_proposals: Vec<(Site, TypedValue, Ty)>,
    walks: std::rc::Rc<source_walks::Walks>,
    /// The expression nodes of the entry module, for `source_identity`, which
    /// fills it on its first use.
    entry_nodes: std::cell::OnceCell<solver_pins::ExpressionNodes>,
    /// Set in a traversal of `SourceEditor::locate`, which edits nothing.
    locating: Option<locate::Locating>,
}
/// The error of a splice whose request does not materialize: the request's
/// type has no `materialize` for the value, it answered `Nothing`, or the
/// value it gave cannot be written as source. Holds the error that says which.
pub(in crate::traversal) struct Unmaterialized(EditError);
/// A rule's answer, read from its `Unravelled` value.
pub(in crate::traversal) enum RuleAnswer {
    Unravel(TypedValue),
    Splice,
    Snag,
}
impl Walker<'_> {
    /// Check and register what the application gave `editor`.
    fn prepare_rules(&mut self, editor: &SourceEditor) -> Result<(), EditError> {
        higher_order::validate_factories(&editor.callbacks, &editor.bodies)?;
        self.reject_retired_materializers()?;
        self.register_constructor_rules()?;
        self.register_products(&editor.products)
    }
    fn validate_candidate(
        &mut self,
        roots: &[std::path::PathBuf],
        libraries: &knot_core::Program,
    ) -> Result<(Arc<ProjectSnapshot>, Vec<LiteralPatch>, f64, f64), EditError> {
        self.install_candidate(roots, libraries, true)
    }
    /// Check the source with the edits so far and evaluate it, so values read
    /// from here on are the new ones. `check` also holds every retained
    /// request against it; a pass that is not the last skips that, because its
    /// requests were worked out from the old values.
    fn install_candidate(
        &mut self,
        roots: &[std::path::PathBuf],
        libraries: &knot_core::Program,
        check: bool,
    ) -> Result<(Arc<ProjectSnapshot>, Vec<LiteralPatch>, f64, f64), EditError> {
        let recipes::Construction { patches, locations } = self.finish_recipes()?;
        self.validate_source_pins()?;
        let phase = Instant::now();
        let candidate = self.edit_domain.apply(self.snapshot, &patches)?;
        if candidate.len() > self.probes.limits.source_bytes {
            return Err(EditError::SourceTooLarge);
        }
        let updated = ProjectSnapshot::load_reusing(
            self.snapshot.entry_path(),
            roots,
            &Default::default(),
            Some(candidate),
            self.snapshot.entry_extension(),
            Some(self.snapshot),
        )
        .map_err(EditError::Check)?;
        for (path, source) in updated.sources() {
            if path != self.snapshot.entry_path()
                && self.snapshot.sources().get(path) != Some(source)
            {
                return Err(EditError::StaleRevision);
            }
        }
        preserve_types(
            &self.snapshot.graph.entry().program,
            &updated.graph.entry().program,
        )?;
        self.edit_domain
            .certify(self.snapshot, &updated, &patches)?;
        self.replacements = replacements::checked(
            &patches,
            &locations,
            &updated.graph.entry().program.canonical,
        )?;
        let candidate_check_ms = phase.elapsed().as_secs_f64() * 1000.0;
        let phase = Instant::now();
        self.probes
            .install_candidate(self.snapshot, &updated, libraries)?;
        self.bind_literal_replacements(&updated)?;
        self.begin_candidate_values();
        if check {
            self.validate_obligations()?;
        }
        Ok((
            Arc::new(updated),
            patches,
            candidate_check_ms,
            phase.elapsed().as_secs_f64() * 1000.0,
        ))
    }
    pub(super) fn validate_obligations(&mut self) -> Result<(), EditError> {
        // Check root and every intermediate input obligation on the actual
        // candidate. A shared edit can invalidate an earlier satisfied sibling.
        let mut batch = Vec::new();
        let mut bytes = 0;
        let obligations = std::mem::take(&mut self.obligations);
        let guards = std::mem::take(&mut self.guards);
        for chunk in obligations.chunks(16) {
            // Names describe positions within this bounded helper, not the
            // transaction's visit count. Equal helper shapes can then reuse code
            // while each invocation receives its own typed request handles.
            for (i, (site, r, t)) in chunk.iter().enumerate() {
                let value = self.value_declaration(
                    site,
                    &format!("current{i}"),
                    &format!("twineObligation{i}Type"),
                )?;
                let request_ref = self.probes.reference(r)?;
                let declarations = format!(
                    "{value}request{i} :: {}\nrequest{i} = {request_ref}\n",
                    t.source()
                );
                self.probes.add_validation(
                    &mut batch,
                    &mut bytes,
                    declarations,
                    format!("fits request{i} current{i}"),
                )?;
            }
            self.probes.flush_validation(&mut batch)?;
            bytes = 0;
        }
        for (i, (site, predicate)) in guards.iter().enumerate() {
            let declarations =
                self.value_declaration(site, &format!("guard{i}"), &format!("twineGuard{i}Type"))?;
            self.probes.add_validation(
                &mut batch,
                &mut bytes,
                declarations,
                format!("let current = guard{i} in {predicate}"),
            )?;
        }
        self.probes.flush_validation(&mut batch)?;
        self.obligations = obligations;
        self.guards = guards;
        Ok(())
    }
    fn prepare_output(
        &mut self,
        output: OutputRequest<'_>,
        argument: Option<&Request>,
    ) -> Result<(Site, TypedValue, Ty), EditError> {
        let (ty, call) = if let Some(input) = argument {
            self.probes.declarations = format!(
                "input :: {}\ninput =\n{}",
                input.type_name,
                indent(&input.expression)
            );
            self.check_request_range(&input.expression)?;
            let (value, _) = self.probes.evaluate_lazy("input", None)?;
            let reference = self.probes.reference(&value)?;
            (
                format!("({}) -> ({})", input.type_name, output.request.type_name),
                format!("requested {reference}"),
            )
        } else {
            (output.request.type_name.clone(), "requested".into())
        };
        self.probes.declarations = format!(
            "requested :: {ty}\nrequested =\n{}",
            indent(&output.request.expression)
        );
        self.check_request_range(&output.request.expression)?;
        let (r, t) = self.probes.evaluate_lazy(&call, None)?;
        self.probes.declarations.clear();
        let site = self.output_site(output.output)?;
        Ok((site, r, t))
    }
    /// Refuse the request declared in `self.probes.declarations` if
    /// `expression`, its source, writes an `Int` literal outside the range of
    /// `Int`: evaluating the request would wrap the literal to another value.
    fn check_request_range(&mut self, expression: &str) -> Result<(), EditError> {
        if !request_range::may_exceed_int(expression) {
            return Ok(());
        }
        // `Probes::check` returns the program of an earlier request that
        // differs from this one only in its numbers.
        let checked = self.probes.check_literals("")?;
        request_range::check_int_literals(&checked)
    }
    pub(super) fn output_site(&mut self, output: &str) -> Result<Site, EditError> {
        let entry = &self.snapshot.graph.entry().program.canonical.name;
        let g = GlobalName {
            module: entry.clone(),
            name: output.into(),
        };
        let checked = self
            .probes
            .check(&format!("probe = {}\n", global_source(&g)))?;
        let ty = Ty::read(
            &mut checked.substitution.clone(),
            checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel("probe".into()))
                .unwrap()
                .ty,
        )?;
        let f = self
            .definition(&g)
            .ok_or_else(|| EditError::Unsupported("output binding not found".into()))?;
        let site = Site {
            recipe: None,
            candidate_source: false,
            via: None,
            input: None,
            synthetic: false,
            projections: vec![],
            module: entry.clone(),
            expr: Arc::new(f.body),
            scope: 0,
            locked: false,
            fixed: false,
            whole: Whole::No,
            ty: Some(ty),
        };
        Ok(site)
    }
    fn source(&self, s: &Site) -> Result<String, EditError> {
        syntax::render_current(
            s,
            &self.scopes,
            &self.replacements,
            &self.snapshot.graph.entry().program.canonical.name,
        )
    }
    /// A function that gives the first answer of `read` over the programs
    /// that can hold the declaration of the global `name`: each module of
    /// the project, each bundled library, and the unit of the instance of
    /// the derived data family that declares `name`, if `name` is a
    /// constructor or the dictionary of a generated instance
    /// (`knot_checker::request`). No module's program holds a generated
    /// declaration, so a reader that looks a declaration up by its global
    /// goes through here.
    fn find_declaration<T>(
        &self,
        name: &GlobalName,
        read: impl FnMut(&knot_checker::program::TypedProgram) -> Option<T>,
    ) -> Option<T> {
        find_declaration_in(self.snapshot, self.bundled, name, read)
    }
    fn definition(&self, g: &GlobalName) -> Option<CFnDef> {
        self.snapshot
            .graph
            .modules
            .iter()
            .map(|m| m.program.as_ref())
            .chain(self.bundled.iter())
            .find(|p| p.canonical.name == g.module)?
            .canonical
            .decls
            .iter()
            .find_map(|d| match &d.node {
                CDecl::Fn(f) if f.name == g.name => Some(f.clone()),
                _ => None,
            })
    }
    fn through_spliced(&self, site: &Site) -> bool {
        if self.spliced_calls.is_empty() {
            return false;
        }
        let mut via = site.via.as_ref();
        while let Some(caller) = via {
            if self.spliced_calls.iter().any(|spliced| Arc::ptr_eq(spliced, caller)) {
                return true;
            }
            via = caller.site.via.as_ref();
        }
        false
    }
    fn fits(&mut self, s: &Site, r: &TypedValue, t: &Ty) -> Result<bool, EditError> {
        debug_assert_eq!(*t, Ty::from_value(r.value_type()));
        let current = self.source_value(s)?;
        let value_type = Ty::from_value(current.value_type());
        let value = self
            .probes
            .call_typed(
                "Prelude.fits",
                &[r.clone(), current],
                &Ty::Named("Bool".into(), vec![]),
            )
            .map_err(|error| self.unchecked(error, t, &value_type))?;
        match self.probes.decode_live(&value)? {
            Data::Constructor(n, _) if n.module == ["Prelude"] => Ok(n.name == "True"),
            _ => Err(EditError::Internal("non-Bool validator".into())),
        }
    }
    /// Returns true if the request `r` of the type `t` is one of the two
    /// requests for exactly one value that a pass holds source values for when
    /// it visits them (see `passes.rs`):
    ///
    /// | Type of the request | Request |
    /// | --- | --- |
    /// | `Maybe a` | `Just value` |
    /// | `Sensitivity` of `Int`, `Integer`, `Float`, `String` or `()` | the constructor of the type with `Just value` |
    ///
    /// The unravels of the Prelude for `+`, `-`, `*`, `/` and `<>` return
    /// the second for an input that keeps its value. Returns false for every
    /// other request, also for one of a data type, a list or a tuple that
    /// only one value fits.
    fn names_one_value(&mut self, r: &TypedValue, t: &Ty) -> bool {
        let is_just = |name: &GlobalName| name.module == ["Prelude"] && name.name == "Just";
        match t {
            Ty::Named(name, _) if name == "Maybe" => self
                .probes
                .constructor_live(r)
                .is_ok_and(|(name, _)| is_just(&name)),
            Ty::Named(name, args) if name == knot_canonical::derived::FAMILY => {
                let scalar = match args.as_slice() {
                    [Ty::Unit] => true,
                    [Ty::Named(name, args)] => {
                        args.is_empty()
                            && matches!(name.as_str(), "Int" | "Integer" | "Float" | "String")
                    }
                    _ => false,
                };
                scalar
                    && matches!(
                        self.probes.decode_live(r),
                        Ok(Data::Constructor(_, held))
                            if matches!(held.as_slice(), [Data::Constructor(name, _)] if is_just(name))
                    )
            }
            _ => false,
        }
    }
    fn walk_one(&mut self, s: Site, r: TypedValue, t: Ty) -> Result<(), EditError> {
        // The call this was reached through has been replaced as a whole:
        // nothing is asked of its inputs any more.
        if self.through_spliced(&s) {
            return Ok(());
        }
        let mut completions = Vec::new();
        let result = self.walk_expansion(s, r, t, &mut completions);
        if result.is_ok() && !completions.is_empty() {
            // Worklist reversal runs children first, then this continuation.
            self.pending.push(worklist::Work::Complete(completions));
        }
        result
    }
    fn walk_expansion(
        &mut self,
        mut s: Site,
        mut r: TypedValue,
        mut t: Ty,
        completions: &mut Vec<usize>,
    ) -> Result<(), EditError> {
        // Each step to another expression keeps the request, and a name is
        // bound to a site that another request may have reached.
        let mut whole = s.whole;
        loop {
            s.whole = whole;
            self.visit_site()?;
            if self.locating.is_some() {
                if self.is_open(&r, &t, s.ty.as_ref())? {
                    return Ok(());
                }
            } else {
                self.obligations.push((s.clone(), r.clone(), t.clone()));
            }
            if self.locating.is_none() && self.fits(&s, &r, &t)? {
                // A later request in this pass must not break a request that
                // names one value and fits. Hold nothing for any other request
                // that fits, or some edits are lost: `Nothing` in
                // `(Nothing, Just 300)` would keep every source value that the
                // first element reads.
                if self.stepping && (whole == Whole::Yes || self.names_one_value(&r, &t)) {
                    self.hold_values(&s);
                }
                return Ok(());
            }
            // The current pass holds this value for another request.
            if self.stepping && self.is_held(&s) {
                return self.snag(&s);
            }
            if s.fixed {
                return unsupported("captured callback value is pinned");
            }
            if self.solver_pinned(&s) {
                return self.snag_at_solver_pin(&s);
            }
            // Pinned after a snag, and asked to change anyway.
            if self.snag_pinned(&s) {
                return self.snag(&s);
            }
            if self.collect_proposals {
                self.proposals.push(s.clone());
            }
            if self.stepping {
                self.step_proposals.push((s.clone(), r.clone(), t.clone()));
            }
            if !s.projections.is_empty() {
                let part = s.clone();
                match self.focus_projection(s)? {
                    projections::Focus::Direct(site) => s = site,
                    projections::Focus::Pinned => return self.snag_at_solver_pin(&part),
                    projections::Focus::Computed(site) => {
                        let site = Site { whole, ..site };
                        let lifted = self.lift_projection(site.clone(), &r, &t)?;
                        let (base, request, ty) = match lifted {
                            Ok(lifted) => lifted,
                            Err(cause) => return self.snag_because(&site, cause),
                        };
                        whole = base.whole;
                        s = base;
                        r = request;
                        t = ty;
                    }
                }
                continue;
            }
            if self.stepping
                && self
                    .splice_first
                    .contains(&(s.expr.span.start, s.expr.span.end))
                && self.lashable(&s)
            {
                return self.materialize(&s, &r, &t);
            }
            return match &s.expr.node {
                CExpr::Annotated(annotations, e) => {
                    let inner = Site {
                        ty: s.ty.clone(),
                        ..s.child(e)
                    };
                    if annotations.iter().any(|a| a.key == "cleat") {
                        self.cleat(&s, cleat_name(annotations))?;
                    }
                    s = inner;
                    continue;
                }
                CExpr::TypeApp(..) => {
                    s = s.without_type_arguments();
                    continue;
                }
                CExpr::Var(Ref::Local(n)) => {
                    let mut next = self.scopes[s.scope]
                        .get(n)
                        .cloned()
                        .ok_or_else(|| EditError::Unsupported(format!("missing local {n}")))?;
                    if next.ty.is_none() {
                        next.ty = s.ty.clone();
                    }
                    next.fixed |= s.fixed;
                    // The name stands for the same value as the expression
                    // it is bound to, so it continues the use's chain.
                    // A snag under the bound expression belongs to this use.
                    next.input = s.input.clone();
                    s = next;
                    continue;
                }
                CExpr::Var(reference_) => {
                    let g = reference(reference_, &s.module);
                    if self.is_target(&g) {
                        return self.arrive(s.ty.as_ref(), r, t);
                    }
                    if let Some(f) = self.definition(&g) {
                        // A value marked `#cleat` is a cleat where it is used.
                        if f.params.is_empty() && f.annotations.iter().any(|a| a.key == "cleat") {
                            self.cleat(&s, cleat_name(&f.annotations))?;
                        }
                        // A value whose definition cannot be edited is
                        // read like a call with no arguments. An edit
                        // inside it is a snag, which replaces this use if
                        // the definition is marked `#splice`.
                        if f.params.is_empty() && !self.own(&g, &f) {
                            let caller = Arc::new(syntax::Caller {
                                splice: has(&f.annotations, "splice"),
                                site: s.clone(),
                                request: r.clone(),
                                ty: t.clone(),
                            });
                            s = Site {
                                recipe: None,
                                candidate_source: false,
                                via: Some(caller),
                                input: s.input.clone(),
                                synthetic: false,
                                projections: vec![],
                                module: g.module,
                                expr: Arc::new(type_arguments::specialized_body(&f, s.ty.as_ref())),
                                scope: 0,
                                locked: s.locked,
                                fixed: s.fixed,
                                whole,
                                ty: s.ty.clone(),
                            };
                            continue;
                        }
                        if f.params.is_empty() && self.own(&g, &f) {
                            if self.shared_global(&s, &g, &r, &t, completions)? {
                                return Ok(());
                            }
                            s = Site {
                                recipe: None,
                                candidate_source: false,
                                via: s.via.clone(),
                                input: s.input.clone(),
                                synthetic: false,
                                projections: vec![],
                                module: g.module,
                                expr: Arc::new(type_arguments::specialized_body(&f, s.ty.as_ref())),
                                scope: 0,
                                locked: s.locked,
                                fixed: s.fixed,
                                whole,
                                ty: s.ty.clone(),
                            };
                            continue;
                        }
                    }
                    self.materialize(&s, &r, &t)
                }
                CExpr::If(condition, yes, no) => {
                    let condition = s.child(condition);
                    let taken = self.condition(&condition)?;
                    let mut selected = s.child(if taken { yes } else { no });
                    selected.ty = s.ty.clone();
                    selected.input = s.input.clone();
                    s = selected;
                    continue;
                }
                CExpr::Negate(e) if !matches!(e.node, CExpr::IntLit(_) | CExpr::FloatLit(_)) => {
                    let fun = s.child(&Spanned::new(
                        s.expr.span,
                        CExpr::Var(Ref::Builtin("negate".into())),
                    ));
                    let expr = Arc::new(Spanned::new(s.expr.span, CExpr::App(fun.expr, e.clone())));
                    self.call(Site { expr, ..s }, r, t)
                }
                CExpr::IntLit(_)
                | CExpr::FloatLit(_)
                | CExpr::StringLit(_)
                | CExpr::Unit
                | CExpr::Negate(_)
                | CExpr::Ctor(_) => self.materialize(&s, &r, &t),
                CExpr::Tuple(_) => {
                    let (children, rule, input) = self.default_product_rule(&s, &t)?;
                    self.remember_product_fields(&s, &children)?;
                    self.apply_field_rule(&s, &t, children, r, input, &rule)
                }
                CExpr::Record(_, _) | CExpr::RecordUpdate(_, _) => {
                    let (constructor, fields) = self.record_fields(&s)?;
                    self.route_constructor(&s, constructor, fields, r, t)
                }
                CExpr::List(_) => self.list(&s, r, t),
                CExpr::App(_, _) | CExpr::BinOp(_, _, _) => self.call(s, r, t),
                CExpr::Let(bs, b) => {
                    let input = s.input.clone();
                    s = self.let_site(&s, bs, b)?;
                    s.input = input;
                    continue;
                }
                CExpr::Case(value, arms) => {
                    let input = s.input.clone();
                    s = self.case_site(&s, value, arms)?;
                    s.input = input;
                    continue;
                }
                CExpr::FieldAccess(base, name) => {
                    let projected = s
                        .child(base)
                        .projected(ProjectionKind::Field(name.clone()), s.ty.clone());
                    s = projected;
                    continue;
                }
                _ => unsupported("no source route for this expression and constraint"),
            };
        }
    }
    /// Refuse a request for the value at `s`, which an earlier pass or an
    /// earlier request of a batch pinned.
    ///
    /// | Traversal | Result |
    /// | --- | --- |
    /// | a pass | a snag at `s` |
    /// | one that settles whole requests of a batch in order | `ValidationFailed`, which ends the order. The passes run after the last order. |
    fn snag_at_solver_pin(&mut self, s: &Site) -> Result<(), EditError> {
        if self.stepping {
            self.snag(s)
        } else {
            Err(EditError::ValidationFailed)
        }
    }
    /// Replace the expression at `s` with the value materialized from its
    /// request. A request that does not materialize is a snag at `s`.
    /// A traversal that locates (`locate.rs`) edits nothing and ends here.
    fn materialize(&mut self, s: &Site, r: &TypedValue, t: &Ty) -> Result<(), EditError> {
        if self.locating.is_some() {
            return self.stop_reading(s, "takes a request that an edit answers by replacing it");
        }
        match self.splice(s, r, t) {
            Err(Unmaterialized(cause)) => self.snag_because(s, cause),
            Ok(result) => result,
        }
    }
    /// Snag at `s`. Returns `cause`, the reason of the snag, where neither a
    /// `#splice` definition nor an input of an unravel takes the snag.
    fn snag_because(&mut self, s: &Site, cause: EditError) -> Result<(), EditError> {
        let recorded = self.snag.lock().unwrap().is_some();
        match self.snag(s) {
            Err(EditError::RuleFailed) if !recorded && self.snag.lock().unwrap().is_none() => {
                Err(cause)
            }
            result => result,
        }
    }
    /// Replace the expression at `s` with the value materialized from its
    /// request. Returns `Err(Unmaterialized)`, with nothing changed, when the
    /// request does not materialize; the caller decides where that snags.
    fn splice(
        &mut self,
        s: &Site,
        r: &TypedValue,
        t: &Ty,
    ) -> Result<Result<(), EditError>, Unmaterialized> {
        match self.splice_inner(s, r, t) {
            Ok(Ok(())) => Ok(Ok(())),
            Ok(Err(unmaterialized)) => Err(unmaterialized),
            Err(error) => Ok(Err(error)),
        }
    }
    /// Does the work of [`Self::splice`], with the two results the other way
    /// round so that `?` passes on every other error.
    fn splice_inner(
        &mut self,
        s: &Site,
        r: &TypedValue,
        t: &Ty,
    ) -> Result<Result<(), Unmaterialized>, EditError> {
        self.reject_partial_solver_pin(s)?;
        self.note_growth(s);
        if s.synthetic {
            return self.materialize_recipe(s, r, t).map(Ok);
        }
        if s.locked {
            return unsupported("this source expression is pinned");
        }
        let modules = &self.snapshot.graph.modules;
        let before = modules
            .iter()
            .find(|m| m.program.canonical.name == s.module)
            .and_then(|m| self.snapshot.editable_source(&m.path, s.expr.span));
        let Some(before) = before else {
            // Source that cannot be edited, such as that of the library: a
            // snag.
            return self.snag(s).map(Ok);
        };
        let before = before.to_string();
        let candidate = match self.choose_candidate(s, r, t) {
            Err(cause @ (EditError::RuleFailed | EditError::Unsupported(_))) => {
                return Ok(Err(Unmaterialized(cause)))
            }
            candidate => candidate?,
        };
        let mut replacement = candidate.edit;
        let source = &self.snapshot.sources()[self.snapshot.entry_path()];
        replacement = materialization::at_column(
            &replacement,
            source,
            s.expr.span.start as usize,
            self.probes.limits.source_bytes,
        )?;
        let key = (s.expr.span.start, s.expr.span.end);
        if self
            .spliced
            .iter()
            .any(|&(a, b)| a <= key.0 && key.1 <= b && (a, b) != key)
        {
            // The enclosing call is already being replaced as a whole.
            return Ok(Ok(()));
        }
        if let Some(previous) = self.patches.get(&key) {
            if previous.replacement != replacement {
                return Err(EditError::ConflictingRequests);
            }
        } else {
            if self.patches.keys().any(|&(a, b)| a < key.1 && key.0 < b) {
                return unsupported("overlapping source patches");
            }
            self.changed_spans.insert(key);
            self.stepped = true;
            if let Some(via) = &s.via {
                self.patch_via.insert(key, via.clone());
            }
            self.patch_locations.insert(
                key,
                vec![(key, knot_syntax::Span::new(0, replacement.len() as u32))],
            );
            self.patches.insert(
                key,
                LiteralPatch {
                    span: s.expr.span,
                    before,
                    replacement,
                },
            );
        }
        Ok(Ok(()))
    }
    /// Replace a whole call, a use of a `#splice` definition in source that
    /// can be edited, because unravelling failed there. Edits already routed
    /// out through its arguments are dropped: the printed value takes their
    /// place. Returns `Err(Unmaterialized)`, with nothing changed, when the
    /// call's request does not materialize.
    ///
    /// In a pass, every edit so far comes from an earlier pass, and a source
    /// value that such an edit pinned keeps its pin here. If one was routed
    /// through this call, set `splice_again`, which starts the order again.
    pub(super) fn splice_call(
        &mut self,
        caller: &Arc<syntax::Caller>,
    ) -> Result<Result<(), EditError>, Unmaterialized> {
        // Kept to put back if the request does not materialize.
        let before = (
            self.obligations.clone(),
            self.guards.clone(),
            self.patches.clone(),
            self.changed_spans.clone(),
            self.patch_locations.clone(),
            self.patch_via.clone(),
            self.spliced.clone(),
            self.spliced_calls.clone(),
        );
        // Requests recorded on the way through this call no longer apply:
        // the call is replaced, and its own request is checked in their place.
        let through = |site: &Site| {
            let mut via = site.via.clone();
            while let Some(found) = via {
                if Arc::ptr_eq(&found, caller) {
                    return true;
                }
                via = found.site.via.clone();
            }
            false
        };
        self.obligations.retain(|(site, _, _)| !through(site));
        self.guards.retain(|(site, _)| !through(site));
        let key = (caller.site.expr.span.start, caller.site.expr.span.end);
        let again = self.stepping && self.edited_through(caller);
        {
            // Edits inside the call, and edits elsewhere that were reached
            // through it (an argument's definition, say).
            let inside = self
                .patches
                .keys()
                .filter(|&&(a, b)| {
                    (key.0 <= a && b <= key.1 && (a, b) != key)
                        || self.patch_via.get(&(a, b)).is_some_and(|via| {
                            let mut via = Some(via.clone());
                            while let Some(found) = via {
                                if Arc::ptr_eq(&found, caller) {
                                    return true;
                                }
                                via = found.site.via.clone();
                            }
                            false
                        })
                })
                .copied()
                .collect::<Vec<_>>();
            for span in inside {
                self.patches.remove(&span);
                self.changed_spans.remove(&span);
                self.patch_locations.remove(&span);
                self.patch_via.remove(&span);
            }
            self.spliced.insert(key);
            self.spliced_calls.push(caller.clone());
        }
        let result = self.splice(&caller.site, &caller.request, &caller.ty);
        if result.is_err() {
            (
                self.obligations,
                self.guards,
                self.patches,
                self.changed_spans,
                self.patch_locations,
                self.patch_via,
                self.spliced,
                self.spliced_calls,
            ) = before;
        } else if again && matches!(result, Ok(Ok(()))) {
            self.splice_again = Some(key);
        }
        result
    }
    /// Return true if an edit so far is inside the call of `caller` or was
    /// routed through that call. Compare calls by where they are written:
    /// every pass makes its own `Caller` for a call.
    fn edited_through(&self, caller: &syntax::Caller) -> bool {
        let written = lash::input_key(&caller.site);
        let through = |via: Option<&Arc<syntax::Caller>>| {
            let mut via = via;
            while let Some(found) = via {
                if lash::input_key(&found.site) == written {
                    return true;
                }
                via = found.site.via.as_ref();
            }
            false
        };
        let (start, end) = (written.start, written.end);
        self.patches.keys().any(|&(a, b)| {
            (start <= a && b <= end && (a, b) != (start, end))
                || through(self.patch_via.get(&(a, b)))
        }) || self
            .recipes
            .values()
            .any(|pending| through(pending.via()))
    }
    fn list(
        &mut self,
        site: &Site,
        request: TypedValue,
        request_type: Ty,
    ) -> Result<(), EditError> {
        let Some(fields) = site.list_fields() else {
            return self.materialize(site, &request, &request_type);
        };
        let ctor = GlobalName {
            module: vec!["Prelude".into()],
            name: ":".into(),
        };
        self.route_constructor(site, ctor, fields.into(), request, request_type)
    }

    fn call(&mut self, mut s: Site, r: TypedValue, t: Ty) -> Result<(), EditError> {
        let (fun, args) = self.application_parts(&s, "")?;
        let request_name = self.probes.reference(&r)?;
        let call = self.checked_call(&s, fun, args, &t, &request_name, "")?;
        // A call to a function marked `#cleat` is a cleat.
        if call
            .definition
            .as_ref()
            .is_some_and(|f| f.annotations.iter().any(|a| a.key == "cleat"))
        {
            let name = cleat_name(&call.definition.as_ref().unwrap().annotations);
            self.cleat(&s, name)?;
        }
        if call.definition.is_none() {
            return self.constructor(&s, call.name, call.args, r, t, call.output);
        }
        let name = call.name.clone();
        if self.callback_factories.iter().any(|p| p.function == name)
            || !call.bodies.is_empty()
            || call.has_companions()
        {
            return self.higher_order_call(
                higher_order::SourceCall {
                    name,
                    args: call.args,
                    actuals: call.actuals,
                    declarations: call.declarations,
                    output: call.output,
                    request_type: t,
                    rules: call.rules.len(),
                    bodies: call.bodies,
                },
                &s,
                &r,
            );
        }
        // The conversion of `r` to the request that the selected rule takes,
        // where no rule takes `r` itself.
        let mut conversion = None;
        let selection = if call.rules.is_empty() {
            None
        } else if let Some(selected) = call.try_select()? {
            Some(selected)
        } else if let Some(converted) = call.convert()? {
            let selected = (converted.rule, converted.input.clone());
            conversion = Some(converted);
            Some(selected)
        } else if self.names_plain_value(&t, &call.output) {
            let (r, t) = self.optional_request(r, t)?;
            return self.call(s, r, t);
        } else {
            return Err(call.unselected());
        };
        let shape = call.shape();
        let passed = match (&selection, &conversion) {
            (Some((rule, _)), None) => call.passes_request(*rule, s.whole),
            _ => vec![],
        };
        let call_frame::CheckedCall {
            fun,
            args,
            rules,
            definition,
            output: output_type,
            ..
        } = call;
        let f = definition.unwrap();
        if selection.is_none() {
            self.retain_argument_pins(&args)?;
            if f.params.len() != args.len() {
                return unsupported("partial applications need callback forwarding");
            }
            let scope = self.scopes.len();
            self.scopes.push(self.scopes[fun.scope].clone());
            let caller = Arc::new(syntax::Caller {
                splice: has(&f.annotations, "splice"),
                site: s.clone(),
                request: r.clone(),
                ty: t.clone(),
            });
            for (p, mut a) in f.params.iter().zip(args) {
                // An argument reached through the body belongs to this call.
                a.via = Some(caller.clone());
                self.bind_pattern(p, a, scope, &name.module, false)?;
            }
            return self.schedule(
                Site {
                    recipe: None,
                    candidate_source: false,
                    via: Some(caller),
                    input: s.input.clone(),
                    synthetic: false,
                    projections: vec![],
                    module: name.module,
                    expr: Arc::new(f.body),
                    scope,
                    locked: fun.locked,
                    fixed: false,
                    whole: s.whole,
                    ty: Some(output_type),
                },
                r,
                t,
            );
        }
        let (selected, input) = selection.unwrap();
        let expression = call_frame::feeds_rule(&self.source(&rules[selected])?, shape.0, shape.1);
        // A snag in a call to a `#splice` function, from its rule or from
        // below its arguments, replaces the call.
        let mut args = args;
        for (i, arg) in args.iter_mut().enumerate() {
            arg.whole = passed.get(i).copied().unwrap_or(Whole::No);
        }
        if has(&f.annotations, "splice") {
            let caller = Arc::new(syntax::Caller {
                splice: true,
                site: s.clone(),
                request: r.clone(),
                ty: t.clone(),
            });
            for a in &mut args {
                a.via = Some(caller.clone());
            }
            s.via = Some(caller);
        }
        let (r, t) = match conversion {
            Some(conversion) => match self.convert_request(&s, &r, &conversion)? {
                Some(converted) => (converted, conversion.request),
                None => return conversions::UNANSWERED.refuse(self, &s),
            },
            None => (r, t),
        };
        self.apply_rule(&s, &t, args, r, input, &expression)
    }

    fn apply_rule(
        &mut self,
        site: &Site,
        request_type: &Ty,
        args: Vec<Site>,
        r: TypedValue,
        input: Ty,
        expression: &str,
    ) -> Result<(), EditError> {
        for arg in &args {
            self.reject_partial_solver_pin(arg)?;
        }
        self.apply_field_rule(site, request_type, args, r, input, expression)
    }

    // Generated field routes and the standard cons rule ignore feeds and route
    // requests into children, where partial solver pins remain enforceable.
    /// `site` is the call the rule answers for: a `Splice` replaces it.
    fn apply_field_rule(
        &mut self,
        site: &Site,
        request_type: &Ty,
        mut args: Vec<Site>,
        r: TypedValue,
        input: Ty,
        expression: &str,
    ) -> Result<(), EditError> {
        let pins = self.retain_argument_pins(&args)?;
        let mut values = self.source_arguments(&args)?;
        let mut parameters = (0..args.len())
            .map(|i| format!("arg{i}"))
            .collect::<Vec<_>>();
        let mut states = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            if pins[i] {
                if let Some(value) = self.solver_pin_value(arg)? {
                    values[i] = value;
                }
            }
            let pin = self.pin(arg.ty.as_ref(), &parameters[i], pins[i]);
            states.push(records::feed(&parameters[i], &pin));
        }
        parameters.push("request".into());
        values.push(r.clone());
        let proposal = self.probes.call_typed(
            &format!(
                "\\{} -> ({}) {} request",
                parameters.join(" "),
                expression,
                group(&states)
            ),
            &values,
            &Ty::Named("Unravelled".into(), vec![input.clone()]),
        )?;
        let input_value = match self.probes.unravelled_payload(&proposal, &input)? {
            RuleAnswer::Unravel(value) => value,
            RuleAnswer::Splice => return self.materialize(site, &r, request_type),
            RuleAnswer::Snag => return self.snag(site),
        };
        // A snag below an argument pins that argument for the next attempt.
        // One that is pinned already hands the snag to the call's own input.
        for arg in &mut args {
            if !self.snag_pinned(arg) {
                arg.input = Some(Arc::new((input_key(arg), arg.depth())));
            }
        }
        if args.len() == 1 {
            return self.schedule(args.pop().unwrap(), input_value, input);
        }
        let Ty::Tuple(ts) = input else {
            return Err(EditError::Internal("multiargument rule result".into()));
        };
        for (i, (a, t)) in args.into_iter().zip(ts).enumerate() {
            let r = self.probes.project_live(&input_value, Field::Index(i))?;
            self.schedule(a, r, t)?;
        }
        Ok(())
    }

    /// A materialized value remains editable on subsequent transactions. For
    /// the same constructor, follow its fields rather than replacing aliases or
    /// computations embedded in those fields. A constructor change uses the
    /// existing checked materializer at the original writable expression.
    fn constructor(
        &mut self,
        site: &Site,
        constructor: GlobalName,
        args: Vec<Site>,
        request: TypedValue,
        request_type: Ty,
        output: Ty,
    ) -> Result<(), EditError> {
        let mut site = site.clone();
        site.ty = Some(output);
        self.route_constructor(&site, constructor, args, request, request_type)
    }
    fn route_constructor(
        &mut self,
        site: &Site,
        constructor: GlobalName,
        mut args: Vec<Site>,
        request: TypedValue,
        request_type: Ty,
    ) -> Result<(), EditError> {
        if args.iter().any(|arg| arg.ty.is_none()) {
            return unsupported("constructor source fields need checked types");
        }
        self.remember_constructor_fields(site, &constructor, &args)?;
        // A `Sensitivity` request for a list wraps a `ListConstriction`:
        // route that one, as the rules for `:` take it. `select_split_rule`
        // splits a request that names one whole list.
        let cons = constructor_rules::is_cons(&constructor);
        let split = site.whole == Whole::Yes
            && !self
                .constructor_rules
                .iter()
                .any(|rule| rule.constructor == constructor);
        let (request, request_type) = match cons && !split {
            true => self.list_sensitivity(site, &request, &request_type)?,
            false => None,
        }
        .unwrap_or((request, request_type));
        for arg in &mut args {
            arg.whole = Whole::No;
        }
        if let Some((expression, input)) =
            self.select_constructor_rule(site, &constructor, &args, &request_type)?
        {
            if expression == "Prelude.unravelListCons"
                && self.try_list_route(site, &request, &request_type)?
            {
                return Ok(());
            }
            return self.apply_rule(site, &request_type, args, request, input, &expression);
        }
        if let Some((expression, input)) =
            self.select_registered_record_rule(site, &args, &request_type)?
        {
            return self.apply_field_rule(site, &request_type, args, request, input, &expression);
        }
        if let Some((expression, input)) =
            self.select_split_rule(site, Some(&constructor), &mut args, &request_type)?
        {
            return self.apply_field_rule(site, &request_type, args, request, input, &expression);
        }
        if let Some((expression, input)) = self.select_record_rule(site, &args, &request_type)? {
            return self.apply_field_rule(site, &request_type, args, request, input, &expression);
        }
        self.retain_argument_pins(&args)?;
        if let Some((expression, input)) =
            self.select_list_rule(site, &constructor, &args, &request_type)?
        {
            if self.try_list_route(site, &request, &request_type)? {
                return Ok(());
            }
            return self.apply_field_rule(site, &request_type, args, request, input, &expression);
        }
        // Any other request needs a rule that the application registers, or
        // names a value for the whole expression.
        self.materialize(site, &request, &request_type)
    }
}

/// Does the work of [`Walker::find_declaration`] for a caller that holds the
/// snapshot and the bundled libraries and no walker.
fn find_declaration_in<T>(
    snapshot: &ProjectSnapshot,
    bundled: &[knot_checker::program::TypedProgram],
    name: &GlobalName,
    read: impl FnMut(&knot_checker::program::TypedProgram) -> Option<T>,
) -> Option<T> {
    let unit = snapshot.graph.unit_of(name);
    snapshot
        .graph
        .modules
        .iter()
        .map(|m| m.program.as_ref())
        .chain(bundled.iter())
        .chain(unit.as_deref())
        .find_map(read)
}

fn group(xs: &[String]) -> String {
    if xs.len() == 1 {
        xs[0].clone()
    } else {
        format!("({})", xs.join(", "))
    }
}
fn flatten(s: &Site) -> (Site, Vec<Site>) {
    match &s.expr.node {
        CExpr::App(f, a) => {
            let (f, mut args) = flatten(&s.child(f));
            args.push(s.child(a));
            (f, args)
        }
        CExpr::BinOp(r, a, b) => (
            Site {
                expr: Arc::new(Spanned::new(s.expr.span, CExpr::Var(r.clone()))),
                ..s.clone()
            },
            vec![s.child(a), s.child(b)],
        ),
        _ => (s.clone(), vec![]),
    }
}
