//! Source companions retain the concrete callback and its lexical captures.
//! Checked call frames select exact dictionary evidence; ordinary companion
//! policies carry callback constraints.
use super::*;
use knot_checker::interface::table::instance_method_type;
use knot_checker::{
    ast::TExpr,
    program::{DictExpr, EvidenceSite, ResolvedReference, TypedProgram},
};

/// The definitions that one walk of `is_pinned` has visited.
#[derive(Default)]
pub(super) struct PinWalk {
    pinned: source_walks::Definitions,
    /// The definitions that `all_decided` has visited for this walk.
    decided: source_walks::Definitions,
}

impl Walker<'_> {
    pub(super) fn retain_argument_pins(&mut self, args: &[Site]) -> Result<Vec<bool>, EditError> {
        // Rules cannot waive pins by returning an unconstrained request. Keep
        // the original pinned value as a separate final validation obligation.
        let pins = args
            .iter()
            .map(|a| self.is_pinned(a))
            .collect::<Vec<_>>();
        for arg in args.iter().zip(&pins).filter_map(|(a, p)| p.then_some(a)) {
            // An empty synthetic construction has no editable fields or source
            // span of its own. Its pin holds by construction; do not require Eq
            // for an unused element type just to compare two empty shells.
            if arg.synthetic && arg.projections.is_empty() {
                let empty = match &arg.expr.node {
                    CExpr::List(parts) | CExpr::Tuple(parts) => parts.is_empty(),
                    CExpr::Record(_, fields) => fields.is_empty(),
                    _ => false,
                };
                if empty {
                    continue;
                }
            }
            // A value that no request can name stays as it is where nothing
            // that it reads changes.
            if let Some(ty) = &arg.ty {
                if self.incomparable(ty)?.is_some() {
                    // A pass that pins an input has decided each source value
                    // that the input reads.
                    if !self.stepping {
                        self.pin_source_dependencies(arg.clone())?;
                    }
                    continue;
                }
            }
            let (request, ty) = if let Some(value) = self.solver_pin_value(arg)? {
                self.exact_request(&value)?
            } else {
                let (source, helpers) = self.render_site_typed(arg, "twinePinType")?;
                self.probes.declarations = helpers;
                match &arg.ty {
                    Some(ty) => {
                        let request = self.exact_type(ty);
                        let source = self.exactly(ty, &format!("(\n{}\n)", indent(&source)));
                        self.probes.evaluate_lazy(&source, Some(&request))?
                    }
                    None => {
                        let (value, _) = self.probes.evaluate_lazy(&source, None)?;
                        self.exact_request(&value)?
                    }
                }
            };
            self.obligations.push((arg.clone(), request, ty));
        }
        Ok(pins)
    }

    /// Whether the input `s` of an unravel takes no request.
    pub(super) fn is_pinned(&self, s: &Site) -> bool {
        self.walk_pins(s, 0, &mut PinWalk::default())
    }
    /// Return false if an expression in `s` takes a request. A definition that
    /// `seen` contains gives true: the walk has checked it, and returns false
    /// as soon as one check does.
    pub(super) fn walk_pins(&self, s: &Site, depth: usize, seen: &mut PinWalk) -> bool {
        if !self.walk_expression(depth) {
            return true;
        }
        if s.fixed || self.solver_pinned(s) || self.snag_pinned(s) {
            return true;
        }
        if !s.projections.is_empty() {
            return self.projected_pin(s, depth + 1, seen);
        }
        if let CExpr::Var(Ref::Local(n)) = &s.expr.node {
            return !seen.pinned.enter_local(s, n)
                || self.scopes[s.scope]
                    .get(n)
                    .is_none_or(|a| self.walk_pins(a, depth + 1, seen));
        }
        if !s.locked && self.editable(s) {
            // Solving in passes: an input is pinned once every source value
            // it depends on has been decided.
            return self.stepping && self.all_decided(s, depth + 1, &mut seen.decided);
        }
        let mut pinned = |e: &Spanned<CExpr>| self.walk_pins(&s.child(e), depth + 1, seen);
        match &s.expr.node {
            CExpr::App(a, b) | CExpr::BinOp(_, a, b) => pinned(a) && pinned(b),
            CExpr::Annotated(_, e)
            | CExpr::Negate(e)
            | CExpr::Section(_, _, e)
            | CExpr::TypeApp(e, _)
            | CExpr::FieldAccess(e, _) => pinned(e),
            CExpr::List(es) | CExpr::Tuple(es) => es.iter().all(pinned),
            CExpr::Record(_, fs) => fs.iter().all(|(_, e)| pinned(e)),
            CExpr::RecordUpdate(b, fs) => pinned(b) && fs.iter().all(|(_, e)| pinned(e)),
            // Skip the condition, as `all_decided` does: unravelling goes
            // into the branch that ran and sends the condition no request.
            // The branch that did not run still counts.
            CExpr::If(_, t, f) => pinned(t) && pinned(f),
            CExpr::Case(value, arms) => {
                let mut bound = std::collections::BTreeSet::new();
                for (pattern, _) in arms {
                    syntax::bind_names(&pattern.node, &mut bound);
                }
                // A pattern that binds a name passes requests on to the
                // matched value, so skip that value only when no pattern
                // binds a name.
                (bound.is_empty() || pinned(value)) && arms.iter().all(|(_, body)| pinned(body))
            }
            CExpr::Let(bs, b) => pinned(b) && bs.iter().all(|(_, e)| pinned(e)),
            // Source that cannot be edited may still read a value that can.
            CExpr::Var(r) => {
                let name = reference(r, &s.module);
                self.definition(&name).is_none_or(|f| {
                    !f.params.is_empty()
                        || !self.own(&name, &f)
                        || !seen.pinned.enter_global(s, &name)
                        || self.walk_pins(
                            &Site {
                                expr: Arc::new(f.body),
                                module: name.module,
                                scope: 0,
                                ..s.clone()
                            },
                            depth + 1,
                            seen,
                        )
                })
            }
            _ => true,
        }
    }
    pub(super) fn condition(&mut self, site: &Site) -> Result<bool, EditError> {
        self.probes.declarations = self.current_declaration(site)?;
        let result = self.probes.boolean("current")?;
        self.guards.push((
            site.clone(),
            if result {
                "current".into()
            } else {
                "not current".into()
            },
        ));
        Ok(result)
    }
    pub(super) fn resolve_local(&self, mut s: Site) -> Result<Site, EditError> {
        for _ in 0..128 {
            if !s.projections.is_empty() {
                return Ok(s);
            }
            match &s.expr.node {
                CExpr::Var(Ref::Local(n)) => {
                    let mut next = self.scopes[s.scope]
                        .get(n)
                        .cloned()
                        .ok_or_else(|| EditError::Unsupported(format!("missing capture {n}")))?;
                    if next.ty.is_none() {
                        next.ty = s.ty.clone();
                    }
                    next.fixed |= s.fixed;
                    // Pin the input that uses the name when a request for the
                    // bound expression snags.
                    next.input = s.input.clone();
                    s = next;
                }
                _ => return Ok(s),
            }
        }
        out_of_budget("cyclic callback capture")
    }
    pub(super) fn resolve_function(
        &mut self,
        context: &Site,
        mut fun: Site,
        mut args: Vec<Site>,
        ambient: &str,
    ) -> Result<(Site, Vec<Site>), EditError> {
        for _ in 0..128 {
            fun = self.resolve_local(fun)?;
            if fun.ty.is_none()
                && (!fun.projections.is_empty()
                    || matches!(
                        fun.expr.node,
                        CExpr::FieldAccess(..) | CExpr::Case(..) | CExpr::Let(..)
                    ))
            {
                self.type_callable(context, &mut fun, &mut args, ambient)?;
            }
            if !fun.projections.is_empty() {
                fun = self.focus_callable(fun)?;
                continue;
            }
            // A called function keeps its type arguments: the checked call
            // needs them where nothing else gives the type.
            match fun.expr.node.without_type_arguments() {
                CExpr::App(_, _) | CExpr::BinOp(_, _, _) => {
                    let (f, mut prefix) = flatten(&fun);
                    if fun.locked {
                        for arg in &mut prefix {
                            arg.fixed = true;
                        }
                    }
                    prefix.extend(args);
                    fun = f;
                    args = prefix;
                }
                CExpr::Section(side, op, operand) if !args.is_empty() => {
                    let mut operand = fun.child(operand);
                    operand.fixed |= fun.locked;
                    args.insert(usize::from(*side == SectionSide::Right), operand);
                    fun = Site {
                        expr: Arc::new(Spanned::new(fun.expr.span, CExpr::Var(op.clone()))),
                        ty: None,
                        ..fun
                    };
                }
                CExpr::Lambda(params, body) if args.len() > params.len() => {
                    fun = self.enter_callable_body(
                        context,
                        fun.clone(),
                        &mut args,
                        params,
                        body,
                        None,
                        &fun.module,
                        ambient,
                    )?;
                }
                CExpr::Annotated(_, e) => {
                    fun = Site {
                        ty: fun.ty.clone(),
                        ..fun.child(e)
                    }
                }
                CExpr::FieldAccess(base, field) => {
                    fun = fun
                        .child(base)
                        .projected(ProjectionKind::Field(field.clone()), fun.ty.clone());
                }
                CExpr::Let(bindings, body) => fun = self.let_site(&fun, bindings, body)?,
                CExpr::Case(value, arms) => fun = self.case_site(&fun, value, arms)?,
                CExpr::If(c, t, f) => {
                    let taken = self.condition(&fun.child(c))?;
                    fun = Site {
                        ty: fun.ty.clone(),
                        ..fun.child(if taken { t } else { f })
                    };
                }
                CExpr::Var(r) => {
                    let g = reference(r, &fun.module);
                    if let Some(f) = self.definition(&g) {
                        if !f.params.is_empty()
                            && args.len() > f.params.len()
                            && f.annotations.iter().all(|a| a.key != "unravel")
                        {
                            fun = self.enter_callable_body(
                                context,
                                fun.clone(),
                                &mut args,
                                &f.params,
                                &f.body,
                                f.signature.as_ref().map(|s| &s.node.ty),
                                &g.module,
                                ambient,
                            )?;
                            continue;
                        }
                        // An annotation on a zero-parameter alias still belongs
                        // to that binding and must win before following its RHS.
                        if f.params.is_empty() && f.annotations.iter().all(|a| a.key != "unravel") {
                            // The body does not hold the type arguments.
                            if fun.ty.is_none() && matches!(fun.expr.node, CExpr::TypeApp(..)) {
                                self.type_callable(context, &mut fun, &mut args, ambient)?;
                            }
                            fun = Site {
                                recipe: None,
                                candidate_source: false,
                                via: None,
                                input: None,
                                synthetic: false,
                                projections: vec![],
                                module: g.module,
                                expr: Arc::new(type_arguments::specialized_body(&f, fun.ty.as_ref())),
                                scope: 0,
                                locked: fun.locked,
                                fixed: fun.fixed,
                                whole: Whole::No,
                                ty: fun.ty,
                            };
                            continue;
                        }
                    }
                    return Ok((fun, args));
                }
                _ => return Ok((fun, args)),
            }
        }
        unsupported("cyclic or deeply nested callback alias")
    }
    /// Enter a fully supplied prefix which returns another function. Its
    /// arguments retain their checked types and source activation; a captured
    /// partial-application argument was already marked fixed by the caller.
    #[allow(clippy::too_many_arguments)]
    fn enter_callable_body(
        &mut self,
        context: &Site,
        mut fun: Site,
        args: &mut Vec<Site>,
        params: &[Spanned<CPattern>],
        body: &Spanned<CExpr>,
        declared: Option<&knot_canonical::ast::CType>,
        module: &[String],
        ambient: &str,
    ) -> Result<Site, EditError> {
        self.type_callable(context, &mut fun, args, ambient)?;
        let mut output = fun.ty.clone().unwrap();
        let body = match declared {
            Some(declared) => type_arguments::specialized(body.clone(), declared, &output),
            None => body.clone(),
        };
        let scope = self.scopes.len();
        self.scopes.push(self.scopes[fun.scope].clone());
        for (param, arg) in params.iter().zip(args.drain(..params.len())) {
            self.bind_pattern(param, arg, scope, module, false)?;
            let Ty::Function(_, rest) = output else {
                return Err(EditError::Internal("returned callable prefix type".into()));
            };
            output = *rest;
        }
        Ok(Site {
            module: module.to_vec(),
            scope,
            ty: Some(output),
            ..fun.child(&body)
        })
    }
    /// Keep the original aggregate's checked callable/argument specialization
    /// before following its source fields. A Bool/String result alone must not
    /// let an Int capture silently default to Float after source reconstruction.
    fn type_callable(
        &mut self,
        context: &Site,
        fun: &mut Site,
        args: &mut [Site],
        ambient: &str,
    ) -> Result<(), EditError> {
        let (function, mut declarations) =
            self.render_site_typed(fun, "twineProjectedCallableType")?;
        let mut names = vec![];
        for (i, arg) in args.iter().enumerate() {
            let (value, helpers) =
                self.render_site_typed(arg, &format!("twineProjectedArg{i}Type"))?;
            declarations.push_str(&helpers);
            names.push(super::call_frame::inline(&value));
        }
        if let Some(output) = &context.ty {
            declarations.push_str(&format!(
                "hold :: {} -> {}\nhold x = x\n",
                output.source(),
                output.source()
            ));
        } else {
            declarations.push_str("hold x = x\n");
        }
        let params = (0..args.len()).map(|i| format!("a{i}")).collect::<Vec<_>>();
        declarations.push_str(&format!(
            "callableFrame = (\\f {} -> (hold (f {}), f, {})) ({function}) {}\n",
            params.join(" "),
            params.join(" "),
            group(&params),
            names.join(" ")
        ));
        self.probes.declarations = ambient.into();
        let checked = self.probes.check(&declarations)?;
        let scheme = checked
            .schemes
            .get(&knot_checker::solve::SchemeKey::TopLevel(
                "callableFrame".into(),
            ))
            .unwrap();
        let Ty::Tuple(mut frame) = Ty::read(&mut checked.substitution.clone(), scheme.ty)? else {
            return Err(EditError::Internal("callable source frame".into()));
        };
        let inputs = frame.pop().unwrap();
        fun.ty = frame.pop();
        let inputs = if args.len() == 1 {
            vec![inputs]
        } else if let Ty::Tuple(inputs) = inputs {
            inputs
        } else {
            return Err(EditError::Internal("callable source arguments".into()));
        };
        for (arg, ty) in args.iter_mut().zip(inputs) {
            arg.ty = Some(ty);
        }
        Ok(())
    }
    pub(super) fn method_definition(
        &self,
        query: &TypedProgram,
    ) -> Result<(GlobalName, CFnDef), EditError> {
        // The checked frame is `(\fun args -> ...) selectedFunction args`.
        // Its first argument is the exact callable whose annotation we need;
        // nested argument expressions may use the same method spelling with a
        // different dictionary. Never scan unrelated references by name.
        let mut frame = &query
            .definition("frame")
            .ok_or_else(|| EditError::Internal("missing checked call frame".into()))?
            .body;
        let mut callable = None;
        while let TExpr::App(function, argument) = &frame.node {
            callable = Some(argument.as_ref());
            frame = function;
        }
        let callable =
            callable.ok_or_else(|| EditError::Internal("invalid checked call frame".into()))?;
        let site = EvidenceSite::Expr(callable.id);
        let Some(ResolvedReference::Method {
            name: method,
            dictionary_index,
            ..
        }) = query.references.get(&site)
        else {
            return unsupported("selected callable has no method evidence");
        };
        let Some(DictExpr::Instance {
            interface, head, ..
        }) = query
            .dictionaries
            .get(&site)
            .and_then(|ds| ds.get(*dictionary_index))
        else {
            return unsupported("selected callable needs a concrete instance dictionary");
        };
        let actual = Ty::read(&mut query.substitution.clone(), callable.ty).ok();
        let found = self.find_declaration(head, |program| {
            let instance = program
                .instances
                .iter()
                .find(|i| &i.interface == interface && &i.head == head)?;
            let CDecl::Instance(decl) = &program.canonical.decls[instance.declaration].node else {
                return None;
            };
            let mut f = decl.methods.iter().find(|f| f.name == *method)?.clone();
            let declared = instance_method_type(interface, method, &decl.targets);
            if let (Some(declared), Some(actual)) = (declared, &actual) {
                f.body = type_arguments::specialized(f.body, &declared, actual);
            }
            let name = GlobalName {
                module: program.canonical.name.clone(),
                name: method.clone(),
            };
            Some((name, f))
        });
        match found {
            Some(found) => Ok(found),
            None => unsupported(&format!(
                "no reverse rule on the selected method dictionary for {}",
                method
            )),
        }
    }
    pub(super) fn fix_captures(&mut self, s: Site) -> Result<Site, EditError> {
        let mut s = self.resolve_local(s)?;
        let scope = self.scopes.len();
        let captures = self.scopes[s.scope].clone();
        let mut fixed = BTreeMap::new();
        for (name, capture) in captures {
            let mut capture = self.resolve_local(capture)?;
            capture.locked = true;
            capture.fixed = true;
            fixed.insert(name, capture);
        }
        self.scopes.push(fixed);
        s.scope = scope;
        s.locked = true;
        Ok(s)
    }
}

