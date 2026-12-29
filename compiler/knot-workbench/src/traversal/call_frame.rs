//! Shared checked application metadata for source routing and body compilation.
use super::*;
use knot_checker::{program::TypedProgram, solve::SchemeKey, ty::Scheme, var::TypeVarId};

/// Revision-owned type/rule metadata, with no runtime handles or source sites.
/// Retained in the bounded checked-query cache, never executed as helper code.
pub(super) struct CallPlan {
    pub checked: Arc<TypedProgram>,
    pub arguments: Vec<Ty>,
    pub output: Ty,
    inputs: Vec<TypeVarId>,
    output_id: TypeVarId,
    selected: std::sync::OnceLock<(usize, Ty)>,
    /// The answer of `convert`, once it has searched.
    converted: std::sync::OnceLock<Option<conversions::ConvertedCall>>,
    /// Whether the selected rule takes plain values, not feeds.
    plain: std::sync::atomic::AtomicBool,
}
impl CallPlan {
    pub(super) fn new(checked: Arc<TypedProgram>, arity: usize) -> Result<Self, EditError> {
        let frame = checked
            .schemes
            .get(&SchemeKey::TopLevel("frame".into()))
            .ok_or_else(|| EditError::Internal("missing call frame".into()))?
            .ty;
        let mut sub = checked.substitution.clone();
        let Some(knot_checker::ty::Structure::Tuple(frame)) = sub.head_normal(frame) else {
            return Err(EditError::Internal("frame type".into()));
        };
        let inputs = if arity == 1 {
            vec![frame[1]]
        } else if let Some(knot_checker::ty::Structure::Tuple(inputs)) = sub.head_normal(frame[1]) {
            inputs
        } else {
            return Err(EditError::Internal("argument types".into()));
        };
        if inputs.len() != arity {
            return Err(EditError::Internal("call frame arity".into()));
        }
        let arguments = inputs
            .iter()
            .map(|ty| Ty::read(&mut sub, *ty))
            .collect::<Result<_, _>>()?;
        let output = Ty::read(&mut sub, frame[0])?;
        Ok(Self {
            checked,
            arguments,
            output,
            inputs,
            output_id: frame[0],
            selected: Default::default(),
            converted: Default::default(),
            plain: Default::default(),
        })
    }
}

pub(super) struct CheckedCall {
    pub fun: Site,
    pub args: Vec<Site>,
    pub actuals: Vec<String>,
    pub declarations: String,
    pub name: GlobalName,
    pub definition: Option<CFnDef>,
    pub rules: Vec<Site>,
    pub bodies: Vec<CallbackBody>,
    pub output: Ty,
    plan: Arc<CallPlan>,
}
impl CheckedCall {
    pub fn has_companions(&self) -> bool {
        (0..self.rules.len()).any(|i| {
            knot_checker::annotation::unravel::has_companion_prefix(
                &self.plan.checked.substitution,
                &self.plan.checked.records,
                &self.plan.scheme(&format!("rule{i}")),
            )
        })
    }

    pub fn select(&self) -> Result<(usize, Ty), EditError> {
        self.plan.select(self.rules.len())
    }
    /// The error of a call for which `try_select` and `convert` found no
    /// unravel. See `CallPlan::unselected`.
    pub fn unselected(&self) -> EditError {
        self.plan.unselected(self.rules.len())
    }
    /// The rule that takes the call's request as it is: its index and the
    /// type of its input requests. `None` when no rule takes the request.
    pub fn try_select(&self) -> Result<Option<(usize, Ty)>, EditError> {
        self.plan.try_select(self.rules.len())
    }
    /// The rule that takes the call's request after one declared conversion.
    /// See `CallPlan::convert`.
    pub fn convert(&self) -> Result<Option<conversions::ConvertedCall>, EditError> {
        self.plan.convert(self.rules.len())
    }
    /// The number of inputs, and whether the selected rule takes plain values.
    pub fn shape(&self) -> (usize, bool) {
        (
            self.plan.inputs.len(),
            self.plan.plain.load(std::sync::atomic::Ordering::Relaxed),
        )
    }
    /// `Site::whole` of each input of the call for the requests that the rule
    /// at `rule` returns, where `whole` is that of the call. See
    /// `CallPlan::passes_request`.
    pub fn passes_request(&self, rule: usize, whole: Whole) -> Vec<Whole> {
        match whole {
            Whole::No => vec![],
            whole => self.plan.passes_request(rule, whole),
        }
    }
    /// The selected rule's source, made to take feeds. See `feeds_rule`.
    pub fn with_feeds(&self, rule: &str) -> String {
        self.plan.with_feeds(rule)
    }
}

