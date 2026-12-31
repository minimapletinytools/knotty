//! Lashing: add a call around an expression and unravel the request through
//! that call, where the request names a lasher and reaches a cleat.
//!
//! `e` becomes `e |> set_stroke default`, and the ordinary rule for
//! `set_stroke` then routes the request to the new argument. Nothing here
//! knows about any particular function. Candidates are the functions marked
//! `#lasher`, by the names the request lists, in that order. A lash only
//! ever goes right after a cleat.
//!
//! Also here: what happens to a snag. See [`Walker::snag`].
use super::*;
use super::syntax::Input;
use crate::unravel::LiteralPatch;
use std::sync::Mutex;

/// What a request says about lashing. No lasher names means never lash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lashing {
    /// The lashers the application is willing to use, by name, in the order
    /// to try them. One that makes a value is used to write a new element.
    pub lashers: Vec<String>,
    /// Patterns for the names of the cleats it is willing to lash onto. A
    /// cleat is used if any pattern matches its name. `*` in a pattern
    /// matches any text, and every other character matches itself. An
    /// unnamed cleat has the name `""`. The default is the one pattern `""`:
    /// a cleat with a name is used only by a request that asks for it.
    pub cleats: Vec<String>,
}
impl Default for Lashing {
    fn default() -> Self {
        Self {
            lashers: vec![],
            cleats: vec![String::new()],
        }
    }
}

/// True if `pattern` matches the whole of `name`: see [`Lashing::cleats`].
fn matches_name(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == name;
    };
    let Some(mut name) = name.strip_prefix(start) else {
        return false;
    };
    let mut parts = rest.split('*').collect::<Vec<_>>();
    let end = parts.pop().unwrap_or_default();
    for part in parts {
        let Some(at) = name.find(part) else {
            return false;
        };
        name = &name[at + part.len()..];
    }
    name.ends_with(end)
}

/// A cleat a lasher could go after, in entry-file coordinates.
#[derive(Clone, Debug)]
pub(super) struct LashPoint {
    pub span: knot_syntax::Span,
    /// The expression runs on to the right (`if`, `case`, `let`, a lambda),
    /// so it is parenthesised before anything is written after it.
    pub open: bool,
}
pub(super) type Slot<T> = Arc<Mutex<Option<T>>>;

/// Stops a traversal at the first cleat the request reaches.
#[derive(Clone, Default)]
pub(super) struct Halt {
    /// The cleats to stop at: see [`Lashing::cleats`].
    pub cleats: Vec<String>,
    /// Stop at a cleat. Off, the lashed cleats are still kept.
    pub lash: bool,
    /// Cleats already tried where no lasher was kept.
    pub skip: Vec<knot_syntax::Span>,
    /// Cleats a lasher has been written after: what is inside stays as
    /// written, so a request that still reaches one has not been taken.
    pub kept: Vec<knot_syntax::Span>,
    pub found: Slot<LashPoint>,
}

/// Traversals spent looking for and trying cleats for one request, before
/// what is left is unravelled without a lash.
const MAX_CLEATS: usize = 48;
/// Rule inputs pinned after snags for one request.
pub(super) const MAX_SNAG_PINS: usize = 16;
/// The message of the `OutOfBudget` error for a request that snags again
/// with `MAX_SNAG_PINS` inputs pinned.
pub(super) const TOO_MANY_PINS: &str = "more than 16 inputs were pinned after snags";

/// The name written in `#cleat("name")` or `#lasher("name")`.
pub(super) fn annotation_name(annotations: &[knot_canonical::ast::CAnnotation], key: &str) -> Option<String> {
    annotations.iter().find(|a| a.key == key).and_then(|a| match &a.value.node {
        CExpr::StringLit(name) => Some(name.clone()),
        _ => None,
    })
}
pub(super) fn cleat_name(annotations: &[knot_canonical::ast::CAnnotation]) -> String {
    annotation_name(annotations, "cleat").unwrap_or_default()
}
pub(super) fn has(annotations: &[knot_canonical::ast::CAnnotation], key: &str) -> bool {
    annotations.iter().any(|a| a.key == key)
}