/// The span of each expression that `traced_call` builds. No source text has
/// this span, so a candidate has no patch for such an expression.
const BUILT: knot_syntax::span::Span = knot_syntax::span::Span {
    start: u32::MAX,
    end: u32::MAX,
};

fn built(node: CExpr) -> Spanned<CExpr> {
    Spanned::new(BUILT, node)
}

/// The expression `a ++ b ++ ..` for the lists `parts`, or `None` for no
/// part.
fn appended(parts: Vec<Spanned<CExpr>>) -> Option<Spanned<CExpr>> {
    parts.into_iter().reduce(|all, next| {
        built(CExpr::BinOp(Ref::Builtin("++".into()), Arc::new(all), Arc::new(next)))
    })
}

/// The expression for the list that holds `False` `index` times and then
/// `True`: the entry of a branch trace for the branch `index`.
fn taken(index: usize) -> Spanned<CExpr> {
    let flag = |name: &str| built(CExpr::Ctor(Ref::Builtin(name.into())));
    let mut flags = vec![flag("False"); index];
    flags.push(flag("True"));
    built(CExpr::List(flags))
}

/// The expression for the branch trace of `expr`: the `List Bool` that holds
/// an entry (`taken`) for each `if` and `case` that the evaluation of `expr`
/// goes through, in the order of the source. Returns `None` where `expr` has
/// no `if` and no `case`. The trace leaves out a lambda and a `do` block in
/// `expr`, and the body of a function that `expr` calls.
///
/// | `expr` | Trace |
/// | --- | --- |
/// | `if c then y else n` | the trace of `c`, then `if c then [True] ++ y' else [False, True] ++ n'`, with `y'` and `n'` the traces of `y` and `n` |
/// | `case s of p0 -> b0; ..` | the trace of `s`, then the same `case` with the entry for the arm and its trace in each arm |
/// | `l && r`, `l \|\| r` | the trace of `l`, then the trace of `r` where the operator evaluates `r` |
/// | `let bs in b` | the same `let` around the traces of the bound expressions and of `b` |
/// | any other | the traces of its parts |
fn branch_trace(expr: &Spanned<CExpr>) -> Option<Spanned<CExpr>> {
    let of = |parts: &[&Spanned<CExpr>]| {
        appended(parts.iter().filter_map(|part| branch_trace(part)).collect())
    };
    let after = |first: &Spanned<CExpr>, rest: Spanned<CExpr>| {
        appended(branch_trace(first).into_iter().chain([rest]).collect())
    };
    let empty = || built(CExpr::List(vec![]));
    match &expr.node {
        CExpr::If(condition, yes, no) => {
            let arm = |index: usize, body: &Spanned<CExpr>| {
                Arc::new(
                    appended(std::iter::once(taken(index)).chain(branch_trace(body)).collect())
                        .unwrap(),
                )
            };
            after(condition, built(CExpr::If(condition.clone(), arm(0, yes), arm(1, no))))
        }
        CExpr::Case(scrutinee, arms) => {
            let arms = arms
                .iter()
                .enumerate()
                .map(|(index, (pattern, body))| {
                    let trace =
                        appended(std::iter::once(taken(index)).chain(branch_trace(body)).collect());
                    (pattern.clone(), trace.unwrap())
                })
                .collect();
            after(scrutinee, built(CExpr::Case(scrutinee.clone(), arms)))
        }
        CExpr::BinOp(Ref::Builtin(op), left, right) if op == "&&" || op == "||" => {
            let Some(right) = branch_trace(right) else {
                return branch_trace(left);
            };
            let (yes, no) = if op == "&&" { (right, empty()) } else { (empty(), right) };
            after(left, built(CExpr::If(left.clone(), Arc::new(yes), Arc::new(no))))
        }
        CExpr::Let(bindings, body) => {
            let mut parts: Vec<&Spanned<CExpr>> = bindings.iter().map(|(_, bound)| bound).collect();
            parts.push(body);
            Some(built(CExpr::Let(bindings.clone(), Arc::new(of(&parts)?))))
        }
        CExpr::App(a, b) | CExpr::BinOp(_, a, b) => of(&[a, b]),
        CExpr::Negate(e)
        | CExpr::Section(_, _, e)
        | CExpr::FieldAccess(e, _)
        | CExpr::Annotated(_, e) => branch_trace(e),
        CExpr::List(parts) | CExpr::Tuple(parts) => of(&parts.iter().collect::<Vec<_>>()),
        CExpr::Record(_, fields) => of(&fields.iter().map(|(_, e)| e).collect::<Vec<_>>()),
        CExpr::RecordUpdate(base, fields) => {
            let mut parts: Vec<&Spanned<CExpr>> = vec![base];
            parts.extend(fields.iter().map(|(_, e)| e));
            of(&parts)
        }
        _ => None,
    }
}

