//! Compile a declared callback-body reverse contract into ordinary checked Knot.
//! Generated helpers return a request or a candidate with the check that the
//! final candidate passes, and never source patches (see `Answer`).
use super::*;
mod aggregates;
mod branches;
mod higher_order;
mod lenses;
mod multi;

/// `contract` is a type witness taking the actual callback and outer request.
/// The witness value is never executed. Its type gives the request that the
/// generated companion returns for an input of the type `a`: `Sensitivity a`
/// or `Maybe a` (`Answer`). The contract of a callback of several arguments
/// names the same one of the two for every argument.
#[derive(Clone, Debug)]
pub struct CallbackBody {
    pub function: GlobalName,
    pub argument: usize,
    pub contract: String,
}
pub(super) struct GeneratedBody {
    pub factory: String,
    pub declarations: String,
}
/// What a generated companion returns for its input, which the type of its
/// contract decides. The engine gives a callback with no contract a companion
/// that answers `Request` (`knot_checker`, `default_callback_requests`).
///
/// | Answer | Contract | `current`, which the helper of a node takes and returns | An input that the body returns or projects |
/// | --- | --- | --- | --- |
/// | `Request` | `Sensitivity a` | the request for the input so far and the requests that the nodes collect (`Compiler::carried`) | the helper puts the request of the node in `current` at the part that the body projects, or collects it where the part holds the request of an earlier node (`Compiler::requested_input`) |
/// | `Value` | `Maybe a` | the candidate value of the input so far | the helper writes the value that `Walker::candidate_policy` chooses over that part of `current` |
///
/// The helper of a node returns, with `current`, the check that the final
/// candidate passes: the body takes the same `if` and `case` branches for the
/// candidate, and the value of the node for the candidate fits the request of
/// the node. A companion that answers `Value` has the final candidate. A
/// companion that answers `Request` makes it: it combines the collected
/// requests into the request that it returns (`Compiler::combined`) and
/// calls `materialize` with that request and `Just` of the input, which gives
/// the value that the input takes when the edit changes nothing else. The
/// companion snags where `materialize` returns `Nothing`, where the candidate
/// fails a check, and where the result of the callback for the candidate
/// does not fit the request for the result. The source walker holds the
/// branches of a lambda against the values that the whole edit ends with
/// (`Walker::retain_callback_branches`).
///
/// In a traversal that locates (`locate.rs`), no value changes: a node stops
/// only at an open request, a companion makes no candidate and runs no check,
/// and `Compiler::combined` combines the collected requests with `combine`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Request,
    Value,
}
impl Answer {
    /// The answer that a companion gives for one input of the type `input`
    /// when its contract returns `request` for it, or `None` for a contract
    /// that the engine generates no companion for.
    pub(super) fn of_contract(input: &Ty, request: &Ty) -> Option<Self> {
        if request == &optional(input.clone()) {
            Some(Self::Value)
        } else if request == &constructor_rules::sensitivity_of(input) {
            Some(Self::Request)
        } else {
            None
        }
    }
}
struct Compiler<'w, 's> {
    walker: &'w mut Walker<'s>,
    answer: Answer,
    input: Ty,
    ambient: String,
    prefix: String,
    symbol: String,
    declarations: String,
    nodes: usize,
    multi: Option<multi::Inputs>,
    dependencies: BTreeMap<String, Vec<usize>>,
    /// The path of each node so far that puts a request on the input of a
    /// companion that answers `Request`, without the steps that match a
    /// pattern on the whole value.
    landings: Vec<Vec<ProjectionKind>>,
    /// True if a node so far adds a closing function to `current`
    /// (`Compiler::carried`).
    closing: bool,
    /// True where a node puts a request on the input that can add an element
    /// with an open part to a list: the value of the node reaches a list, and
    /// the request is not a `Maybe`, which holds a whole value.
    grows: bool,
}
struct Node {
    /// The type of the value of the node.
    value: Ty,
    forward: String,
    unravel: String,
    depends: bool,
}
fn optional(ty: Ty) -> Ty {
    Ty::Named("Maybe".into(), vec![ty])
}
pub(super) fn callback_shape(forward: &Ty) -> Result<(Vec<Ty>, Ty), EditError> {
    let mut inputs = Vec::new();
    let mut output = forward;
    while let Ty::Function(input, rest) = output {
        if matches!(**input, Ty::Function(..)) {
            return unsupported("callbacks that accept functions are not supported yet");
        }
        inputs.push(*input.clone());
        output = rest;
    }
    if inputs.is_empty() {
        return unsupported("body companion needs a callback function");
    }
    Ok((inputs, output.clone()))
}
impl Walker<'_> {
    pub(super) fn generate_body_in(
        &mut self,
        callback: &Site,
        output_request: &Ty,
        ambient: &str,
        answer: Answer,
    ) -> Result<GeneratedBody, EditError> {
        if self.body_depth >= 8 {
            return out_of_budget("callback body compilation exceeded 8 nested companions");
        }
        self.body_depth += 1;
        let result = self.compile_body(callback, output_request, ambient, answer);
        self.body_depth -= 1;
        result
    }
    fn compile_body(
        &mut self,
        callback: &Site,
        output_request: &Ty,
        ambient: &str,
        answer: Answer,
    ) -> Result<GeneratedBody, EditError> {
        if matches!(&callback.ty, Some(Ty::Function(_, output)) if matches!(**output, Ty::Function(..)))
        {
            return self.compile_multi_body(callback, output_request, ambient, answer);
        }
        let Some(Ty::Function(input, output)) = &callback.ty else {
            return unsupported("body companion needs a unary callback");
        };
        if answer == Answer::Request {
            self.takes_requests(std::slice::from_ref(&**input))?;
        }
        let mut prefix = format!("twineBody{}x{}", self.visits, self.scopes.len());
        while self
            .snapshot
            .sources()
            .values()
            .any(|source| source.contains(&prefix))
        {
            prefix.push('x');
        }
        let symbol = format!("{prefix}Argument");
        let callback = self.fix_captures(callback.clone())?;
        let mut argument = callback.clone();
        argument.module = vec![];
        argument.scope = 0;
        argument.expr = Arc::new(Spanned::new(
            callback.expr.span,
            CExpr::Var(Ref::TopLevel(symbol.clone())),
        ));
        argument.ty = Some(*input.clone());
        argument.fixed = false;
        argument.synthetic = true;
        let scope = self.scopes.len();
        self.scopes.push(BTreeMap::from([
            ("bodyCallback".into(), callback.clone()),
            ("bodyArgument".into(), argument),
        ]));
        let span = callback.expr.span;
        let application = Site {
            recipe: None,
            candidate_source: false,
            via: None,
            input: None,
            synthetic: true,
            projections: vec![],
            module: callback.module.clone(),
            expr: Arc::new(Spanned::new(
                span,
                CExpr::App(
                    Arc::new(Spanned::new(
                        span,
                        CExpr::Var(Ref::Local("bodyCallback".into())),
                    )),
                    Arc::new(Spanned::new(
                        span,
                        CExpr::Var(Ref::Local("bodyArgument".into())),
                    )),
                ),
            )),
            scope,
            locked: true,
            fixed: false,
            whole: Whole::No,
            ty: Some(*output.clone()),
        };
        let mut compiler = Compiler {
            walker: self,
            answer,
            input: *input.clone(),
            ambient: ambient.into(),
            prefix,
            symbol,
            declarations: String::new(),
            nodes: 0,
            multi: None,
            dependencies: BTreeMap::new(),
            landings: Vec::new(),
            closing: false,
            grows: false,
        };
        let root = compiler.emit(application, output_request)?;
        // The solve stays in Maybe; the factory lifts it into a rule's answer.
        let outer = format!("{}Factory", compiler.prefix);
        let factory = format!("{outer}Solve");
        let (forward, feed, asked) = (
            format!("({} -> {})", input.source(), output.source()),
            input.source(),
            output_request.source(),
        );
        let open = match answer {
            Answer::Value => None,
            // `takes_requests` refused each type that has no open request.
            Answer::Request => Some(
                (compiler.walker.sensitivity_requests().open)(input)
                    .ok_or_else(|| EditError::Internal("open request of a callback input".into()))?,
            ),
        };
        let combine = match answer {
            Answer::Value => String::new(),
            Answer::Request => compiler.combined()?,
        };
        let candidate = match answer {
            Answer::Value => String::new(),
            Answer::Request => compiler.materialize_requests(input, "wanted", "input")?,
        };
        let locating = compiler.walker.locating.is_some();
        let (answered, solve) = match answer {
            // A contract that takes `Maybe a` can name only the whole input.
            Answer::Value if locating => {
                let open = compiler.is_open(output_request, output);
                (
                    optional(*input.clone()),
                    format!("if {open} then Just Nothing else Just (Just input)\n"),
                )
            }
            Answer::Request if locating => {
                let open_request = compiler.is_open(output_request, output);
                let open = open.as_ref().unwrap();
                (
                    constructor_rules::sensitivity_of(input),
                    format!("if {open_request} then Just {open} else do\n  (asked, _) <- {} input {} request\n  {combine} input asked\n", root.unravel, Compiler::nothing_asked(open)),
                )
            }
            Answer::Value => (
                optional(*input.clone()),
                format!("if fits request (actual input) then Just Nothing else do\n  (candidate, guard) <- {} input input request\n  if guard candidate && fits request (actual candidate) then Just (Just candidate) else Nothing\n", root.unravel),
            ),
            Answer::Request => (
                constructor_rules::sensitivity_of(input),
                format!("if fits request (actual input) then Just {open} else do\n  (asked, guard) <- {} input {} request\n  wanted <- {combine} input asked\n  candidate <- {candidate}\n  if guard candidate && fits request (actual candidate) then Just wanted else Nothing\n", root.unravel, Compiler::nothing_asked(open.as_ref().unwrap()), open = open.as_ref().unwrap()),
            ),
        };
        let answered = answered.source();
        compiler.declarations.push_str(&format!("{outer} :: {forward} -> {feed} -> {asked} -> Unravelled {answered}\n{outer} actual input request = orSnag ({factory} actual input request)\n"));
        compiler.declarations.push_str(&format!("{factory} :: {forward} -> {feed} -> {asked} -> Maybe {answered}\n{factory} actual input request = {solve}"));
        // Check every generated signature/evidence before any reverse execution.
        compiler.walker.probes.declarations = ambient.into();
        compiler.walker.probes.check(&compiler.declarations)?;
        Ok(GeneratedBody {
            factory: outer,
            declarations: compiler.declarations,
        })
    }
    /// Returns the error `Unsupported` where one of `inputs`, the types of the
    /// arguments of a callback, has no `Sensitivity` instance
    /// (`sensitivity_problem`). A companion that answers `Request` calls the
    /// instances of these types and of their parts, and an explicit contract
    /// can name `Sensitivity a` for a type that has none.
    fn takes_requests(&self, inputs: &[Ty]) -> Result<(), EditError> {
        for input in inputs {
            if let Some(problem) = self.sensitivity_problem(input) {
                return unsupported(&format!(
                    "a companion returns a Sensitivity request only for a type with a Sensitivity instance, and the argument type {} has none: {problem}",
                    input.display()
                ));
            }
        }
        Ok(())
    }
    pub(super) fn pin_typed_policy_expression(
        &mut self,
        expression: &str,
        ty: &Ty,
    ) -> Result<(), EditError> {
        self.probes.declarations.clear();
        let signature = format!("bodyPolicy :: {}\n", ty.source());
        let checked = self
            .probes
            .check(&format!("{signature}bodyPolicy =\n{}", indent(expression)))?;
        let definition = checked
            .canonical
            .decls
            .iter()
            .find_map(|d| match &d.node {
                CDecl::Fn(f) if f.name == "bodyPolicy" => Some(f),
                _ => None,
            })
            .unwrap();
        self.pin_source_dependencies(Site {
            recipe: None,
            candidate_source: false,
            via: None,
            input: None,
            synthetic: true,
            projections: vec![],
            module: checked.canonical.name.clone(),
            expr: Arc::new(definition.body.clone()),
            scope: 0,
            locked: true,
            fixed: true,
            whole: Whole::No,
            ty: Some(ty.clone()),
        })
    }
}
impl Compiler<'_, '_> {
    /// The type of the value that `current` holds the request for in a
    /// companion that answers `Request`: the input, or the tuple of the
    /// arguments of a callback of several.
    fn requested(&self) -> Ty {
        match &self.multi {
            None => self.input.clone(),
            Some(inputs) => Ty::Tuple(inputs.types.clone()),
        }
    }
    /// The type of `current`, which the helper of a node takes. In a
    /// companion that answers `Value` it is the candidate value of the input
    /// so far. In a companion that answers `Request` it is a tuple of three,
    /// for the value of the type `v` that `requested` gives the type of:
    ///
    /// | Element | Type | Holds |
    /// | --- | --- | --- |
    /// | the request so far | `Sensitivity v` | the request of each node at the part that the node is, where no earlier node put a request at that part |
    /// | the collected requests | `List (v -> Maybe (Sensitivity v))` | for each node, latest first, a function that takes the value of the input and returns the request of the node as a request for the whole value, with every other part open |
    /// | the closing functions | `List (v -> Sensitivity v -> Maybe (Sensitivity v))` | for each node that found the request of an earlier node at its part, a function that takes a value and a request and puts `exactly` of the part of the value at that part of the request |
    ///
    /// `Compiler::combined` declares the function that returns the request
    /// for the input from the three.
    fn carried(&self) -> Ty {
        if self.answer == Answer::Value {
            return self.input.clone();
        }
        let value = self.requested();
        let request = constructor_rules::sensitivity_of(&value);
        let list = |element: Ty| Ty::Named("List".into(), vec![element]);
        let function = |from: Ty, to: Ty| Ty::Function(Box::new(from), Box::new(to));
        Ty::Tuple(vec![
            request.clone(),
            list(function(value.clone(), optional(request.clone()))),
            list(function(
                value,
                function(request.clone(), optional(request)),
            )),
        ])
    }
    /// The expression for `current` of a companion that answers `Request`
    /// before any node has a request: `open`, the open request of the value,
    /// and no collected request.
    fn nothing_asked(open: &str) -> String {
        format!("({open}, [], [])")
    }
    /// The type of what the helper of a node returns in `Maybe`: `current`,
    /// and the check that the final candidate passes.
    fn returned(&self) -> Ty {
        Ty::Tuple(vec![
            self.carried(),
            Ty::Function(
                Box::new(self.input.clone()),
                Box::new(Ty::Named("Bool".into(), vec![])),
            ),
        ])
    }
    /// The expression for a node that asks nothing more of the input: it
    /// returns `current`. `check` is the condition on `value`, the final
    /// candidate.
    fn keep(&self, check: &str) -> String {
        format!("Just (current, \\value -> {check})")
    }
    /// The last statements of a `do` block of a node that returns what
    /// `call`, the call of the helper of a node below it, returns. `check`
    /// is a further condition on `value`, the final candidate.
    fn then(&self, call: &str, check: &str) -> String {
        format!("(candidate, guard) <- {call}\npure (candidate, \\value -> guard value && {check})")
    }
    /// The expression of a node that returns what `call` returns. See `then`.
    fn pass(&self, call: &str, check: &str) -> String {
        format!("do\n{}", indent(&self.then(call, check)))
    }
    // Type queries inspect original callback expressions, not the executable
    // helpers emitted so far. Their environment needs only the enclosing
    // context and the concrete callback input. Including `declarations` here
    // repeatedly checks and retains growing prefixes of the reverse program.
    // Each rendered expression supplies its own capture/type identities; the
    // complete executable body is still checked at the end of compile_body.
    fn metadata(&self) -> String {
        let mut result = format!(
            "{}{} :: {}\n{} = undefined\n",
            self.ambient,
            self.symbol,
            self.input.source(),
            self.symbol
        );
        if let Some(inputs) = &self.multi {
            for (symbol, ty) in inputs.symbols.iter().zip(&inputs.types) {
                result.push_str(&format!(
                    "{symbol} :: {}\n{symbol} = undefined\n",
                    ty.source()
                ));
            }
        }
        result
    }
    fn forward(&mut self, site: &Site, name: &str) -> Result<(Ty, bool), EditError> {
        let (source, helpers) = self
            .walker
            .render_site_typed(site, &format!("{name}Type"))?;
        self.declarations.push_str(&helpers);
        let ty = if let Some(ty) = &site.ty {
            ty.clone()
        } else {
            self.walker.probes.declarations = format!("{}{helpers}", self.metadata());
            let checked = self
                .walker
                .probes
                .check(&format!("nodeValue =\n{}", indent(&source)))?;
            let scheme = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel(
                    "nodeValue".into(),
                ))
                .unwrap();
            Ty::read(&mut checked.substitution.clone(), scheme.ty)?
        };
        let source = self.bind_multi_roots(&source);
        self.declarations.push_str(&format!(
            "{name} :: {} -> {}\n{name} {} =\n{}",
            self.input.source(),
            ty.source(),
            self.symbol,
            indent(&source)
        ));
        let dependency = self.dependency_source(site)?;
        let depends = if let Some(inputs) = &self.multi {
            let roots = inputs
                .symbols
                .iter()
                .enumerate()
                .filter_map(|(i, symbol)| dependency.contains(symbol).then_some(i))
                .collect::<Vec<_>>();
            let depends = !roots.is_empty();
            self.dependencies.insert(name.into(), roots);
            depends
        } else {
            dependency.contains(&self.symbol)
        };
        Ok((ty, depends))
    }
    /// A field selected from a visible construction depends only on that field,
    /// not on unused siblings in its rendered projection. The full forward
    /// helper still checks pattern matches and keeps their runtime guards.
    fn dependency_source(&self, site: &Site) -> Result<String, EditError> {
        let mut value = site.clone();
        for _ in 0..128 {
            let path = std::mem::take(&mut value.projections);
            if !path.is_empty() {
                value.ty = path[0].input.clone();
            }
            value = self.walker.resolve_local(value)?;
            value.projections.extend(path);
            if value.projections.is_empty() {
                return self.walker.source(&value);
            }
            let first = value.projections.remove(0);
            let rest = std::mem::take(&mut value.projections);
            if matches!(first.kind, ProjectionKind::Match { .. }) {
                value.projections = rest;
                continue;
            }
            let Some(mut selected) = projections::direct(self.walker.probes.records(), &value, &first.kind) else {
                return self.walker.source(site);
            };
            selected.projections.extend(rest);
            value = selected;
        }
        out_of_budget("callback projection dependency exceeded 128 levels")
    }
    fn emit(&mut self, site: Site, request: &Ty) -> Result<Node, EditError> {
        if maybe_requests::payload(request).is_some() {
            return self.maybe_request(site, request);
        }
        self.nodes += 1;
        self.walker.body_nodes += 1;
        if self.walker.body_nodes > 128 {
            return out_of_budget("callback body compilation exceeded 128 nodes");
        }
        // The request keeps `Site::whole` where a name leads to another site.
        let whole = site.whole;
        let mut site = self.walker.resolve_local(site)?;
        site.whole = whole;
        let forward = format!("{}Forward{}", self.prefix, self.nodes);
        let unravel = format!("{}Unravel{}", self.prefix, self.nodes);
        let (value, depends) = self.forward(&site, &forward)?;
        site.ty = Some(value.clone());
        let node_value = value.clone();
        let fitting = format!("fits request ({forward} value)");
        let body = self.node_body(&site, request, value, depends, whole, &forward, &unravel);
        let body = if self.walker.locating.is_some() {
            // Every value of a node fits its request here, so only an open
            // request stops the node. A node that snags, or that has no
            // unravel, asks nothing of the input.
            let open = self.is_open(request, &node_value);
            let opaque =
                node_value.is_opaque() && request == &constructor_rules::sensitivity_of(&node_value);
            if !depends && !opaque {
                self.walker.stop_reading(&site, "is captured by a callback")?;
            }
            let keep = self.keep("True");
            match body {
                Ok(body) => format!(
                    "if {open} then {keep} else\n{}",
                    indent(&format!(
                        "let\n{}in case twineAnswered of\n  Nothing -> {keep}\n  _ -> twineAnswered\n",
                        indent(&format!("twineAnswered =\n{}", indent(&body)))
                    ))
                ),
                Err(EditError::Unsupported(reason)) => {
                    self.walker.stop_part(unsupported(&reason))?;
                    keep
                }
                Err(error) => return Err(error),
            }
        } else {
            // Match the source walker's no-op semantics while retaining a guard
            // for siblings that may subsequently change this same input.
            format!(
                "if fits request ({forward} {}) then {} else\n{}",
                self.current_value(),
                self.keep(&fitting),
                indent(&body?)
            )
        };
        self.declarations.push_str(&format!(
            "{unravel} :: {} -> {} -> {} -> {}\n{unravel} input current request =\n{}",
            self.input.source(),
            self.carried().source(),
            request.source(),
            optional(self.returned()).source(),
            indent(&body)
        ));
        Ok(Node {
            value: node_value,
            forward,
            unravel,
            depends,
        })
    }
    /// The expression that unravels a request of the type `request` through the
    /// node `site`. `Compiler::emit` puts the test that stops at the node
    /// before it. `value` is the type of the
    /// node, and `depends` is true if the node reads the input.
    #[allow(clippy::too_many_arguments)]
    fn node_body(
        &mut self,
        site: &Site,
        request: &Ty,
        value: Ty,
        depends: bool,
        whole: Whole,
        forward: &str,
        unravel: &str,
    ) -> Result<String, EditError> {
        let fitting = format!("fits request ({forward} value)");
        // Every value fits the request for a function or an `IO` action, so
        // no request goes on to what the value reads.
        let opaque = value.is_opaque() && request == &constructor_rules::sensitivity_of(&value);
        Ok(if !depends || opaque {
            format!(
                "if fits request ({forward} input) then {} else Nothing",
                self.keep(&fitting)
            )
        } else if site.projections.is_empty()
            && site.module.is_empty()
            && matches!(&site.expr.node, CExpr::Var(Ref::TopLevel(name)) if name == &self.symbol)
        {
            self.returned_input(&value, request, forward, whole)?
        } else if !site.projections.is_empty() || self.multi_root(site).is_some() {
            self.projected_input(site, request, forward)?
        } else {
            match &site.expr.node {
                CExpr::TypeApp(..) => {
                    let mut head = site.clone().without_type_arguments();
                    head.ty = Some(value);
                    let node = self.emit(head, request)?;
                    format!("{} input current request", node.unravel)
                }
                CExpr::Annotated(_, child) => {
                    let mut child = site.child(child);
                    child.ty = Some(value);
                    let node = self.emit(child, request)?;
                    format!("{} input current request", node.unravel)
                }
                CExpr::Let(bindings, body) => {
                    let body = self.walker.let_site(site, bindings, body)?;
                    let node = self.emit(body, request)?;
                    format!("{} input current request", node.unravel)
                }
                CExpr::If(condition, yes, no) => {
                    let mut condition = site.child(condition);
                    condition.ty = Some(Ty::Named("Bool".into(), vec![]));
                    let name = format!("{unravel}Condition");
                    self.forward(&condition, &name)?;
                    let mut yes = site.child(yes);
                    yes.ty = site.ty.clone();
                    let yes = self.emit(yes, request)?;
                    let mut no = site.child(no);
                    no.ty = site.ty.clone();
                    let no = self.emit(no, request)?;
                    format!(
                        "if {name} {} then\n{}else\n{}",
                        self.current_value(),
                        indent(&self.pass(
                            &format!("{} input current request", yes.unravel),
                            &format!("{name} value && {fitting}")
                        )),
                        indent(&self.pass(
                            &format!("{} input current request", no.unravel),
                            &format!("not ({name} value) && {fitting}")
                        ))
                    )
                }
                CExpr::Case(scrutinee, arms) => {
                    self.case_body(site, scrutinee, arms, request, forward)?
                }
                CExpr::FieldAccess(base, name) => {
                    let projected = site
                        .child(base)
                        .projected(ProjectionKind::Field(name.clone()), site.ty.clone());
                    let child = self.emit(projected, request)?;
                    format!("{} input current request", child.unravel)
                }
                CExpr::Tuple(_) => {
                    let (children, rule, input) =
                        self.walker.default_product_rule(site, request)?;
                    self.unravel_apply(&rule, children, input, forward, None)?
                }
                CExpr::Record(_, _) | CExpr::RecordUpdate(_, _) => {
                    let (constructor, fields) = self.walker.record_fields(site)?;
                    self.constructed(site, &constructor, fields, request, forward)?
                }
                CExpr::List(_) => {
                    let fields = site.list_fields().ok_or_else(|| {
                        EditError::Unsupported("empty generated list has no editable fields".into())
                    })?;
                    self.constructed(
                        site,
                        &GlobalName {
                            module: vec!["Prelude".into()],
                            name: ":".into(),
                        },
                        fields.into(),
                        request,
                        forward,
                    )?
                }
                CExpr::Negate(child) => {
                    let expr = Arc::new(Spanned::new(
                        site.expr.span,
                        CExpr::App(
                            Arc::new(Spanned::new(
                                site.expr.span,
                                CExpr::Var(Ref::Builtin("negate".into())),
                            )),
                            child.clone(),
                        ),
                    ));
                    self.application(
                        &Site {
                            expr,
                            ..site.clone()
                        },
                        request,
                        forward,
                    )?
                }
                CExpr::App(_, _) | CExpr::BinOp(_, _, _) => {
                    self.application(site, request, forward)?
                }
                _ => return unsupported("no generated body reverse route for this expression"),
            }
        })
    }
    /// The expression that is true if `request`, of the type `ty`, is the open
    /// request of its type (`Walker::open_request`).
    /// `value` is the type of the value that the request is for.
    fn is_open(&mut self, ty: &Ty, value: &Ty) -> String {
        let Some(open) = self.walker.open_request(ty, Some(value)) else {
            return "False".into();
        };
        let name = format!("{}Open{}", self.prefix, self.declarations.len());
        self.declarations.push_str(&format!(
            "{name} :: {} -> Bool\n{name} request = case request of\n  {open} -> True\n  _ -> False\n",
            ty.source()
        ));
        format!("{name} request")
    }
    fn application(
        &mut self,
        site: &Site,
        request: &Ty,
        forward: &str,
    ) -> Result<String, EditError> {
        let (fun, args) = self.walker.application_parts(site, &self.metadata())?;
        let call =
            self.walker
                .checked_call(site, fun, args, request, "undefined", &self.metadata())?;
        let Some(definition) = &call.definition else {
            let typed_site = Site {
                ty: Some(call.output),
                ..site.clone()
            };
            return self.constructed(&typed_site, &call.name, call.args, request, forward);
        };
        if call.has_companions()
            || !call.bodies.is_empty()
            || self
                .walker
                .callback_factories
                .iter()
                .any(|p| p.function == call.name)
        {
            return self.higher_order(site, call, request, forward);
        }
        if call.rules.is_empty() {
            if definition.params.len() != call.args.len() {
                return unsupported(
                    "generated callback partial application needs a concrete source body",
                );
            }
            let scope = self.walker.scopes.len();
            self.walker
                .scopes
                .push(self.walker.scopes[call.fun.scope].clone());
            for (pattern, arg) in definition.params.iter().zip(call.args) {
                self.walker
                    .bind_pattern(pattern, arg, scope, &call.name.module, true)?;
            }
            let body = Site {
                recipe: None,
                candidate_source: false,
                via: None,
                input: None,
                synthetic: true,
                projections: vec![],
                module: call.name.module,
                expr: Arc::new(definition.body.clone()),
                scope,
                locked: true,
                fixed: false,
                whole: site.whole,
                ty: Some(call.output),
            };
            let child = self.emit(body, request)?;
            return Ok(self.pass(
                &format!("{} input current request", child.unravel),
                &format!("fits request ({forward} value)"),
            ));
        }
        // A call whose unravels do not take the type of the request converts
        // the request once, as a call in source does (`conversions.rs`).
        let mut call = call;
        let (selected, input_requests, conversion) = match call.try_select()? {
            Some((selected, input_requests)) => (selected, input_requests, None),
            None => match call.convert()? {
                Some(converted) => (converted.rule, converted.input.clone(), Some(converted)),
                None if self.walker.names_plain_value(request, &call.output) => {
                    let asked = optional(request.clone());
                    return self.asked_again(site, &asked, "Just (Just request)", forward);
                }
                None => {
                    let (selected, input_requests) = call.select()?;
                    (selected, input_requests, None)
                }
            },
        };
        let mut selected_rule = call.rules[selected].clone();
        selected_rule.ty = Some(candidates::written_rule_type(
            call.args.iter().map(|arg| arg.ty.clone().unwrap()),
            conversion.as_ref().map_or(request, |converted| &converted.request),
            input_requests.clone(),
            call.shape().1,
        ));
        self.walker.pin_source_dependencies(selected_rule)?;
        let rule = call.with_feeds(&self.walker.source(&call.rules[selected])?);
        let converter = conversion.map(|converted| {
            self.converter(converted.conversion, request, &converted.request, forward)
        });
        let passed = match converter {
            None => call.passes_request(selected, site.whole),
            Some(_) => vec![],
        };
        for (i, arg) in call.args.iter_mut().enumerate() {
            arg.whole = passed.get(i).copied().unwrap_or(Whole::No);
        }
        self.unravel_apply(&rule, call.args, input_requests, forward, converter)
    }
    /// Declare the function that converts a request of the type `request` to
    /// `Maybe` of one of the type `converted` with the method of
    /// `conversion`, and return its name. `forward` is the name of the
    /// function that gives the value of the node.
    ///
    /// The signature of the function states both types, because neither the
    /// method nor the unravel that takes its result has to determine the
    /// second: `toSensitivity` of a `Maybe Float` is a `Sensitivity b` for
    /// each `b` with an instance, and `🧶fromIntegral` takes a `Sensitivity
    /// b` for each `b`.
    fn converter(
        &mut self,
        conversion: knot_checker::annotation::unravel::Conversion,
        request: &Ty,
        converted: &Ty,
        forward: &str,
    ) -> String {
        let name = format!("{forward}Convert");
        self.declarations.push_str(&format!(
            "{name} :: {} -> {}\n{name} request = Prelude.{} request\n",
            request.source(),
            optional(converted.clone()).source(),
            conversion.method()
        ));
        name
    }
    /// The expression for the node `site` that converts its request with
    /// `conversion`, an expression over `request` that gives `Maybe` of a
    /// request of the type `asked`, and sends the result to the same node.
    /// `forward` is the name of the function that gives the value of the
    /// node.
    pub(super) fn asked_again(
        &mut self,
        site: &Site,
        asked: &Ty,
        conversion: &str,
        forward: &str,
    ) -> Result<String, EditError> {
        let child = self.emit(site.clone(), asked)?;
        Ok(format!(
            "do\n  converted <- {conversion}\n  (candidate, guard) <- {} input current converted\n  pure (candidate, \\value -> guard value && fits request ({forward} value))",
            child.unravel
        ))
    }
    /// The expression for a node that is the input itself, whose type is
    /// `value`: it answers `request` with the input.
    fn returned_input(
        &mut self,
        value: &Ty,
        request: &Ty,
        forward: &str,
        whole: Whole,
    ) -> Result<String, EditError> {
        if self.answer == Answer::Request {
            return self.requested_input(&[], value, value, request, forward, "input", whole);
        }
        let selector = self.walker.candidate_policy(value, request)?;
        self.walker.pin_typed_policy_expression(
            &selector,
            &candidates::policy_type(value, request, value.clone()),
        )?;
        Ok(format!("if fits request current then Just (current, \\value -> fits request value) else\n  do\n    candidate <- ({selector}) input request\n    pure (candidate, \\value -> fits request value)"))
    }
    /// The expression for a node that calls the unravel `rule` with the nodes
    /// `args` as its inputs. `input_requests` is the type of the requests that
    /// the unravel returns. `converter` is the function that converts the
    /// request of the node for the unravel (`Compiler::converter`), or `None`
    /// where the unravel takes the request as it is.
    fn unravel_apply(
        &mut self,
        rule: &str,
        args: Vec<Site>,
        input_requests: Ty,
        forward: &str,
        converter: Option<String>,
    ) -> Result<String, EditError> {
        let types = if args.len() == 1 {
            vec![input_requests]
        } else {
            let Ty::Tuple(types) = input_requests else {
                return Err(EditError::Internal("body rule input tuple".into()));
            };
            types
        };
        if types.len() != args.len() {
            return Err(EditError::Internal("body rule input arity".into()));
        }
        let mut children = Vec::new();
        for (arg, ty) in args.into_iter().zip(types) {
            children.push(self.emit(arg, &ty)?);
        }
        let states = children
            .iter()
            .map(|child| {
                let original = format!("{} {}", child.forward, self.current_value());
                let value = format!("({original})");
                let pin = |pinned| self.walker.pin(Some(&child.value), &value, pinned);
                let pin = match child.depends {
                    true => self.input_pin(&child.forward, pin(true), pin(false)),
                    false => pin(true),
                };
                records::feed(&original, &pin)
            })
            .collect::<Vec<_>>();
        let requests = (0..children.len())
            .map(|i| format!("part{i}"))
            .collect::<Vec<_>>();
        // Generated code cannot replace the callback's shared body, so a
        // rule's Splice is a failure here, as Snag is. A conversion that
        // answers `Nothing` is a failure too.
        let (converted, asked) = match converter {
            Some(converter) => (format!("  converted <- {converter} request\n"), "converted"),
            None => (String::new(), "request"),
        };
        let mut body = format!(
            "do\n{converted}  {} <- unravelledToMaybe ((\n{}  ) {} {asked})\n",
            group(&requests),
            indent(&indent(rule)),
            group(&states)
        );
        for (i, child) in children.iter().enumerate() {
            let previous = if i == 0 {
                "current".into()
            } else {
                format!("candidate{}", i - 1)
            };
            let call = format!("{} input {previous} part{i}", child.unravel);
            body.push_str(&format!("  (candidate{i}, guard{i}) <- {call}\n"));
        }
        let last = children.len() - 1;
        let guards = (0..children.len())
            .map(|i| format!("guard{i} value"))
            .collect::<Vec<_>>()
            .join(" && ");
        body.push_str(&format!(
            "  pure (candidate{last}, \\value -> {guards} && fits request ({forward} value))"
        ));
        Ok(body)
    }
}