impl Walker<'_> {
    /// The one test of whether unravel may change the source at `site`: it
    /// is in the entry file and not in a definition marked `#belay`.
    /// Library source and belayed source are the same thing to an edit.
    pub(super) fn editable(&self, site: &Site) -> bool {
        site.module == self.snapshot.graph.entry().program.canonical.name
            && self
                .snapshot
                .editable_source(self.snapshot.entry_path(), site.expr.span)
                .is_some()
    }

    /// A lasher can be written here.
    pub(super) fn lashable(&self, site: &Site) -> bool {
        !(site.synthetic || site.candidate_source || site.locked) && self.editable(site)
    }

    /// A definition whose body may be edited: see [`Self::editable`].
    pub(super) fn own(&self, name: &knot_core::GlobalName, f: &knot_canonical::ast::CFnDef) -> bool {
        name.module == self.snapshot.graph.entry().program.canonical.name
            && !self.snapshot.belayed(f.body.span)
    }

    /// The request has reached a cleat named `name` at `site`. When this
    /// request lashes, the traversal ends here so the lashers can be tried
    /// before anything inside the cleat is unravelled. A cleat in source
    /// that cannot be edited is ignored.
    pub(super) fn cleat(&mut self, site: &Site, name: String) -> Result<(), EditError> {
        let Some(halt) = &self.halt else {
            return Ok(());
        };
        if halt.kept.contains(&site.expr.span) {
            self.lasher_passed = true;
            return Err(EditError::RuleFailed);
        }
        if !halt.lash
            || !self.lashable(site)
            || halt.skip.contains(&site.expr.span)
            || !halt.cleats.iter().any(|pattern| matches_name(pattern, &name))
        {
            return Ok(());
        }
        let mut found = halt.found.lock().unwrap();
        if found.is_none() {
            *found = Some(LashPoint {
                span: site.expr.span,
                open: open(site),
            });
        }
        Err(EditError::RuleFailed)
    }

    /// Unravelling at `site` cannot go on: a rule answered `Snag`, or the
    /// edit would land in source that cannot be edited.
    ///
    /// The snag goes back up one level at a time, and at each level the rule
    /// is given the chance to send the request elsewhere before anything is
    /// replaced:
    ///
    /// - under a rule argument that is not pinned yet, that argument is
    ///   remembered, so the next attempt pins it and asks the rule again;
    /// - otherwise unravelling has failed at the call that was unravelled
    ///   into. If that call is a use of a `#splice` definition written in
    ///   source that can be edited, it is replaced with its own request.
    ///   If not, the call itself has snagged, one level up.
    ///
    /// A traversal that locates (`locate.rs`) pins and replaces nothing:
    /// `Walker::stop_part` ends the part of the output that snagged.
    pub(super) fn snag(&mut self, site: &Site) -> Result<(), EditError> {
        if self.locating.is_some() {
            return Err(EditError::RuleFailed);
        }
        let mut site = site.clone();
        loop {
            let depth = site.depth();
            let input = site
                .input
                .clone()
                .filter(|input| !self.snag_pins.contains(&input.0));
            // The argument was marked inside the innermost call: it is nearer.
            if let Some(input) = input.as_ref().filter(|input| input.1 >= depth) {
                return self.pin_next(&input.0);
            }
            let Some(caller) = site.via.clone() else {
                return match input {
                    Some(input) => self.pin_next(&input.0),
                    None => Err(EditError::RuleFailed),
                };
            };
            if caller.splice && self.lashable(&caller.site) {
                match self.splice_call(&caller) {
                    // The request has no value to print: the call has
                    // snagged too, one level up.
                    Err(Unmaterialized(_)) => {}
                    Ok(result) => return result,
                }
            }
            site = caller.site.clone();
        }
    }

    /// Fail this attempt, to be made again with `input` pinned.
    fn pin_next(&mut self, input: &Input) -> Result<(), EditError> {
        let mut slot = self.snag.lock().unwrap();
        if slot.is_none() {
            *slot = Some(input.clone());
        }
        Err(EditError::RuleFailed)
    }

    /// Return true if the input at `site` snagged in an earlier attempt, or if
    /// a value that it is a part of did.
    pub(super) fn snag_pinned(&self, site: &Site) -> bool {
        let span = site.expr.span;
        self.snag_pins.iter().any(|pin| {
            (pin.start, pin.end) == (span.start, span.end)
                && pin.module == site.module
                && pin.part.as_ref().is_none_or(|part| {
                    let mut around = site.projections.iter();
                    around.any(|projection| projection.names.contains(part))
                })
        })
    }

    /// Remember the first list literal that is given a new element: the end
    /// of a literal is being materialized. A maker could write the element.
    pub(super) fn note_growth(&mut self, site: &Site) {
        if !matches!(&site.expr.node, CExpr::List(rest) if rest.is_empty()) {
            return;
        }
        let literal = Site {
            synthetic: false,
            ..site.clone()
        };
        if !self.lashable(&literal) {
            return;
        }
        let mut growth = self.growth.lock().unwrap();
        if growth.is_none() {
            *growth = Some(LashPoint {
                span: site.expr.span,
                open: false,
            });
        }
    }
}

