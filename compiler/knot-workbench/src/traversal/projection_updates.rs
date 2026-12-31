//! Checked updates through structural projection paths, shared by source
//! traversal and generated callback bodies. Policy remains ordinary Knot code.
use super::*;

pub(super) fn compile(
    probes: &mut Probes,
    ambient: &str,
    path: &[projections::Projection],
    value: &Ty,
    leaf: &Ty,
    prefix: &str,
) -> Result<(String, String), EditError> {
    let mut compiler = Updates {
        probes,
        ambient,
        declarations: String::new(),
    };
    let name = compiler.setter(path, value, leaf, prefix, 0)?;
    Ok((name, compiler.declarations))
}
/// Compile the declarations of a function that builds the `Sensitivity`
/// request for a value of the type `value` from the `Sensitivity` request for
/// the part of it that `path` selects, whose type is `leaf`. Returns the name
/// of the function and the declarations, or `None` where a step of `path` has
/// no `Sensitivity` constructor that holds a request for the selected part.
///
/// The function takes `over`, the request for the part, the request for the
/// value so far, and the current value:
/// `Bool -> Sensitivity leaf -> Sensitivity value -> value -> Maybe (Sensitivity value)`.
/// It returns the request so far with the request for the part put in at the
/// part. It returns `Nothing` where the current value does not match a
/// pattern of `path`, and in the rows of the two tables below that say so.
///
/// At each step of `path`, the function reads the request so far for the
/// value that the step selects a part of:
///
/// | Request so far for the value | The function goes on with |
/// | --- | --- |
/// | the constructor that holds a request for each part | the request that it holds for the selected part |
/// | the open request of the type | the open request of the selected part, and the result holds the open request of every other part |
/// | any other, such as the request for another constructor | nothing: it returns `Nothing` |
///
/// At the end of `path`, the function has the request so far for the part,
/// `old`, and the request to put in, `new`:
///
/// | `old` | `over` | Result |
/// | --- | --- | --- |
/// | the open request of the type | any | `new` |
/// | any other | `True` | `new` |
/// | any other | `False` | `Nothing` |
///
/// A caller that gets `Nothing` with `over` `False` and a request with `over`
/// `True` has found a part that holds the request of an earlier node
/// (`Compiler::requested_input` in `body/lenses.rs` collects the two).
///
/// `requests` gives the constructor of the `Sensitivity` instance that holds
/// the requests for the fields of a value constructor, and the open request
/// of a type (`Walker::sensitivity_requests`). `compile_request` returns
/// `None` where a type on `path` has no open request. The caller checks the
/// declarations: they do not check where a type on `path` has no
/// `Sensitivity` instance.
pub(super) fn compile_request(
    probes: &mut Probes,
    ambient: &str,
    path: &[projections::Projection],
    value: &Ty,
    leaf: &Ty,
    prefix: &str,
    requests: &constructor_rules::SensitivityRequests<'_>,
) -> Result<Option<(String, String)>, EditError> {
    let mut compiler = Updates {
        probes,
        ambient,
        declarations: String::new(),
    };
    let name = compiler.request_setter(path, value, leaf, prefix, 0, requests)?;
    Ok(name.map(|name| (name, compiler.declarations)))
}
/// The expression of the type `Maybe (Sensitivity leaf)` that converts
/// `request`, a name bound to a request of the type `ty` for a value of the
/// type `leaf`. A `Sensitivity leaf` request converts to itself, and a
/// request of another type through its `ToSensitivity` instance for `leaf`.
/// Returns `None` where the type has no such instance. `Maybe leaf` has one
/// for every type `leaf` with a `Sensitivity` instance.
pub(super) fn as_sensitivity(
    probes: &mut Probes,
    request: &str,
    ty: &Ty,
    leaf: &Ty,
) -> Result<Option<String>, EditError> {
    if ty == &constructor_rules::sensitivity_of(leaf) {
        return Ok(Some(format!("Just {request}")));
    }
    Ok(converts(probes, ty, leaf)?.then(|| format!("Prelude.toSensitivity {request}")))
}
/// The conversion of `as_sensitivity` for a traversal that locates
/// (`locate.rs`), which also converts the following requests:
///
/// | Request | Result |
/// | --- | --- |
/// | a tuple of requests for the parts of a tuple | the `Sensitivity` request that holds the converted request of each part |
/// | any other, where `current` is an expression for the value that the request is for | `exactly` of that value |
///
/// An unravel such as `🧶fst` returns a tuple of requests of different types,
/// for which the Prelude has no instance. Returns `None` where a part does
/// not convert and `current` is `None`.
pub(super) fn located_sensitivity(
    probes: &mut Probes,
    request: &str,
    ty: &Ty,
    leaf: &Ty,
    current: Option<&str>,
) -> Result<Option<String>, EditError> {
    if let Some(converted) = as_sensitivity(probes, request, ty, leaf)? {
        return Ok(Some(converted));
    }
    if let (Ty::Tuple(requests), Ty::Tuple(leaves)) = (ty, leaf) {
        if requests.len() == leaves.len() && matches!(leaves.len(), 2 | 3) {
            let names = |kind: &str| {
                (0..leaves.len())
                    .map(|i| format!("{request}{kind}{i}"))
                    .collect::<Vec<_>>()
            };
            let (parts, values, wanted) = (names("Part"), names("Value"), names("Wanted"));
            let constructor = format!("Sensitivity.Tuple{0}.Tuple{0}", leaves.len());
            let mut result = format!("Just ({constructor} {})", wanted.join(" "));
            for i in (0..leaves.len()).rev() {
                let value = current.map(|_| values[i].as_str());
                let Some(converted) =
                    located_sensitivity(probes, &parts[i], &requests[i], &leaves[i], value)?
                else {
                    return Ok(None);
                };
                result = format!("({converted}) >>= (\\{} -> {result})", wanted[i]);
            }
            if let Some(current) = current {
                result = format!("(\\{} -> {result}) ({current})", group(&values));
            }
            return Ok(Some(format!("(\\{} -> {result}) {request}", group(&parts))));
        }
    }
    Ok(current.map(|current| format!("Just (Prelude.exactly ({current}))")))
}
/// Returns true if the program has the instance `ToSensitivity request
/// value`: the checker resolves it for the two types
/// (`knot_checker::annotation::unravel::converts_to_sensitivity`).
fn converts(probes: &mut Probes, request: &Ty, value: &Ty) -> Result<bool, EditError> {
    probes.instances(&[request, value], |types, table, ids| {
        knot_checker::annotation::unravel::converts_to_sensitivity(types, table, ids[0], ids[1])
    })
}
/// Returns true if `request` is `Maybe leaf`, the type of a request of the
/// program for one value of the type `leaf` or for any.
pub(super) fn exact(request: &Ty, leaf: &Ty) -> bool {
    request == &Ty::Named("Maybe".into(), vec![leaf.clone()])
}
/// The expression of `compile_request` for a step that selects the first
/// element (`index` 0) or the rest (`index` 1) of a list that matches `x :
/// rest`. `Sensitivity (List a)` holds a `ListConstriction (Sensitivity a)`,
/// whose `Prepend` holds the request for the first element and the list
/// request for the rest.
///
/// | Request so far, `old` | Result |
/// | --- | --- |
/// | `Sensitivity.List (Prepend head tail)` | the same request with the part at `index` replaced by what `nested` returns for it |
/// | `Sensitivity.List AnyRemainder` | `Prepend` of what `nested` returns for the open request of the part, with the open request of the other part: `open[0]` for the first element, `AnyRemainder` for the rest |
/// | `Sensitivity.List ExactEnd` | `Nothing` |
///
/// `field` is the current value of the selected part, and `name` the prefix
/// of the names that the expression binds.
fn list_request(
    name: &str,
    over: &str,
    old: &str,
    new: &str,
    nested: &str,
    index: usize,
    field: &str,
    open: &[String],
) -> String {
    let list = knot_canonical::derived::builtin_name("List");
    let (head, tail, rest) = (format!("{name}Head"), format!("{name}Tail"), format!("{name}Rest"));
    let held = format!("{list} (Prelude.Prepend {head} {tail})");
    if index == 0 {
        format!(
            "case {old} of\n  {held} -> do\n    changed <- {nested} {over} {new} {head} {field}\n    pure ({list} (Prelude.Prepend changed {tail}))\n  {list} Prelude.AnyRemainder -> do\n    changed <- {nested} {over} {new} {} {field}\n    pure ({list} (Prelude.Prepend changed Prelude.AnyRemainder))\n  _ -> Nothing",
            open[0]
        )
    } else {
        format!(
            "case {old} of\n  {held} -> do\n    changed <- {nested} {over} {new} ({list} {tail}) {field}\n    case changed of\n      {list} {rest} -> Just ({list} (Prelude.Prepend {head} {rest}))\n  {list} Prelude.AnyRemainder -> do\n    changed <- {nested} {over} {new} {} {field}\n    case changed of\n      {list} {rest} -> Just ({list} (Prelude.Prepend {} {rest}))\n  _ -> Nothing",
            open[1], open[0]
        )
    }
}
struct Updates<'a> {
    probes: &'a mut Probes,
    ambient: &'a str,
    declarations: String,
}
impl Updates<'_> {
    /// The type of the part of a value of the type `value` that `step`
    /// selects.
    fn selected_type(
        &mut self,
        step: &projections::Projection,
        value: &Ty,
    ) -> Result<Ty, EditError> {
        let projected = projections::render("lensValue".into(), std::slice::from_ref(step), None)?;
        self.probes.declarations = self.ambient.to_owned();
        let checked = self.probes.check(&format!(
            "lensValue :: {}\nlensValue = undefined\nlensField =\n{}",
            value.source(),
            indent(&projected)
        ))?;
        let scheme = checked
            .schemes
            .get(&knot_checker::solve::SchemeKey::TopLevel(
                "lensField".into(),
            ))
            .unwrap();
        Ty::read(&mut checked.substitution.clone(), scheme.ty)
    }
    /// The type of each field of the constructor `constructor` in a value
    /// of the type `value`.
    fn constructor_types(
        &mut self,
        constructor: &GlobalName,
        arity: usize,
        value: &Ty,
    ) -> Result<Vec<Ty>, EditError> {
        let fields = (0..arity).map(|i| format!("lensField{i}")).collect::<Vec<_>>();
        self.probes.declarations = self.ambient.to_owned();
        let checked = self.probes.check(&format!(
            "lensValue :: {}\nlensValue = undefined\nlensFields = case lensValue of\n  {} -> ({}, ())\n",
            value.source(),
            constructor_rules::constructor_pattern(constructor, &fields),
            fields.join(", ")
        ))?;
        let scheme = checked
            .schemes
            .get(&knot_checker::solve::SchemeKey::TopLevel(
                "lensFields".into(),
            ))
            .unwrap();
        let Ty::Tuple(mut types) = Ty::read(&mut checked.substitution.clone(), scheme.ty)? else {
            return Err(EditError::Internal("constructor field types".into()));
        };
        types.pop();
        Ok(types)
    }
    /// The type of each part of a value of the type `value` that `step`
    /// selects one of: each field of the record or the constructor, or each
    /// element of the tuple. `None` for a step that selects the whole value
    /// through a pattern, and for a record that the engine has no fields of.
    fn part_types(
        &mut self,
        step: &projections::Projection,
        value: &Ty,
    ) -> Result<Option<Vec<Ty>>, EditError> {
        Ok(match (&step.kind, value) {
            (ProjectionKind::Field(_), _) => self.probes.records().field_types(value),
            (ProjectionKind::Tuple { arity, .. }, Ty::Tuple(types)) if types.len() == *arity => {
                Some(types.clone())
            }
            (ProjectionKind::Tuple { .. }, _) => None,
            (ProjectionKind::Constructor { name, arity, .. }, _) => {
                Some(self.constructor_types(name, *arity, value)?)
            }
            (ProjectionKind::Match { .. }, _) => None,
        })
    }
    /// Declare the function of `compile_request` for the steps of `path`
    /// from `depth` on, and return its name.
    fn request_setter(
        &mut self,
        path: &[projections::Projection],
        value: &Ty,
        leaf: &Ty,
        prefix: &str,
        depth: usize,
        requests: &constructor_rules::SensitivityRequests<'_>,
    ) -> Result<Option<String>, EditError> {
        if depth > 128 {
            return out_of_budget("generated input projection exceeded 128 levels");
        }
        let name = format!("{prefix}{depth}");
        let old = format!("{name}Old");
        let new = format!("{name}New");
        let over = format!("{name}Over");
        let current = format!("{name}Current");
        let body = if let Some((first, rest)) = path.split_first() {
            if let ProjectionKind::Match { pattern, module } = &first.kind {
                let child = self.selected_type(first, value)?;
                let Some(nested) =
                    self.request_setter(rest, &child, leaf, prefix, depth + 1, requests)?
                else {
                    return Ok(None);
                };
                format!(
                    "case {current} of\n  {} -> {nested} {over} {new} {old} {current}\n  _ -> Nothing",
                    syntax::pattern(pattern, module)
                )
            } else {
                let Some(types) = self.part_types(first, value)? else {
                    return Ok(None);
                };
                let index = match &first.kind {
                    ProjectionKind::Field(field) => {
                        let shape = self.probes.records().of_type(value).cloned();
                        match shape.and_then(|shape| shape.index(field)) {
                            Some(index) => index,
                            None => return Ok(None),
                        }
                    }
                    ProjectionKind::Tuple { index, .. }
                    | ProjectionKind::Constructor { index, .. } => *index,
                    ProjectionKind::Match { .. } => unreachable!("handled above"),
                };
                let Some(child) = types.get(index).cloned() else {
                    return Err(EditError::Internal("input projection field index".into()));
                };
                let Some(nested) =
                    self.request_setter(rest, &child, leaf, prefix, depth + 1, requests)?
                else {
                    return Ok(None);
                };
                // The open request of each part: a part that the request
                // so far does not name gets it.
                let Some(open) = types.iter().map(|ty| (requests.open)(ty)).collect::<Option<Vec<_>>>()
                else {
                    return Ok(None);
                };
                // The open request of the value: the pattern of a request
                // so far that names no part.
                let Some(unnamed) = (requests.open)(value) else {
                    return Ok(None);
                };
                let arity = types.len();
                // The request for a value built with a constructor of
                // `arity` fields, with the request for field `index`
                // replaced. `parts` is the constructor of the request, and
                // `field` the current value of the field.
                let replaced = |parts: &str, field: &str| {
                    let fields = (0..arity).map(|i| format!("{name}Field{i}")).collect::<Vec<_>>();
                    let mut kept = fields.clone();
                    kept[index] = "changed".into();
                    let mut opened = open.clone();
                    opened[index] = "changed".into();
                    format!(
                        "case {old} of\n  {parts} {} -> do\n    changed <- {nested} {over} {new} {} {field}\n    pure ({parts} {})\n  {unnamed} -> do\n    changed <- {nested} {over} {new} {} {field}\n    pure ({parts} {})\n  _ -> Nothing",
                        fields.join(" "),
                        fields[index],
                        kept.join(" "),
                        open[index],
                        opened.join(" ")
                    )
                };
                let values = (0..arity).map(|i| format!("{name}Value{i}")).collect::<Vec<_>>();
                match &first.kind {
                    ProjectionKind::Field(field) => {
                        let Some(parts) = self
                            .probes
                            .records()
                            .of_type(value)
                            .and_then(|shape| (requests.constructor)(&shape.ctor))
                        else {
                            return Ok(None);
                        };
                        replaced(&global_source(&parts), &format!("{current}.{field}"))
                    }
                    ProjectionKind::Tuple { arity, .. } => {
                        if !matches!(arity, 2 | 3) {
                            return Ok(None);
                        }
                        format!(
                            "case {current} of\n  {} ->\n{}",
                            group(&values),
                            indent(&indent(&replaced(
                                &knot_canonical::derived::tuple_parts_name(*arity),
                                &values[index]
                            )))
                        )
                    }
                    ProjectionKind::Constructor { name: constructor, .. }
                        if constructor_rules::is_cons(constructor) =>
                    {
                        format!(
                            "case {current} of\n  {} ->\n{}  _ -> Nothing",
                            constructor_rules::constructor_pattern(constructor, &values),
                            indent(&indent(&list_request(
                                &name, &over, &old, &new, &nested, index, &values[index], &open
                            )))
                        )
                    }
                    ProjectionKind::Constructor { name: constructor, .. } => {
                        let Some(parts) = (requests.constructor)(constructor) else {
                            return Ok(None);
                        };
                        format!(
                            "case {current} of\n  {} ->\n{}  _ -> Nothing",
                            constructor_rules::constructor_pattern(constructor, &values),
                            indent(&indent(&replaced(&global_source(&parts), &values[index])))
                        )
                    }
                    ProjectionKind::Match { .. } => unreachable!("handled above"),
                }
            }
        } else {
            if value != leaf {
                return Err(EditError::Internal("input projection result type".into()));
            }
            let Some(unnamed) = (requests.open)(leaf) else {
                return Ok(None);
            };
            format!("case {old} of\n  {unnamed} -> Just {new}\n  _ -> if {over} then Just {new} else Nothing")
        };
        let request = constructor_rules::sensitivity_of(value).source();
        self.declarations.push_str(&format!(
            "{name} :: Bool -> {} -> {request} -> {} -> Maybe ({request})\n{name} {over} {new} {old} {current} =\n{}",
            constructor_rules::sensitivity_of(leaf).source(),
            value.source(),
            indent(&body)
        ));
        Ok(Some(name))
    }
    fn setter(
        &mut self,
        path: &[projections::Projection],
        value: &Ty,
        leaf: &Ty,
        prefix: &str,
        depth: usize,
    ) -> Result<String, EditError> {
        if depth > 128 {
            return out_of_budget("generated input projection exceeded 128 levels");
        }
        let name = format!("{prefix}{depth}");
        let old = format!("{name}Old");
        let new = format!("{name}New");
        let body = if let Some((first, rest)) = path.split_first() {
            let child = self.selected_type(first, value)?;
            let nested = self.setter(rest, &child, leaf, prefix, depth + 1)?;
            match &first.kind {
                ProjectionKind::Field(field) => format!("do\n  changed <- {nested} {new} {old}.{field}\n  pure ({old} {{ {field} = changed }})"),
                ProjectionKind::Tuple { arity, index } | ProjectionKind::Constructor { arity, index, .. } => {
                    let fields = (0..*arity).map(|i| format!("{name}Field{i}")).collect::<Vec<_>>();
                    let Some(selected) = fields.get(*index) else { return Err(EditError::Internal("input projection field index".into())) };
                    let mut rebuilt = fields.clone(); rebuilt[*index] = "changed".into();
                    let (pattern, result, fallback) = match &first.kind {
                        ProjectionKind::Constructor { name, .. } => (constructor_rules::constructor_pattern(name, &fields), format!("{} {}", global_source(name), rebuilt.join(" ")), "\n  _ -> Nothing"),
                        _ => (group(&fields), group(&rebuilt), ""),
                    };
                    format!("case {old} of\n  {pattern} -> do\n    changed <- {nested} {new} {selected}\n    pure ({result}){fallback}")
                }
                ProjectionKind::Match { pattern, module } => format!("case {old} of\n  {} -> {nested} {new} {old}\n  _ -> Nothing", syntax::pattern(pattern, module)),
            }
        } else {
            if value != leaf {
                return Err(EditError::Internal("input projection result type".into()));
            }
            format!("Just {new}")
        };
        self.declarations.push_str(&format!(
            "{name} :: {} -> {} -> Maybe {}\n{name} {new} {old} =\n{}",
            leaf.source(),
            value.source(),
            value.source(),
            indent(&body)
        ));
        Ok(name)
    }
}

