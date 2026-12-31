//! The companion of a callback of several arguments. Its helpers take one
//! input that holds the arguments, their pins and, for a companion that
//! answers `Value`, which arguments a request reached. The companion returns
//! one request for each argument: `Sensitivity a` or `Maybe a` (`Answer`).
use super::*;

pub(super) struct Inputs {
    pub types: Vec<Ty>,
    pub symbols: Vec<String>,
}
pub(super) fn tuple_field(value: &str, arity: usize, index: usize) -> String {
    let names = (0..arity)
        .map(|i| format!("twinePart{i}"))
        .collect::<Vec<_>>();
    format!("(let {} = {value} in {})", group(&names), names[index])
}
impl Walker<'_> {
    pub(super) fn compile_multi_body(
        &mut self,
        callback: &Site,
        output_request: &Ty,
        ambient: &str,
        answer: Answer,
    ) -> Result<GeneratedBody, EditError> {
        let forward = callback.ty.as_ref().unwrap().clone();
        let (types, _) = callback_shape(&forward)?;
        let count = types.len();
        if answer == Answer::Request && !matches!(count, 2 | 3) {
            return unsupported(
                "a companion returns Sensitivity requests for a callback of at most three arguments",
            );
        }
        if answer == Answer::Request {
            self.takes_requests(&types)?;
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
        let symbols = (0..count)
            .map(|i| format!("{prefix}Input{i}Root"))
            .collect::<Vec<_>>();
        // The arguments, which arguments are pinned as a whole, and which
        // arguments a request reached.
        let input = Ty::Tuple(vec![
            Ty::Tuple(types.clone()),
            Ty::Tuple(vec![Ty::Named("Bool".into(), vec![]); count]),
            Ty::Tuple(vec![Ty::Named("Bool".into(), vec![]); count]),
        ]);
        let callback = self.fix_captures(callback.clone())?;
        let span = callback.expr.span;
        let mut bindings = BTreeMap::from([("bodyCallback".into(), callback.clone())]);
        let mut application = Spanned::new(span, CExpr::Var(Ref::Local("bodyCallback".into())));
        for (i, ty) in types.iter().enumerate() {
            let name = format!("bodyArgument{i}");
            bindings.insert(
                name.clone(),
                Site {
                    expr: Arc::new(Spanned::new(span, CExpr::Var(Ref::TopLevel(symbols[i].clone())))),
                    module: vec![],
                    scope: 0,
                    ty: Some(ty.clone()),
                    fixed: false,
                    synthetic: true,
                    ..callback.clone()
                },
            );
            application = Spanned::new(
                span,
                CExpr::App(
                    Arc::new(application),
                    Arc::new(Spanned::new(span, CExpr::Var(Ref::Local(name)))),
                ),
            );
        }
        let scope = self.scopes.len();
        self.scopes.push(bindings);
        let application = Site {
            expr: Arc::new(application),
            scope,
            fixed: false,
            synthetic: true,
            ty: Some(callback_shape(&forward)?.1),
            ..callback
        };
        let mut compiler = Compiler {
            walker: self,
            answer,
            input,
            ambient: ambient.into(),
            prefix,
            symbol,
            declarations: String::new(),
            nodes: 0,
            multi: Some(Inputs {
                types: types.clone(),
                symbols,
            }),
            dependencies: BTreeMap::new(),
            landings: Vec::new(),
            closing: false,
            grows: false,
        };
        let root = compiler.emit(application, output_request)?;
        // The solve stays in Maybe; the factory lifts it into a rule's answer.
        let outer = format!("{}Factory", compiler.prefix);
        let factory = format!("{outer}Solve");
        let feeds = (0..count).map(|i| format!("feed{i}")).collect::<Vec<_>>();
        let values = feeds
            .iter()
            .map(|feed| format!("{feed}.value"))
            .collect::<Vec<_>>();
        // `Feed.pinned` has no value for a type with no `Sensitivity`
        // instance (`Walker::pin`).
        let pinnable = types
            .iter()
            .map(|ty| compiler.walker.sensitivity_problem(ty).is_none())
            .collect::<Vec<_>>();
        let pins = feeds
            .iter()
            .zip(&pinnable)
            .map(|(feed, pinnable)| match pinnable {
                true => format!("Prelude.isExact {feed}.pinned"),
                false => "False".into(),
            })
            .collect::<Vec<_>>();
        let requests = (0..count)
            .map(|i| format!("request{i}"))
            .collect::<Vec<_>>();
        let candidates = (0..count)
            .map(|i| format!("candidate{i}"))
            .collect::<Vec<_>>();
        let wanted = (0..count).map(|i| format!("wanted{i}")).collect::<Vec<_>>();
        let mut bindings = format!(
            "let ({}, _, {}) = candidate\n",
            group(&candidates),
            group(&wanted)
        );
        for i in 0..count {
            bindings.push_str(&format!(
                "    request{i} = if wanted{i} then Just candidate{i} else Nothing\n"
            ));
        }
        // Return `Snag` for a request that a pinned argument does not fit. The
        // engine does not check these pins: the unravel that calls this one
        // can pin an argument that is not an input of its own, such as a
        // constant. Call `fits` first: `isExact` evaluates every part of a
        // pinned value, which can be infinite.
        let checks = (0..count)
            .filter(|&i| pinnable[i])
            .map(|i| format!("(fits request{i} {} || not ({}))", values[i], pins[i]))
            .chain(["True".into()])
            .collect::<Vec<_>>()
            .join(" && ");
        let feed_types = Ty::Tuple(types.iter().map(Ty::feed).collect()).source();
        let original = format!(
            "let input = ({}, {}, {})\n",
            group(&values),
            group(&pins),
            group(&vec!["False".into(); count])
        );
        let locating = compiler.walker.locating.is_some();
        let (request_types, solve) = match answer {
            // A contract that takes `Maybe a` can name only the whole input.
            Answer::Value if locating => {
                let open = compiler.is_open(output_request, &root.value);
                let whole = values.iter().map(|v| format!("Just ({v})")).collect::<Vec<_>>();
                (
                    Ty::Tuple(types.iter().cloned().map(optional).collect()),
                    format!(
                        "  if {open} then Just {} else Just {}\n",
                        group(&vec!["Nothing".into(); count]),
                        group(&whole)
                    ),
                )
            }
            Answer::Value => (
                Ty::Tuple(types.iter().cloned().map(optional).collect()),
                format!(
                    "  {original}  in do\n    (candidate, guard) <- {} input input request\n{}    if guard candidate && fits request (actual {}) && {checks}\n    then Just {} else Nothing\n",
                    root.unravel,
                    indent(&indent(&bindings)),
                    candidates.join(" "),
                    group(&requests)
                ),
            ),
            Answer::Request => {
                let requested = compiler.walker.sensitivity_requests();
                // `takes_requests` refused each type that has no open request.
                let open = types
                    .iter()
                    .map(|ty| (requested.open)(ty))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| EditError::Internal("open request of a callback input".into()))?;
                let combine = compiler.combined()?;
                let tuple = Ty::Tuple(types.clone());
                let candidate = compiler.materialize_requests(&tuple, "wanted", &group(&values))?;
                // The request for the tuple of the arguments holds the
                // request for each, or is `Any`, which names none.
                let parts = knot_canonical::derived::tuple_parts_name(count);
                let unnamed = knot_canonical::derived::tuple_name(
                    count,
                    knot_canonical::derived::WILDCARD,
                );
                let answered =
                    Ty::Tuple(types.iter().map(constructor_rules::sensitivity_of).collect());
                if locating {
                    let solve = format!(
                        "  {original}  in do\n    (asked, _) <- {} input {} request\n    wanted <- {combine} {} asked\n    pure (case wanted of\n      {parts} {} -> {}\n      _ -> {})\n",
                        root.unravel,
                        Compiler::nothing_asked(&unnamed),
                        group(&values),
                        requests.join(" "),
                        group(&requests),
                        group(&open),
                    );
                    (answered, solve)
                } else {
                    (
                        answered,
                        format!(
                            "  {original}  in do\n    (asked, guard) <- {} input {} request\n    wanted <- {combine} {} asked\n    {} <- {candidate}\n    let {} = case wanted of\n          {parts} {} -> {}\n          _ -> {}\n    if guard ({}, {}, {}) && fits request (actual {}) && {checks}\n    then Just {} else Nothing\n",
                            root.unravel,
                            Compiler::nothing_asked(&unnamed),
                            group(&values),
                            group(&candidates),
                            group(&requests),
                            requests.join(" "),
                            group(&requests),
                            group(&open),
                            group(&candidates),
                            group(&pins),
                            group(&vec!["False".into(); count]),
                            candidates.join(" "),
                            group(&requests)
                        ),
                    )
                }
            }
        };
        let request_types = request_types.source();
        compiler.declarations.push_str(&format!(
            "{outer} :: ({}) -> {feed_types} -> {} -> Unravelled {request_types}\n{outer} actual feeds request = orSnag ({factory} actual feeds request)\n",
            forward.source(),
            output_request.source(),
        ));
        compiler.declarations.push_str(&format!(
            "{factory} :: ({}) -> {feed_types} -> {} -> Maybe {request_types}\n{factory} actual {} request =\n{solve}",
            forward.source(),
            output_request.source(),
            group(&feeds),
        ));
        compiler.walker.probes.declarations = ambient.into();
        compiler.walker.probes.check(&compiler.declarations)?;
        Ok(GeneratedBody {
            factory: outer,
            declarations: compiler.declarations,
        })
    }
}
impl Compiler<'_, '_> {
    /// The expression for the value of the input that the forward helpers
    /// of a node take. A companion of a callback of several arguments that
    /// answers `Value` passes the candidate so far.
    pub(super) fn current_value(&self) -> &'static str {
        if self.multi.is_some() && self.answer == Answer::Value {
            "current"
        } else {
            "input"
        }
    }

    /// The expression for the input of the forward helpers that holds
    /// `value`, an expression for a value of the type that `requested`
    /// gives. For a callback of several arguments it is the tuple of
    /// `value`, the pins and the flags of `input`.
    pub(super) fn candidate_of(&self, value: &str) -> String {
        if self.multi.is_none() {
            return value.into();
        }
        format!(
            "({value}, {}, {})",
            tuple_field("input", 3, 1),
            tuple_field("input", 3, 2)
        )
    }

    pub(super) fn bind_multi_roots(&self, source: &str) -> String {
        let Some(inputs) = &self.multi else {
            return source.into();
        };
        let bindings = inputs
            .symbols
            .iter()
            .enumerate()
            .map(|(i, name)| {
                format!(
                    "{name} = {}\n",
                    tuple_field(&tuple_field(&self.symbol, 3, 0), inputs.types.len(), i)
                )
            })
            .collect::<String>();
        format!("let\n{}in\n{}", indent(&bindings), indent(source))
    }
    pub(super) fn multi_root(&self, site: &Site) -> Option<usize> {
        if !site.module.is_empty() {
            return None;
        }
        let CExpr::Var(Ref::TopLevel(name)) = &site.expr.node else {
            return None;
        };
        self.multi
            .as_ref()?
            .symbols
            .iter()
            .position(|symbol| symbol == name)
    }
    /// The pin of the value that the forward helper `forward` computes from
    /// the input: `pinned` where every argument that the value reads is
    /// pinned as a whole, and `free` elsewhere. The one argument of a callback
    /// of one argument has no pin.
    pub(super) fn input_pin(&self, forward: &str, pinned: String, free: String) -> String {
        let Some(inputs) = &self.multi else {
            return free;
        };
        let checks = self.dependencies[forward]
            .iter()
            .map(|&i| tuple_field(&tuple_field("input", 3, 1), inputs.types.len(), i))
            .collect::<Vec<_>>();
        match checks.is_empty() {
            true => pinned,
            false => format!("(if {} then {pinned} else {free})", checks.join(" && ")),
        }
    }
    pub(super) fn mark_multi_request(&self, root: Option<usize>, candidate: &str) -> String {
        let Some(root) = root else {
            return candidate.into();
        };
        let count = self.multi.as_ref().unwrap().types.len();
        let flags = (0..count)
            .map(|i| {
                if i == root {
                    "True".into()
                } else {
                    tuple_field(&tuple_field(candidate, 3, 2), count, i)
                }
            })
            .collect::<Vec<_>>();
        format!(
            "({}, {}, {})",
            tuple_field(candidate, 3, 0),
            tuple_field(candidate, 3, 1),
            group(&flags)
        )
    }
}