pub(super) fn input_key(site: &Site) -> Input {
    Input {
        module: site.module.clone(),
        start: site.expr.span.start,
        end: site.expr.span.end,
        part: site.projections.last().and_then(|part| part.names.last().cloned()),
    }
}

/// The expression at `site` runs on to the right as far as it can.
fn open(site: &Site) -> bool {
    matches!(
        site.expr.node,
        CExpr::If(_, _, _) | CExpr::Case(_, _) | CExpr::Let(_, _) | CExpr::Lambda(_, _)
    )
}

struct Lasher {
    /// What a request calls it: `#lasher("name")`, or the function's name.
    name: String,
    reference: String,
    /// Arguments before the wrapped value; every argument for a maker.
    leading: usize,
    /// Passes a value of its result type on as its last argument, so it can
    /// be added around one. Otherwise it makes a value from its arguments.
    wraps: bool,
}

fn result(ty: &knot_canonical::ast::CType) -> &knot_canonical::ast::CType {
    match ty {
        knot_canonical::ast::CType::Fn(_, rest) => result(rest),
        other => other,
    }
}
fn last_argument(ty: &knot_canonical::ast::CType) -> Option<&knot_canonical::ast::CType> {
    match ty {
        knot_canonical::ast::CType::Fn(argument, rest) => {
            last_argument(rest).or(Some(argument.as_ref()))
        }
        _ => None,
    }
}

fn arity(ty: &knot_canonical::ast::CType) -> usize {
    match ty {
        knot_canonical::ast::CType::Fn(_, rest) => 1 + arity(rest),
        _ => 0,
    }
}

/// Every `#lasher` function the entry module can name, with the spelling to
/// use there.
fn lashers(snapshot: &ProjectSnapshot) -> Vec<Lasher> {
    let entry = &snapshot.graph.entry().program.canonical;
    let registry = snapshot.graph.registry();
    let mut names = knot_canonical::env::Env::for_module(&entry.imports, Some(&registry));
    for decl in &entry.decls {
        if let CDecl::Fn(f) = &decl.node {
            names.declare_top_level_value(&f.name);
        }
    }
    let mut found = Vec::new();
    for module in &snapshot.graph.modules {
        let canonical = &module.program.canonical;
        // The spelling of one of the module's functions in the entry module.
        let spelling = |name: &str| {
            let target = if canonical.name == entry.name {
                Ref::TopLevel(name.to_string())
            } else {
                Ref::Imported {
                    module: canonical.name.clone(),
                    name: name.to_string(),
                }
            };
            if names.resolve_value(name).is_ok_and(|r| r == target) {
                return Some(name.to_string());
            }
            names.qualified_spelling(&entry.imports, &canonical.name, name)
        };
        for decl in &canonical.decls {
            let CDecl::Fn(f) = &decl.node else { continue };
            if !f.annotations.iter().any(|a| a.key == "lasher") {
                continue;
            }
            let Some(signature) = &f.signature else { continue };
            let arity = arity(&signature.node.ty);
            if arity == 0 {
                continue;
            }
            // Skip a function that the entry module's imports don't bring in.
            let Some(reference) = spelling(&f.name) else { continue };
            let wraps = last_argument(&signature.node.ty) == Some(result(&signature.node.ty));
            found.push(Lasher {
                name: annotation_name(&f.annotations, "lasher").unwrap_or_else(|| f.name.clone()),
                reference,
                leading: arity - usize::from(wraps),
                wraps,
            });
        }
    }
    found
}