/// The engine hands every rule one feed per input. A rule that takes plain
/// values (always so with one input) is wrapped to be called the same way.
pub(super) fn feeds_rule(rule: &str, arity: usize, plain: bool) -> String {
    if !plain {
        return rule.to_owned();
    }
    let feeds = (0..arity).map(|i| format!("feed{i}")).collect::<Vec<_>>();
    let values = feeds
        .iter()
        .map(|f| format!("{f}.value"))
        .collect::<Vec<_>>();
    format!(
        "(\\{} request -> (\n{}\n) {} request)",
        group(&feeds),
        indent(rule),
        group(&values)
    )
}
impl CallPlan {
    fn scheme(&self, name: &str) -> Scheme {
        self.checked
            .schemes
            .get(&SchemeKey::TopLevel(name.into()))
            .unwrap()
            .clone()
    }
    /// Read the type of the rule at `rule` for the inputs that receive the
    /// request of the call. An unravel whose request has a type variable for
    /// its type cannot make a value of that type, so it returns the request
    /// itself wherever its result has the variable:
    ///
    /// | Unravel | Input that receives the request |
    /// | --- | --- |
    /// | `🧶id :: a -> s -> Unravelled s` | the argument |
    /// | `🧶fst :: (a, b) -> s -> Unravelled (s, Sensitivity b)` | element 0 of the argument |
    /// | `🧶const`, of the same type | argument 0 |
    ///
    /// Returns `whole`, or the elements that have it, for such an input and
    /// `Whole::No` for any other.
    fn passes_request(&self, rule: usize, whole: Whole) -> Vec<Whole> {
        use knot_checker::ty::Structure;
        let mut sub = self.checked.substitution.clone();
        let mut request = None;
        let mut ty = self.scheme(&format!("rule{rule}")).ty;
        while let Some(Structure::Fn(parameter, rest)) = sub.head_normal(ty) {
            request = Some(parameter);
            ty = rest;
        }
        let (Some(request), Some(Structure::App(_, answered))) = (request, sub.head_normal(ty))
        else {
            return vec![];
        };
        if sub.head_normal(request).is_some() {
            return vec![];
        }
        let [answered] = answered.as_slice() else {
            return vec![];
        };
        let request = sub.find(request);
        let parts = match sub.head_normal(*answered) {
            Some(Structure::Tuple(parts)) => parts,
            _ => vec![],
        };
        let mut passed = |id| match sub.find(id) == request {
            true => whole,
            false => Whole::No,
        };
        if self.inputs.len() > 1 {
            return parts.into_iter().map(passed).collect();
        }
        if parts.is_empty() {
            return vec![passed(*answered)];
        }
        vec![Whole::elements(parts.into_iter().map(|part| passed(part) == Whole::Yes))]
    }
    pub(super) fn select(&self, rule_count: usize) -> Result<(usize, Ty), EditError> {
        match self.try_select(rule_count)? {
            Some(selected) => Ok(selected),
            None => Err(self.unselected(rule_count)),
        }
    }
    /// The error of a call none of whose unravels takes the request, as it
    /// is or after one declared conversion. Where an unravel takes a request
    /// of a closed type that a `FromSensitivity` or `ToSensitivity` instance
    /// would convert the request to, the message names that instance.
    ///
    /// | Request of the call | Request that the unravel takes | Instance |
    /// | --- | --- | --- |
    /// | `Sensitivity output` | `taken` | `FromSensitivity taken output` |
    /// | `request` | `Sensitivity output` | `ToSensitivity request output` |
    ///
    /// The message names the instance that the program lacks: where an
    /// instance of the Prelude matches the two types and its context does
    /// not resolve, that is the first constraint of the context with no
    /// instance (`knot_checker::annotation::unravel::missing_conversion`).
    pub(super) fn unselected(&self, rule_count: usize) -> EditError {
        use knot_checker::annotation::unravel::{missing_conversion, Conversion};
        let mut sub = self.checked.substitution.clone();
        let asked = self.scheme("request").ty;
        let Ok(request) = Ty::read(&mut sub, asked) else {
            return EditError::Unsupported("no compatible unravel annotation".into());
        };
        let structural = constructor_rules::sensitivity_of(&self.output);
        let mut instances = Vec::new();
        for i in 0..rule_count {
            // The request is the last parameter of an unravel.
            let mut parameters = Vec::new();
            let mut ty = self.scheme(&format!("rule{i}")).ty;
            while let Some(knot_checker::ty::Structure::Fn(parameter, rest)) = sub.head_normal(ty) {
                parameters.push(parameter);
                ty = rest;
            }
            let Some(&taken_id) = parameters.last() else {
                continue;
            };
            let Ok(taken) = Ty::read(&mut sub, taken_id) else {
                continue;
            };
            let (conversion, from) = if request == structural {
                (Conversion::FromSensitivity, taken_id)
            } else if taken == structural {
                (Conversion::ToSensitivity, asked)
            } else {
                continue;
            };
            let Some(instance) = missing_conversion(
                &mut sub.clone(),
                &self.checked.instances_table,
                conversion,
                from,
                self.output_id,
            ) else {
                continue;
            };
            if !instances.contains(&instance) {
                instances.push(instance);
            }
        }
        if instances.is_empty() {
            return EditError::Unsupported("no compatible unravel annotation".into());
        }
        EditError::Unsupported(format!(
            "no unravel of this call takes a request of the type {}: the call needs an instance {}",
            request.display(),
            instances.join(" or ")
        ))
    }
    pub(super) fn try_select(&self, rule_count: usize) -> Result<Option<(usize, Ty)>, EditError> {
        if let Some(selected) = self.selected.get() {
            return Ok(Some(selected.clone()));
        }
        let rules = (0..rule_count)
            .map(|i| self.scheme(&format!("rule{i}")))
            .collect::<Vec<_>>();
        let selection = knot_checker::annotation::unravel::register_and_select(
            &self.checked.substitution,
            &self.checked.instances_table,
            &self.checked.records,
            &rules,
            &self.inputs,
            self.output_id,
            self.scheme("request").ty,
        )
        .map_err(|e| EditError::Check(format!("{e:?}")))?
        .selected;
        let Some(selected) = selection else {
            return Ok(None);
        };
        let input = Ty::read(
            &mut selected.substitution.clone(),
            selected.input_constraint,
        )?;
        let result = (selected.index, input);
        self.plain
            .store(selected.plain, std::sync::atomic::Ordering::Relaxed);
        let _ = self.selected.set(result.clone());
        Ok(Some(result))
    }
    /// The rule that takes the request after one declared conversion
    /// (`knot_checker::annotation::unravel::select_converted`), for a call
    /// where `try_select` found no rule. `None` when no conversion leads to a
    /// rule. The plan keeps the answer.
    pub(super) fn convert(
        &self,
        rule_count: usize,
    ) -> Result<Option<conversions::ConvertedCall>, EditError> {
        if let Some(converted) = self.converted.get() {
            return Ok(converted.clone());
        }
        let rules = (0..rule_count)
            .map(|i| self.scheme(&format!("rule{i}")))
            .collect::<Vec<_>>();
        let found = knot_checker::annotation::unravel::select_converted(
            &self.checked.substitution,
            &self.checked.instances_table,
            &self.checked.records,
            &rules,
            &self.inputs,
            self.output_id,
            self.scheme("request").ty,
        )
        .map_err(|e| EditError::Check(format!("{e:?}")))?;
        let converted = match found {
            Some(found) => {
                let mut sub = found.selected.substitution.clone();
                self.plain
                    .store(found.selected.plain, std::sync::atomic::Ordering::Relaxed);
                Some(conversions::ConvertedCall {
                    conversion: found.conversion,
                    request: Ty::read(&mut sub, found.request)?,
                    rule: found.selected.index,
                    input: Ty::read(&mut sub, found.selected.input_constraint)?,
                })
            }
            None => None,
        };
        let _ = self.converted.set(converted.clone());
        Ok(converted)
    }
    /// Only meaningful after a rule has been selected.
    pub(super) fn with_feeds(&self, rule: &str) -> String {
        feeds_rule(
            rule,
            self.inputs.len(),
            self.plain.load(std::sync::atomic::Ordering::Relaxed),
        )
    }
}
/// Return `source` in parentheses, laid out to continue a top-level definition.
pub(super) fn inline(source: &str) -> String {
    format!("(\n{}  )", indent(source))
}
impl Walker<'_> {
    pub(super) fn application_parts(
        &mut self,
        site: &Site,
        ambient: &str,
    ) -> Result<(Site, Vec<Site>), EditError> {
        let (mut fun, mut args) = flatten(site);
        if let CExpr::Var(Ref::Builtin(op)) = &fun.expr.node {
            if op == "|>" && args.len() == 2 {
                let right = args.pop().unwrap();
                let left = args.pop().unwrap();
                (fun, args) = flatten(&right);
                args.push(left);
            } else if op == "$" && args.len() == 2 {
                let right = args.pop().unwrap();
                let left = args.pop().unwrap();
                (fun, args) = flatten(&left);
                args.push(right);
            }
        }
        self.resolve_function(site, fun, args, ambient)
    }
    pub(super) fn checked_call(
        &mut self,
        site: &Site,
        fun: Site,
        args: Vec<Site>,
        request_type: &Ty,
        request: &str,
        prefix: &str,
    ) -> Result<CheckedCall, EditError> {
        let mut args = args
            .into_iter()
            .map(|a| self.resolve_local(a))
            .collect::<Result<Vec<_>, _>>()?;
        let (fnsource, mut helpers) = self.render_site_typed(&fun, "twineCallableType")?;
        let mut metadata_helpers = helpers.clone();
        let mut actuals = Vec::new();
        let mut provided = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let (source, declarations) =
                self.render_site_typed(arg, &format!("twineArgument{i}Type"))?;
            let known = arg.ty.as_ref().or_else(|| {
                if arg.recipe.is_none() && arg.projections.is_empty() {
                    if let CExpr::Var(reference_) = &arg.expr.node {
                        return self
                            .probes
                            .monomorphic_global(&reference(reference_, &arg.module));
                    }
                }
                None
            });
            if let Some(ty) = known {
                metadata_helpers.push_str(&format!(
                    "provided{i} :: {}\nprovided{i} = undefined\n",
                    ty.source()
                ));
                helpers.push_str(&declarations);
                helpers.push_str(&format!(
                    "provided{i} :: {}\nprovided{i} =\n{}",
                    ty.source(),
                    indent(&source)
                ));
                provided.push(format!("provided{i}"));
            } else {
                // Write an argument of unknown type inside the frame: a field
                // access on its parameter takes the record type from the call.
                metadata_helpers.push_str(&declarations);
                helpers.push_str(&declarations);
                provided.push(inline(&source));
            }
            actuals.push(source);
        }
        let params = (0..args.len()).map(|i| format!("a{i}")).collect::<Vec<_>>();
        let applied = format!("fun {}", params.join(" "));
        let output = site
            .ty
            .as_ref()
            .map(|t| format!("hold :: {} -> {}\nhold x = x\n", t.source(), t.source()))
            .unwrap_or_else(|| "hold x = x\n".into());
        let mut declarations = format!("{prefix}{helpers}{output}request :: {}\nrequest = {request}\nframe = (\\fun {} -> (hold ({applied}), {})) ({fnsource}) {}\n", request_type.source(), params.join(" "), group(&params), provided.join(" "));
        let mut metadata = format!("{prefix}{metadata_helpers}{output}request :: {}\nrequest = undefined\nframe = (\\fun {} -> (hold ({applied}), {})) ({fnsource}) {}\n", request_type.source(), params.join(" "), group(&params), provided.join(" "));
        self.probes.declarations.clear();
        let initial = self.probes.call_plan(&metadata, args.len())?;
        let (name, definition) = match &fun.expr.node {
            CExpr::Ctor(r) => (reference(r, &fun.module), None),
            CExpr::Var(r)
                if reference(r, &fun.module)
                    == GlobalName {
                        module: vec!["Prelude".into()],
                        name: ":".into(),
                    }
                    && args.len() == 2 =>
            {
                (reference(r, &fun.module), None)
            }
            CExpr::Var(r) => {
                let name = reference(r, &fun.module);
                let (name, f) = if let Some(f) = self.definition(&name) {
                    (name, f)
                } else {
                    self.method_definition(&initial.checked)?
                };
                (name, Some(f))
            }
            CExpr::Lambda(params, body) => (
                GlobalName {
                    module: fun.module.clone(),
                    name: "lambda".into(),
                },
                Some(CFnDef {
                    name: "lambda".into(),
                    signature: None,
                    params: params.clone(),
                    body: (**body).clone(),
                    annotations: vec![],
                }),
            ),
            _ => return unsupported("no callback source body"),
        };
        let rules = definition
            .iter()
            .flat_map(|f| f.annotations.iter())
            .filter(|a| a.key == "unravel")
            .map(|rule| Site {
                recipe: None,
                candidate_source: false,
                via: None,
                input: None,
                synthetic: false,
                projections: vec![],
                module: name.module.clone(),
                expr: Arc::new(rule.value.clone()),
                scope: 0,
                locked: true,
                fixed: false,
                whole: Whole::No,
                ty: None,
            })
            .collect::<Vec<_>>();
        let mut bodies = Vec::new();
        for annotation in definition
            .iter()
            .flat_map(|f| &f.annotations)
            .filter(|a| a.key == "callback_body")
        {
            let CExpr::Tuple(parts) = &annotation.value.node else {
                return unsupported("callback_body expects (argument index, contract witness)");
            };
            let [position, contract] = parts.as_slice() else {
                return unsupported("callback_body expects (argument index, contract witness)");
            };
            let CExpr::IntLit(position) = &position.node else {
                return unsupported(
                    "callback_body argument index must be a nonnegative integer literal",
                );
            };
            let argument = position.to_string().parse::<usize>().map_err(|_| {
                EditError::Unsupported("invalid callback_body argument index".into())
            })?;
            if bodies.iter().any(|p: &CallbackBody| p.argument == argument) {
                return unsupported("duplicate callback_body position");
            }
            let contract = Site {
                recipe: None,
                candidate_source: false,
                via: None,
                input: None,
                synthetic: true,
                projections: vec![],
                module: name.module.clone(),
                expr: Arc::new(contract.clone()),
                scope: 0,
                locked: true,
                fixed: true,
                whole: Whole::No,
                ty: None,
            };
            bodies.push(CallbackBody {
                function: name.clone(),
                argument,
                contract: self.source(&contract)?,
            });
        }
        // Explicit embedding registrations override source defaults at the same
        // position. The selected method's annotations, not its spelling, supply
        // defaults for dictionary methods.
        bodies.retain(|p| {
            !self
                .callback_factories
                .iter()
                .any(|f| f.function == name && f.argument == p.argument)
                && !self
                    .callback_bodies
                    .iter()
                    .any(|f| f.function == name && f.argument == p.argument)
        });
        bodies.extend(
            self.callback_bodies
                .iter()
                .filter(|p| p.function == name)
                .cloned(),
        );
        for (i, rule) in rules.iter().enumerate() {
            let rule = format!("rule{i} =\n{}", indent(&self.source(rule)?));
            declarations.push_str(&rule);
            metadata.push_str(&rule);
        }
        let plan = if rules.is_empty() {
            initial
        } else {
            self.probes.call_plan(&metadata, args.len())?
        };
        for (arg, ty) in args.iter_mut().zip(&plan.arguments) {
            arg.ty = Some(ty.clone());
        }
        Ok(CheckedCall {
            fun,
            args,
            actuals,
            declarations,
            name,
            definition,
            rules,
            bodies,
            output: plan.output.clone(),
            plan,
        })
    }
}