/// The call `expr` with each argument that is a lambda with a branch trace
/// replaced by the lambda that returns the trace (`branch_trace`). Returns
/// `None` where the call has no such argument. The function reads through
/// `|>` and `$` to the call that they apply.
fn traced_call(expr: &Spanned<CExpr>) -> Option<Spanned<CExpr>> {
    match &expr.node {
        CExpr::App(function, argument) => {
            let traced = match &argument.node {
                CExpr::Lambda(parameters, body) => branch_trace(body)
                    .map(|trace| built(CExpr::Lambda(parameters.clone(), Arc::new(trace)))),
                _ => None,
            };
            let function_traced = traced_call(function);
            if traced.is_none() && function_traced.is_none() {
                return None;
            }
            Some(built(CExpr::App(
                function_traced.map_or_else(|| function.clone(), Arc::new),
                traced.map_or_else(|| argument.clone(), Arc::new),
            )))
        }
        CExpr::BinOp(Ref::Builtin(op), left, right) if op == "|>" => Some(built(CExpr::BinOp(
            Ref::Builtin(op.clone()),
            left.clone(),
            Arc::new(traced_call(right)?),
        ))),
        CExpr::BinOp(Ref::Builtin(op), left, right) if op == "$" => Some(built(CExpr::BinOp(
            Ref::Builtin(op.clone()),
            Arc::new(traced_call(left)?),
            right.clone(),
        ))),
        _ => None,
    }
}