/// Whether `source[span]` can be extended with `|> f x` in place without
/// parentheses: it must already stand alone between delimiters.
fn stands_alone(source: &str, span: knot_syntax::Span) -> bool {
    let before = source[..span.start as usize].trim_end();
    let after = source[span.end as usize..].trim_start_matches([' ', '\t']);
    let opens = before.ends_with(['[', ',', '(', '=']) && !before.ends_with("==");
    let closes = after.is_empty()
        || after.starts_with([',', ']', ')', '\n'])
        || after.starts_with("|>");
    opens && closes
}

/// A span that is one parenthesised expression, without its parentheses: the
/// lasher is written inside them.
fn unwrapped(source: &str, span: knot_syntax::Span) -> knot_syntax::Span {
    let text = &source[span.start as usize..span.end as usize];
    if !text.starts_with('(') || !text.ends_with(')') {
        return span;
    }
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i + 1 != text.len() {
                    return span;
                }
            }
            '"' => return span,
            _ => {}
        }
    }
    knot_syntax::Span::new(span.start + 1, span.end - 1)
}

/// Express an edit made to `lashed` (the source with a lasher inserted over
/// `region`) as patches to the original source.
fn rebase(
    original: &str,
    region: knot_syntax::Span,
    inserted: &str,
    patches: &[LiteralPatch],
) -> Option<Vec<LiteralPatch>> {
    let start = region.start as usize;
    let end = region.end as usize;
    let inserted_end = start + inserted.len();
    let shift = inserted.len() as i64 - (end - start) as i64;
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut within = inserted.to_owned();
    let mut within_shift = 0i64;
    for patch in patches {
        let (a, b) = (patch.span.start as usize, patch.span.end as usize);
        if b <= start {
            before.push(patch.clone());
        } else if a >= inserted_end {
            after.push(LiteralPatch {
                span: knot_syntax::Span::new(
                    (a as i64 - shift) as u32,
                    (b as i64 - shift) as u32,
                ),
                ..patch.clone()
            });
        } else if a >= start && b <= inserted_end {
            // Inside the lashed expression: fold it into the one replacement.
            let from = (a as i64 - start as i64 + within_shift) as usize;
            let to = (b as i64 - start as i64 + within_shift) as usize;
            within.replace_range(from..to, &patch.replacement);
            within_shift += patch.replacement.len() as i64 - (b - a) as i64;
        } else if a <= start && b >= inserted_end {
            // The whole lashed expression was replaced anyway.
            let original_end = (b as i64 - shift) as usize;
            return Some(
                before
                    .into_iter()
                    .chain([LiteralPatch {
                        span: knot_syntax::Span::new(a as u32, original_end as u32),
                        before: original[a..original_end].to_owned(),
                        replacement: patch.replacement.clone(),
                    }])
                    .collect(),
            );
        } else {
            return None;
        }
    }
    before.push(LiteralPatch {
        span: region,
        before: original[start..end].to_owned(),
        replacement: within,
    });
    before.extend(after);
    Some(before)
}