impl Walker<'_> {
    /// Turn the request for a projection of a computed value into a request
    /// for the whole value, and return the site of the value with it. The
    /// source walker then unravels the value as it does any expression. The
    /// request for the projection stays an obligation of the edit.
    ///
    /// | Request for the projection | Request for the value |
    /// | --- | --- |
    /// | names one whole value: `Site::whole` of the site is true, or the request is a `Maybe` | the request for exactly the current value with the projected part replaced by the value that `Walker::candidate_policy` chooses (`whole_values.rs`) |
    /// | any other `Sensitivity` request, or one of a type with a `ToSensitivity` instance, and the value's type has a `Sensitivity` instance | the `Sensitivity` request that holds the request for the projected part and the open request of its type (`Walker::sensitivity_requests`) for every other part |
    /// | any other | the same as in the first row |
    ///
    /// The request for the whole value of the first row keeps every other
    /// part at its current value, so an unravel that takes `Maybe` of the
    /// whole value takes it through `FromSensitivity (Maybe a) a`. The site
    /// that the function returns has `Site::whole` set for the request that
    /// it returns.
    ///
    /// Returns `Ok(Err(reason))` where no request names the whole value
    /// (`Walker::incomparable`): the caller snags.
    pub(super) fn lift_projection(
        &mut self,
        mut site: Site,
        request: &TypedValue,
        request_type: &Ty,
    ) -> Result<Result<(Site, TypedValue, Ty), EditError>, EditError> {
        let leaf_value = self.source_value(&site)?;
        let leaf = Ty::from_value(leaf_value.value_type());
        let path = std::mem::take(&mut site.projections);
        site.ty = path.first().and_then(|p| p.input.clone());
        if site.ty.is_none() {
            // Tie inference of a polymorphic aggregate to the selected field's
            // actual type without evaluating or serializing its other fields.
            let (source, helpers) = self.render_site_typed(&site, "twineLiftType")?;
            let projected = projections::render("aggregate".into(), &path, None)?;
            self.probes.declarations = helpers;
            let checked = self.probes.check(&format!(
                "leafIdentity :: {} -> {}\nleafIdentity x = x\ncurrent = (\\aggregate -> fst (aggregate, leafIdentity ({projected}))) (\n{}  )\n",
                leaf.source(), leaf.source(), indent(&source),
            ))?;
            let scheme = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel("current".into()))
                .unwrap();
            site.ty = Some(Ty::read(&mut checked.substitution.clone(), scheme.ty)?);
        }
        let aggregate = self.source_value(&site)?;
        let value = Ty::from_value(aggregate.value_type());
        // A request that an edit makes for the whole value names parts that the
        // object does not come from: locate the projected part alone.
        if self.locating.is_some() {
            let flat = self.flat_request(request.clone(), request_type.clone())?;
            let (request, ty) = flat.ok_or(EditError::RuleFailed)?;
            if let Some((request, output)) =
                self.lift_request(&path, &aggregate, &value, &leaf, &request, &ty)?
            {
                return Ok(Ok((site, request, output)));
            }
        } else if site.whole != Whole::Yes && !exact(request_type, &leaf) {
            if let Some((request, output)) =
                self.lift_request(&path, &aggregate, &value, &leaf, request, request_type)?
            {
                return Ok(Ok((site, request, output)));
            }
        }
        let selector = self.candidate_policy(&leaf, request_type)?;
        self.pin_typed_policy_expression(
            &selector,
            &candidates::policy_type(&leaf, request_type, leaf.clone()),
        )?;
        let (setter, declarations) =
            compile(&mut self.probes, "", &path, &value, &leaf, "twineSourceSet")?;
        let current = self.probes.reference(&aggregate)?;
        let selected = self.probes.reference(&leaf_value)?;
        let requested = self.probes.reference(request)?;
        let output = self.exact_type(&value);
        if let Some(reason) = self.incomparable(&value)? {
            return Ok(unsupported(&reason));
        }
        let whole = self.exactly(&value, "candidate");
        self.probes.declarations = format!(
            "{declarations}current :: {}\ncurrent = {current}\nselected :: {}\nselected = {selected}\nrequest :: {}\nrequest = {requested}\n",
            value.source(), leaf.source(), request_type.source(),
        );
        let (proposal, _) = self.probes.evaluate_lazy(&format!(
            "do\n  chosen <- ({selector}) selected request\n  candidate <- {setter} chosen current\n  pure {whole}"
        ), Some(&Ty::Named("Maybe".into(), vec![output.clone()])))?;
        let request = self
            .probes
            .maybe_payload(&proposal, &output)?
            .ok_or(EditError::RuleFailed)?;
        site.whole = Whole::Yes;
        Ok(Ok((site, request, output)))
    }
    /// The `Sensitivity` request for `aggregate`, a value of the type
    /// `value`, that holds `request` for the part that `path` selects, and
    /// the type of that request. Returns `None` for a request that does not
    /// convert to a `Sensitivity` request and for a value whose type has no
    /// `Sensitivity` instance. A traversal that locates converts every request
    /// (`located_sensitivity`).
    fn lift_request(
        &mut self,
        path: &[projections::Projection],
        aggregate: &TypedValue,
        value: &Ty,
        leaf: &Ty,
        request: &TypedValue,
        request_type: &Ty,
    ) -> Result<Option<(TypedValue, Ty)>, EditError> {
        if self.sensitivity_problem(value).is_some() {
            return Ok(None);
        }
        let conversion = if self.locating.is_some() {
            let part = projections::render("current".into(), path, None)?;
            located_sensitivity(&mut self.probes, "request", request_type, leaf, Some(&part))?
        } else {
            as_sensitivity(&mut self.probes, "request", request_type, leaf)?
        };
        let Some(conversion) = conversion else {
            return Ok(None);
        };
        let requested = self.sensitivity_requests();
        let Some(open) = (requested.open)(value) else {
            return Ok(None);
        };
        let Some((setter, declarations)) = compile_request(
            &mut self.probes,
            "",
            path,
            value,
            leaf,
            "twineSourceRequest",
            &requested,
        )?
        else {
            return Ok(None);
        };
        let current = self.probes.reference(aggregate)?;
        let requested = self.probes.reference(request)?;
        let output = constructor_rules::sensitivity_of(value);
        self.probes.declarations = format!(
            "{declarations}current :: {}\ncurrent = {current}\nrequest :: {}\nrequest = {requested}\n",
            value.source(),
            request_type.source(),
        );
        let proposal = self.probes.evaluate_lazy(
            &format!("do\n  wanted <- {conversion}\n  {setter} False wanted {open} current"),
            Some(&Ty::Named("Maybe".into(), vec![output.clone()])),
        );
        let proposal = match proposal {
            Ok((proposal, _)) => proposal,
            // The declarations do not check: the whole value takes the request.
            Err(EditError::Check(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let request = self
            .probes
            .maybe_payload(&proposal, &output)?
            .ok_or(EditError::RuleFailed)?;
        Ok(Some((request, output)))
    }
}