impl Walker<'_> {
    /// Keep as a guard of the edit that each lambda that the call at `site`
    /// takes as a callback goes through the same `if` and `case` branches
    /// for every input that the call gives it. `output` is the type of the
    /// call. The companion of a callback answers for the branches that its
    /// body takes for the current input, and checks them against the input
    /// alone; this guard holds them against the values that the edit ends
    /// with, as `Walker::condition` does for an `if` in source.
    ///
    /// The guard compares the value of the call with each such lambda
    /// replaced by the lambda that returns its branch trace (`traced_call`).
    /// Where that value is a list, as for `map`, the guard compares the
    /// elements that the list has before and after the edit, so an edit that
    /// adds an element at the end or removes one there keeps the guard.
    /// Where it is a `Map`, as for `fmap`, the guard compares the values in
    /// the order of their keys and leaves the keys out, so an edit that
    /// renames a key keeps the guard.
    /// The function keeps no guard for a call that:
    ///
    /// | Call | Reason |
    /// | --- | --- |
    /// | has no lambda with an `if` or `case` as an argument | nothing to compare |
    /// | does not check with the replaced lambdas, as `filter` does not | the function fixes the type of the result of the callback |
    /// | has the type `output` with the replaced lambdas, as `sortOn` has | its value holds no trace |
    /// | fails when it runs with the replaced lambdas | the trace evaluates a condition that the call does not |
    pub(super) fn retain_callback_branches(
        &mut self,
        site: &Site,
        output: &Ty,
    ) -> Result<(), EditError> {
        if !site.projections.is_empty() {
            return Ok(());
        }
        let Some(traced) = traced_call(&site.expr) else {
            return Ok(());
        };
        let traced = Site {
            expr: Arc::new(traced),
            ty: None,
            recipe: None,
            via: None,
            input: None,
            ..site.clone()
        };
        let skipped = |error: &EditError| {
            matches!(error, EditError::Check(_) | EditError::Runtime(_) | EditError::Unsupported(_))
        };
        let evaluated = self.current_declaration(&traced).and_then(|declarations| {
            self.probes.declarations = declarations;
            let (trace, ty) = self.probes.evaluate("current", None)?;
            let original = trace.source()?;
            let predicate = match &ty {
                Ty::Named(name, _) if name == "List" => {
                    format!("Prelude.and (Prelude.zipWith (==) current {original})")
                }
                Ty::Named(name, _) if name == "Map.Map" => {
                    let values = |map: &str| format!("(Prelude.foldr (:) [] ({map}))");
                    format!(
                        "Prelude.and (Prelude.zipWith (==) {} {})",
                        values("current"),
                        values(&original)
                    )
                }
                _ => format!("current == {original}"),
            };
            let holds = ty != *output && self.probes.boolean(&predicate)?;
            Ok(holds.then_some(predicate))
        });
        match evaluated {
            Ok(Some(predicate)) => self.guards.push((traced, predicate)),
            Ok(None) => {}
            Err(error) if skipped(&error) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
}