impl SourceEditor {
    /// One request, start to finish: lash at a cleat if the request names
    /// lashers and reaches one; otherwise unravel.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_lashing(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: EditLimits,
    ) -> Result<SourceEdit, EditError> {
        if self.lashing.lashers.is_empty() {
            return self.unravel(snapshot, context, requests, argument, roots, &limits, None, false);
        }
        let runs = std::cell::Cell::new(MAX_CLEATS);
        self.lash_at_cleats(snapshot, context, requests, argument, roots, &limits, &[], vec![], &runs)
    }

    /// Unravel, lashing at each cleat the request reaches.
    ///
    /// The traversal ends at the first cleat reached. The lashers are tried
    /// there; with one written in, the request is unravelled again from the
    /// start through the new source, which may reach and lash further
    /// cleats on other branches. A lasher is kept if that whole edit
    /// succeeds without the request reaching its cleat again (`kept`): it
    /// took what was asked there, and what is inside the cleat stays as
    /// written. If none is, the cleat is passed over (`skip`) and
    /// unravelled into as usual.
    ///
    /// So each cleat is decided by the request that arrives at it, and what
    /// happens on other branches (another lash, an ordinary edit, a value
    /// two branches share) is the ordinary unravel of the source with the
    /// lasher in it.
    #[allow(clippy::too_many_arguments)]
    fn lash_at_cleats(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: &EditLimits,
        kept: &[knot_syntax::Span],
        skip: Vec<knot_syntax::Span>,
        runs: &std::cell::Cell<usize>,
    ) -> Result<SourceEdit, EditError> {
        let mut halt = Halt {
            cleats: self.lashing.cleats.clone(),
            lash: true,
            skip,
            kept: kept.to_vec(),
            found: Slot::default(),
        };
        loop {
            // Out of traversals: what is left is unravelled without a lash.
            halt.lash = runs.get() > 0;
            runs.set(runs.get().saturating_sub(1));
            halt.found = Slot::default();
            let result = self.unravel(
                snapshot, context, requests, argument, roots, limits, Some(&halt), true,
            );
            let Some(point) = halt.found.lock().unwrap().clone() else {
                // No further cleat was reached: this is the ordinary result.
                return result;
            };
            if let Some(edit) = self.try_lashers(
                snapshot, context, requests, argument, roots, limits, &point, kept, &halt.skip, runs,
            )? {
                return Ok(edit);
            }
            // No lasher was kept here: carry on into the cleat.
            halt.skip.push(point.span);
        }
    }

    /// Unravel with no lashing. A snag that no `#splice` use takes pins the
    /// rule input it came from and the request is unravelled again, so the
    /// rule may send it elsewhere. With `make`, a new list element is
    /// written by a maker the request names.
    #[allow(clippy::too_many_arguments)]
    fn unravel(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: &EditLimits,
        halt: Option<&Halt>,
        make: bool,
    ) -> Result<SourceEdit, EditError> {
        let mut pins = std::collections::BTreeSet::new();
        let mut first = None;
        loop {
            let snag = Slot::default();
            let growth = Slot::default();
            let result = self.prepare_requests_once(
                snapshot,
                context,
                requests,
                argument,
                roots,
                limits.clone(),
                &pins,
                &snag,
                &growth,
                halt,
            );
            if halt.is_some_and(|halt| halt.found.lock().unwrap().is_some()) {
                return result;
            }
            match result {
                Ok(edit) => {
                    // Only where the element could be added anyway: a maker
                    // changes how it is written, not whether the list may grow.
                    let grown = growth.lock().unwrap().clone();
                    if let Some(point) = grown.filter(|_| make) {
                        if let Some(made) = self.try_makers(
                            snapshot, context, requests, argument, roots, limits, &point,
                        )? {
                            return Ok(made);
                        }
                    }
                    return Ok(edit);
                }
                Err(EditError::RuleFailed) => {
                    let input: Option<Input> = snag.lock().unwrap().clone();
                    match input {
                        Some(_) if pins.len() >= MAX_SNAG_PINS => {
                            return out_of_budget(TOO_MANY_PINS);
                        }
                        Some(input) if pins.insert(input.clone()) => {
                            first.get_or_insert(EditError::RuleFailed);
                        }
                        _ => return Err(EditError::RuleFailed),
                    }
                }
                // A retry that is refused some other way leaves the snag standing.
                Err(
                    EditError::ValidationFailed
                    | EditError::ConflictingRequests
                    | EditError::Unsupported(_),
                ) if first.is_some() => return Err(EditError::RuleFailed),
                // Out of budget, a runtime error, a candidate that does not
                // check: reported as it is.
                Err(error) => return Err(error),
            }
        }
    }

    /// A new element for the list literal at `point`, written as a call to a
    /// maker: `circle default default default`, with the request then
    /// unravelled through it. The first maker the request goes through wins.
    #[allow(clippy::too_many_arguments)]
    fn try_makers(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: &EditLimits,
        point: &LashPoint,
    ) -> Result<Option<SourceEdit>, EditError> {
        let original = &snapshot.sources()[snapshot.entry_path()];
        let literal = &original[point.span.start as usize..point.span.end as usize];
        let Some(body) = literal.strip_suffix(']') else {
            return Ok(None);
        };
        let elements = body.trim_end();
        let closing = &body[elements.len()..];
        let separator = if elements == "[" { "" } else { ", " };
        for maker in self.listed(snapshot, false) {
            if limits
                .runtime
                .cancellation
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(twine::Outcome::Cancelled.into());
            }
            let inserted = format!(
                "{elements}{separator}{}{}{closing}]",
                maker.reference,
                " default".repeat(maker.leading)
            );
            let mut made = String::with_capacity(original.len() + inserted.len());
            made.push_str(&original[..point.span.start as usize]);
            made.push_str(&inserted);
            made.push_str(&original[point.span.end as usize..]);
            if made.len() > limits.source_bytes {
                continue;
            }
            // A maker of another type, or one whose arguments have no
            // `Default`, does not check and is skipped.
            let Ok(candidate) = ProjectSnapshot::load_reusing(
                snapshot.entry_path(),
                roots,
                &Default::default(),
                Some(made),
                snapshot.entry_extension(),
                Some(snapshot),
            ) else {
                continue;
            };
            let Ok(made_context) = self.context(&candidate) else {
                continue;
            };
            // One new element, written by one call and nothing more.
            let edit = match self.unravel(
                &candidate, &made_context, requests, argument, roots, limits, None, false,
            ) {
                Ok(edit) => edit,
                Err(
                    EditError::RuleFailed
                    | EditError::ValidationFailed
                    | EditError::ConflictingRequests
                    | EditError::Unsupported(_)
                    | EditError::Check(_),
                ) => continue,
                Err(error) => return Err(error),
            };
            let Some(patches) = rebase(original, point.span, &inserted, &edit.patches) else {
                continue;
            };
            let Ok(source_change) = context
                .edit_domain
                .certify(snapshot, &edit.candidate, &patches)
            else {
                continue;
            };
            return Ok(Some(SourceEdit {
                snapshot: snapshot.id().into(),
                source_change,
                patches,
                ..edit
            }));
        }
        Ok(None)
    }

    /// Try each lasher at `point`.
    #[allow(clippy::too_many_arguments)]
    fn try_lashers(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        requests: &[OutputRequest<'_>],
        argument: Option<&Request>,
        roots: &[std::path::PathBuf],
        limits: &EditLimits,
        point: &LashPoint,
        kept: &[knot_syntax::Span],
        skip: &[knot_syntax::Span],
        runs: &std::cell::Cell<usize>,
    ) -> Result<Option<SourceEdit>, EditError> {
        let original = &snapshot.sources()[snapshot.entry_path()];
        // A parenthesised expression keeps its parentheses, with the lasher
        // written inside them.
        let inner = unwrapped(original, point.span);
        // An `if` keeps its own parentheses, or is given some.
        let (inner, bare_open) = if point.open {
            (point.span, inner == point.span)
        } else {
            (inner, false)
        };
        let expression = &original[inner.start as usize..inner.end as usize];
        let expression = if bare_open {
            format!("({expression})")
        } else {
            expression.to_owned()
        };
        let expression = expression.as_str();
        let bare = inner == point.span && stands_alone(original, point.span);
        for lasher in self.listed(snapshot, true) {
            if limits
                .runtime
                .cancellation
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(twine::Outcome::Cancelled.into());
            }
            let call = format!(
                "{expression} |> {}{}",
                lasher.reference,
                " default".repeat(lasher.leading)
            );
            let inserted = if bare { call } else { format!("({call})") };
            let mut lashed = String::with_capacity(original.len() + inserted.len());
            lashed.push_str(&original[..point.span.start as usize]);
            lashed.push_str(&inserted);
            lashed.push_str(&original[point.span.end as usize..]);
            if lashed.len() > limits.source_bytes {
                continue;
            }
            // A lasher of the wrong type, or one whose arguments have no
            // `Default`, does not check and is skipped.
            let Ok(candidate) = ProjectSnapshot::load_reusing(
                snapshot.entry_path(),
                roots,
                &Default::default(),
                Some(lashed),
                snapshot.entry_extension(),
                Some(snapshot),
            ) else {
                continue;
            };
            let Ok(lashed_context) = self.context(&candidate) else {
                continue;
            };
            // Where the cleat's expression is in the new source, and where
            // everything already kept or passed over has moved to.
            let lead = usize::from(!bare);
            let here = knot_syntax::Span::new(
                point.span.start + lead as u32,
                point.span.start + (lead + expression.len()) as u32,
            );
            let grown = inserted.len() as i64 - (point.span.end - point.span.start) as i64;
            let moved = |span: &knot_syntax::Span| {
                let shift = |at: u32, by: i64| (at as i64 + by) as u32;
                if span.end <= point.span.start {
                    *span
                } else if span.start >= point.span.end {
                    knot_syntax::Span::new(shift(span.start, grown), shift(span.end, grown))
                } else if span.start >= inner.start && span.end <= inner.end {
                    let by = here.start as i64 - inner.start as i64;
                    knot_syntax::Span::new(shift(span.start, by), shift(span.end, by))
                } else {
                    knot_syntax::Span::new(span.start, shift(span.end, grown))
                }
            };
            let mut kept_there = kept.iter().map(moved).collect::<Vec<_>>();
            kept_there.push(here);
            let mut skip_there = skip.iter().map(moved).collect::<Vec<_>>();
            // This cleat takes one lasher: it is not lashed again.
            skip_there.push(here);
            let edit = match self.lash_at_cleats(
                &candidate,
                &lashed_context,
                requests,
                argument,
                roots,
                limits,
                &kept_there,
                skip_there,
                runs,
            ) {
                Ok(edit) => edit,
                Err(
                    EditError::RuleFailed
                    | EditError::ValidationFailed
                    | EditError::ConflictingRequests
                    | EditError::Unsupported(_)
                    | EditError::Check(_),
                ) => continue,
                Err(error) => return Err(error),
            };
            // Report the lashing and the unravel through it as one edit to
            // the original source.
            let Some(patches) = rebase(original, point.span, &inserted, &edit.patches) else {
                continue;
            };
            let Ok(source_change) = context
                .edit_domain
                .certify(snapshot, &edit.candidate, &patches)
            else {
                continue;
            };
            return Ok(Some(SourceEdit {
                snapshot: snapshot.id().into(),
                source_change,
                patches,
                ..edit
            }));
        }
        Ok(None)
    }

    /// The lashers the request names that the entry file can write, in the
    /// request's order: those that wrap a value, or those that make one.
    fn listed(&self, snapshot: &ProjectSnapshot, wraps: bool) -> Vec<Lasher> {
        let mut all = lashers(snapshot);
        let mut found = Vec::new();
        for name in &self.lashing.lashers {
            let mut i = 0;
            while i < all.len() {
                if all[i].wraps == wraps && all[i].name == *name {
                    found.push(all.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn span(source: &str, text: &str) -> knot_syntax::Span {
        let start = source.find(text).unwrap();
        knot_syntax::Span::new(start as u32, (start + text.len()) as u32)
    }
    #[test]
    fn an_expression_between_delimiters_needs_no_parentheses() {
        for source in ["x = [a, b c]", "x = f (b c)", "x = b c\n", "x = b c |> g"] {
            assert!(stands_alone(source, span(source, "b c")), "{source}");
        }
        for source in ["x = f b c", "x = b c + 1", "x = 1 + b c", "x = a == b c"] {
            assert!(!stands_alone(source, span(source, "b c")), "{source}");
        }
    }
    #[test]
    fn edits_inside_the_lashed_expression_fold_into_one_patch() {
        let original = "x = [a, b]";
        let region = span(original, "b");
        let inserted = "b |> f default";
        // lashed: "x = [a, b |> f default]"; the unravel then spliced `default`.
        let lashed = "x = [a, b |> f default]";
        let patch = LiteralPatch {
            span: span(lashed, "default"),
            before: "default".into(),
            replacement: "(7)".into(),
        };
        let patches = rebase(original, region, inserted, &[patch]).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].span, region);
        assert_eq!(patches[0].before, "b");
        assert_eq!(patches[0].replacement, "b |> f (7)");
    }
    #[test]
    fn edits_outside_keep_their_place_in_the_original() {
        let original = "y = 1\nx = [b]\nz = 2";
        let region = span(original, "b");
        let lashed = "y = 1\nx = [b |> f default]\nz = 2";
        let patches = rebase(
            original,
            region,
            "b |> f default",
            &[
                LiteralPatch {
                    span: span(lashed, "1"),
                    before: "1".into(),
                    replacement: "(9)".into(),
                },
                LiteralPatch {
                    span: span(lashed, "2"),
                    before: "2".into(),
                    replacement: "(8)".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(patches.len(), 3);
        assert_eq!(patches[0].span, span(original, "1"));
        assert_eq!(patches[2].span, span(original, "2"));
    }
}
