//! Typed source-to-companion bridge. Library policy executes as ordinary
//! Knot; only value arguments participate in source routing and materialization.
use super::*;
use knot_checker::annotation::unravel::{
    register_and_select_with_companions, select_converted_with_companions, SelectedRule,
    UnravelArgument,
};
use std::collections::BTreeSet;

/// Register a fixed callback position on an ordinary named forward function.
/// `expression` accepts the callback, grouped per-argument feeds, then its
/// output request, returning grouped per-argument requests.
/// The factory receives the actual callback closure; the engine builds the
/// companion record, such as `Unraveller`. Contracts must specialize concretely at use.
#[derive(Clone, Debug)]
pub struct CallbackFactory {
    pub function: GlobalName,
    pub argument: usize,
    pub expression: String,
}
pub(super) fn validate_factories(
    factories: &[CallbackFactory],
    bodies: &[CallbackBody],
) -> Result<(), EditError> {
    let mut positions = BTreeSet::new();
    for factory in factories {
        if !positions.insert((factory.function.clone(), factory.argument)) {
            return unsupported("duplicate source callback factory position");
        }
    }
    for body in bodies {
        if !positions.insert((body.function.clone(), body.argument)) {
            return unsupported("duplicate source callback factory/body position");
        }
    }
    Ok(())
}
pub(super) struct SourceCall {
    pub name: GlobalName,
    pub args: Vec<Site>,
    pub actuals: Vec<String>,
    pub declarations: String,
    pub output: Ty,
    pub request_type: Ty,
    pub rules: usize,
    pub bodies: Vec<CallbackBody>,
}
/// What `Walker::prepare_companions` returns.
pub(super) enum Prepared {
    /// The unravel that takes the request of the call, with its companions.
    Call(PreparedCall),
    /// No unravel takes the request, and one takes it after this conversion.
    Converted(conversions::ConvertedCall),
    /// No unravel takes the request, which is a plain value, and an unravel
    /// can take `Maybe` of it (`Walker::names_plain_value`).
    Optional,
}
/// What `Walker::infer_companions` finds for a call whose companions the
/// engine infers from the types of its unravels.
enum Inferred {
    /// The index of the unravel that takes the request, and the type of the
    /// companion of each callback argument.
    Selected(usize, Vec<(usize, Ty)>),
    /// The conversion of the request after which an unravel takes it.
    Converted(conversions::ConvertedCall),
    /// No unravel takes the request, converted or not. Holds the error of
    /// the edit (`Walker::no_higher_order_unravel`).
    Unselected(EditError),
}
pub(super) struct PreparedCall {
    /// The selected rule takes its value inputs plain, not as feeds.
    pub plain: bool,
    pub call: SourceCall,
    /// Callbacks the selected rule takes as plain functions, with no companion.
    pub forward_only: BTreeSet<usize>,
    pub policies: BTreeMap<usize, String>,
    /// The constructor of the companion record the rule takes for each policy.
    pub companions: BTreeMap<usize, GlobalName>,
    pub generated: String,
    pub selected: usize,
    pub rule_type: Ty,
    pub input: Ty,
}
impl Walker<'_> {
    /// Check contracts and select the same rule for source execution and generated bodies.
    /// Ambient declarations are type witnesses only; callers bind their actual captures.
    ///
    /// A call whose companions are all inferred and whose unravels do not take
    /// the type of the request returns the conversion of the request that
    /// leads to one of them (`Prepared::Converted`). The caller converts the
    /// request and prepares the call again. An unravel of the call takes the
    /// converted request, so a call makes one conversion and never a chain of
    /// them.
    pub(super) fn prepare_companions(
        &mut self,
        mut call: SourceCall,
        ambient: &str,
    ) -> Result<Prepared, EditError> {
        let mut policies: BTreeMap<_, _> = self
            .callback_factories
            .iter()
            .filter(|p| p.function == call.name)
            .map(|p| (p.argument, p.clone()))
            .collect();
        if call.rules == 0 {
            return unsupported(
                "source companion registration needs an attached higher-order rule",
            );
        }
        for (i, arg) in call.args.iter().enumerate() {
            call.declarations.push_str(&format!(
                "arg{i} :: {}\narg{i} =\n{}",
                arg.ty.as_ref().unwrap().source(),
                indent(&call.actuals[i])
            ));
        }
        let mut generated = BTreeSet::new();
        let mut generated_declarations = String::new();
        let mut contracts = Vec::new();
        let mut forward_only = BTreeSet::new();
        let inferred_selection = if policies.is_empty() && call.bodies.is_empty() {
            let (selected, inferred) = match self.infer_companions(&call)? {
                Inferred::Selected(selected, inferred) => (selected, inferred),
                Inferred::Converted(conversion) => {
                    return Ok(Prepared::Converted(conversion));
                }
                Inferred::Unselected(_)
                    if self.names_plain_value(&call.request_type, &call.output) =>
                {
                    return Ok(Prepared::Optional);
                }
                Inferred::Unselected(error) => return Err(error),
            };
            forward_only = call
                .args
                .iter()
                .enumerate()
                .filter(|(i, arg)| {
                    matches!(arg.ty, Some(Ty::Function(..)))
                        && !inferred.iter().any(|(argument, _)| argument == i)
                })
                .map(|(i, _)| i)
                .collect();
            contracts = inferred;
            Some(selected)
        } else {
            None
        };
        for policy in &call.bodies {
            let i = policy.argument;
            call.args.get(i).ok_or_else(|| {
                EditError::Unsupported(
                    "source callback position is outside the forward call".into(),
                )
            })?;
            self.probes.declarations = call.declarations.clone();
            let checked = self.probes.check(&format!(
                "bodyContract = ({}) arg{i} request\n",
                policy.contract
            ))?;
            let scheme = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel(
                    "bodyContract".into(),
                ))
                .unwrap();
            if !scheme.vars.is_empty() || !scheme.constraints.is_empty() {
                return unsupported("body companion contract must specialize concretely");
            }
            let contract = Ty::read(&mut checked.substitution.clone(), scheme.ty)?;
            contracts.push((i, contract));
        }
        let mut constructors = BTreeMap::new();
        for (i, contract) in contracts {
            let arg = &call.args[i];
            let records = self.probes.records();
            let (Some(shape), Some(forward), Some(unravel)) = (
                records.of_type(&contract),
                records.field_type(&contract, "forward"),
                records.field_type(&contract, "unravel"),
            ) else {
                return unsupported("body contract must return a forward/unravel record");
            };
            constructors.insert(i, shape.ctor.clone());
            let (inputs, _) = body::callback_shape(arg.ty.as_ref().unwrap())?;
            if shape.fields.len() != 2 || Some(&forward) != arg.ty.as_ref() {
                return unsupported("body contract forward type differs from callback");
            }
            let Ty::Function(state, rest) = &unravel else {
                return unsupported("body contract needs an unravel function");
            };
            let Ty::Function(output_request, result) = &**rest else {
                return unsupported("body unravel contract needs an output request");
            };
            // One argument: its plain value. Several: plain values, or feeds.
            let (plain_state, feed_state) = if inputs.len() == 1 {
                (inputs[0].clone(), None)
            } else {
                (
                    Ty::Tuple(inputs.clone()),
                    Some(Ty::Tuple(inputs.iter().map(Ty::feed).collect())),
                )
            };
            let takes_feeds = Some(&**state) == feed_state.as_ref();
            // The request that the companion returns for each argument
            // decides what the generated body builds (`body::Answer`).
            let answer = match &**result {
                Ty::Named(name, answered) if name == "Unravelled" && answered.len() == 1 => {
                    match (&answered[0], inputs.as_slice()) {
                        (request, [input]) => body::Answer::of_contract(input, request),
                        // Every argument has the same answer.
                        (Ty::Tuple(requests), inputs) if requests.len() == inputs.len() => {
                            let mut answers = inputs
                                .iter()
                                .zip(requests)
                                .map(|(input, request)| body::Answer::of_contract(input, request));
                            let first = answers.next().flatten();
                            first.filter(|first| answers.all(|answer| answer == Some(*first)))
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(answer) = answer.filter(|_| takes_feeds || **state == plain_state) else {
                return unsupported(
                    "generated companions require a Sensitivity request for each argument of the callback, or a Maybe request for each",
                );
            };
            let body = self.generate_body_in(arg, output_request, ambient, answer)?;
            generated_declarations.push_str(&body.declarations);
            call.declarations.push_str(&body.declarations);
            // The generated companion of a callback of several arguments takes
            // feeds. For a contract that takes plain values, wrap each value
            // as a feed with no pin.
            let expression = if takes_feeds || inputs.len() == 1 {
                body.factory
            } else {
                let names = (0..inputs.len())
                    .map(|n| format!("value{n}"))
                    .collect::<Vec<_>>();
                let feeds = names
                    .iter()
                    .zip(&inputs)
                    .map(|(n, ty)| records::feed(n, &self.pin(Some(ty), n, false)))
                    .collect::<Vec<_>>();
                format!(
                    "(\\actual {} request -> {} actual {} request)",
                    group(&names),
                    body.factory,
                    group(&feeds)
                )
            };
            policies.insert(
                i,
                CallbackFactory {
                    function: call.name.clone(),
                    argument: i,
                    expression,
                },
            );
            generated.insert(i);
        }
        if policies.keys().any(|i| *i >= call.args.len()) {
            return unsupported("source callback position is outside the forward call");
        }
        if policies.len() + forward_only.len() == call.args.len() {
            return unsupported("source companion calls need at least one ordinary value argument");
        }
        if policies.keys().any(|i| !constructors.contains_key(i)) {
            let positions = policies.keys().copied().collect::<Vec<_>>();
            for (i, constructor) in positions.iter().zip(self.rule_companions(&call)?) {
                constructors.entry(*i).or_insert(constructor);
            }
        }
        for (i, policy) in &policies {
            let constructor = constructors.get(i).ok_or_else(|| {
                EditError::Unsupported("the unravel rule takes no companion for this callback".into())
            })?;
            let companion = records::construction(
                &global_source(constructor),
                &[
                    ("forward", format!("arg{i}")),
                    ("unravel", format!("unravelFactory{i} arg{i}")),
                ],
            );
            call.declarations.push_str(&format!(
                "unravelFactory{i} =\n{}companion{i} = {companion}\n",
                indent(&policy.expression)
            ));
        }
        self.probes.declarations.clear();
        let checked = self.probes.check(&call.declarations)?;
        let scheme = |name: &str| {
            checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel(name.into()))
                .unwrap()
                .clone()
        };
        let arguments = (0..call.args.len())
            .map(|i| {
                let forward = scheme(&format!("arg{i}")).ty;
                if policies.contains_key(&i) {
                    UnravelArgument::Callback {
                        forward,
                        companion: scheme(&format!("companion{i}")).ty,
                    }
                } else if forward_only.contains(&i) {
                    UnravelArgument::InferredCallback(forward)
                } else {
                    UnravelArgument::Value(forward)
                }
            })
            .collect::<Vec<_>>();
        // The checked frame retained the exact forward specialization. Using
        // the frame's output avoids constructing a type arena by hand.
        let mut sub = checked.substitution.clone();
        let Some(knot_checker::ty::Structure::Tuple(frame)) = sub.head_normal(scheme("frame").ty)
        else {
            return Err(EditError::Internal("higher-order frame type".into()));
        };
        if Ty::read(&mut sub, frame[0])? != call.output {
            return Err(EditError::Internal(
                "higher-order output specialization changed".into(),
            ));
        }
        let rule_indices =
            inferred_selection.map_or_else(|| (0..call.rules).collect::<Vec<_>>(), |i| vec![i]);
        let rules = rule_indices
            .iter()
            .map(|i| scheme(&format!("rule{i}")))
            .collect::<Vec<_>>();
        let selection = register_and_select_with_companions(
            &checked.substitution,
            &checked.instances_table,
            &checked.records,
            &rules,
            &arguments,
            frame[0],
            scheme("request").ty,
        )
        .map_err(|e| EditError::Check(format!("{e:?}")))?;
        let Some(selected) = selection.selected else {
            return Err(self.no_higher_order_unravel(
                &call,
                &checked.substitution,
                &rules,
                &selection.inapplicable,
            ));
        };
        let plain = selected.plain;
        let mut sub = selected.substitution;
        let input = Ty::read(&mut sub, selected.input_constraint)?;
        let companions = selected
            .callbacks
            .iter()
            .map(|c| Ok((c.argument, Ty::read(&mut sub, c.companion)?)))
            .collect::<Result<BTreeMap<_, _>, EditError>>()?;
        let mut rule_type = candidates::written_rule_type(
            call.args
                .iter()
                .enumerate()
                .filter(|(i, _)| !policies.contains_key(i) && !forward_only.contains(i))
                .map(|(_, arg)| arg.ty.clone().unwrap()),
            &call.request_type,
            input.clone(),
            plain,
        );
        // Leading parameters, in argument order: a companion, or the callback itself.
        for i in (0..call.args.len()).rev() {
            let leading = if let Some(companion) = companions.get(&i) {
                companion.clone()
            } else if forward_only.contains(&i) {
                call.args[i].ty.clone().unwrap()
            } else {
                continue;
            };
            rule_type = Ty::Function(Box::new(leading), Box::new(rule_type));
        }
        for i in &forward_only {
            self.pin_source_dependencies(call.args[*i].clone())?;
        }
        // Pin source dependencies, including transitive lexical/global
        // captures and factory code. This needs neither Eq nor decoding of a
        // function. It is deliberately stricter than value-based capture pins.
        for i in policies.keys() {
            self.pin_source_dependencies(call.args[*i].clone())?;
            if generated.contains(i) {
                // Compiler pins every selected rule/selector separately; its
                // generated helper names are not source dependencies.
                continue;
            }
            let factory = checked
                .canonical
                .decls
                .iter()
                .find_map(|decl| match &decl.node {
                    CDecl::Fn(f) if f.name == format!("unravelFactory{i}") => Some(f),
                    _ => None,
                })
                .ok_or_else(|| EditError::Internal("missing checked unravel factory".into()))?;
            self.pin_source_dependencies(Site {
                recipe: None,
                candidate_source: false,
                via: None,
                input: None,
                synthetic: false,
                expr: Arc::new(factory.body.clone()),
                module: checked.canonical.name.clone(),
                scope: 0,
                projections: vec![],
                locked: true,
                fixed: true,
                whole: Whole::No,
                ty: Some(Ty::Function(
                    Box::new(call.args[*i].ty.clone().unwrap()),
                    Box::new(
                        self.probes
                            .records()
                            .field_type(&companions[i], "unravel")
                            .ok_or_else(|| {
                                EditError::Internal("companion dependency type".into())
                            })?,
                    ),
                )),
            })?;
        }
        Ok(Prepared::Call(PreparedCall {
            plain,
            call,
            forward_only,
            policies: policies
                .into_iter()
                .map(|(i, p)| (i, p.expression))
                .collect(),
            companions: constructors,
            generated: generated_declarations,
            selected: rule_indices[selected.index],
            rule_type,
            input,
        }))
    }
    /// The constructors of the companion records that the call's first rule
    /// takes as its leading parameters.
    fn rule_companions(&mut self, call: &SourceCall) -> Result<Vec<GlobalName>, EditError> {
        self.probes.declarations.clear();
        let checked = self.probes.check(&call.declarations)?;
        let scheme = checked
            .schemes
            .get(&knot_checker::solve::SchemeKey::TopLevel("rule0".into()))
            .unwrap();
        let mut sub = checked.substitution.clone();
        let mut rule = scheme.ty;
        let mut found = Vec::new();
        while let Some(knot_checker::ty::Structure::Fn(parameter, rest)) = sub.head_normal(rule) {
            let Some(info) = checked.records.of_value(&sub, parameter) else {
                break;
            };
            if info.index("forward").is_none() || info.index("unravel").is_none() {
                break;
            }
            found.push(reference(&info.ctor, &checked.canonical.name));
            rule = rest;
        }
        Ok(found)
    }
    /// The error of a call with a callback none of whose unravels takes the
    /// request, as it is or after one declared conversion. `rules` are the
    /// unravels of the call in `types`, and `inapplicable` the unravels that
    /// do not apply to the call whatever the request, with the reason of
    /// each (`RuleSelection::inapplicable`).
    ///
    /// | Unravels of the call | The message gives |
    /// | --- | --- |
    /// | one does not apply because the type of an argument of a callback has no `Sensitivity` instance | the type and the reason that it has no instance (`sensitivity_problem`) |
    /// | any other | the type of the request that each unravel takes |
    fn no_higher_order_unravel(
        &self,
        call: &SourceCall,
        types: &knot_checker::var::Substitution,
        rules: &[knot_checker::ty::Scheme],
        inapplicable: &[(usize, String)],
    ) -> EditError {
        let asked = call.request_type.display();
        if let Some((_, reason)) = inapplicable.first() {
            let because = call
                .args
                .iter()
                .filter_map(|arg| match &arg.ty {
                    Some(ty @ Ty::Function(..)) => body::callback_shape(ty).ok(),
                    _ => None,
                })
                .flat_map(|(inputs, _)| inputs)
                .find_map(|input| {
                    // `reason` names the type of the argument already.
                    let named = format!(
                        "`{}` has no {} instance: ",
                        input.display(),
                        knot_canonical::derived::FAMILY
                    );
                    let problem = self.sensitivity_problem(&input)?;
                    Some(format!(": {}", problem.strip_prefix(&named).unwrap_or(&problem)))
                })
                .unwrap_or_default();
            return EditError::Unsupported(format!(
                "no unravel of this call takes a request of the type {asked}: {reason}{because}"
            ));
        }
        let taken = knot_checker::annotation::unravel::taken_requests(types, rules);
        EditError::Unsupported(format!(
            "no unravel of this call takes a request of the type {asked}, as it is or after one declared conversion: the unravels of the call take a request of the type {}",
            taken.join(" or ")
        ))
    }
    /// Select on types before generating any callback body. Each function
    /// argument receives the corresponding companion in forward argument order.
    /// Where no unravel takes the request of the call, the answer is the
    /// conversion of the request that leads to one
    /// (`select_converted_with_companions`), if the program declares one.
    fn infer_companions(&mut self, call: &SourceCall) -> Result<Inferred, EditError> {
        self.probes.declarations.clear();
        let checked = self.probes.check(&call.declarations)?;
        let scheme = |name: &str| {
            checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel(name.into()))
                .unwrap()
                .clone()
        };
        let arguments = call
            .args
            .iter()
            .enumerate()
            .map(|(i, arg)| {
                let ty = scheme(&format!("arg{i}")).ty;
                if matches!(arg.ty, Some(Ty::Function(..))) {
                    UnravelArgument::InferredCallback(ty)
                } else {
                    UnravelArgument::Value(ty)
                }
            })
            .collect::<Vec<_>>();
        let mut sub = checked.substitution.clone();
        let Some(knot_checker::ty::Structure::Tuple(frame)) = sub.head_normal(scheme("frame").ty)
        else {
            return Err(EditError::Internal("higher-order frame type".into()));
        };
        let rules = (0..call.rules)
            .map(|i| scheme(&format!("rule{i}")))
            .collect::<Vec<_>>();
        let selection = register_and_select_with_companions(
            &sub,
            &checked.instances_table,
            &checked.records,
            &rules,
            &arguments,
            frame[0],
            scheme("request").ty,
        )
        .map_err(|e| EditError::Check(format!("{e:?}")))?;
        let Some(selected) = selection.selected else {
            let converted = select_converted_with_companions(
                &sub,
                &checked.instances_table,
                &checked.records,
                &rules,
                &arguments,
                frame[0],
                scheme("request").ty,
            )
            .map_err(|e| EditError::Check(format!("{e:?}")))?;
            return Ok(match converted {
                Some(found) => {
                    let SelectedRule {
                        mut substitution,
                        index,
                        input_constraint,
                        ..
                    } = found.selected;
                    Inferred::Converted(conversions::ConvertedCall {
                        conversion: found.conversion,
                        request: Ty::read(&mut substitution, found.request)?,
                        rule: index,
                        input: Ty::read(&mut substitution, input_constraint)?,
                    })
                }
                None => Inferred::Unselected(self.no_higher_order_unravel(
                    call,
                    &sub,
                    &rules,
                    &selection.inapplicable,
                )),
            });
        };
        let mut sub = selected.substitution;
        let contracts = selected
            .callbacks
            .iter()
            .map(|callback| Ok((callback.argument, Ty::read(&mut sub, callback.companion)?)))
            .collect::<Result<Vec<_>, EditError>>()?;
        Ok(Inferred::Selected(selected.index, contracts))
    }
    /// `site` is the higher-order call itself: a `Splice` replaces all of it.
    ///
    /// A call whose unravels do not take the type of `incoming` converts the
    /// request once through a declared conversion, as a call with no callback
    /// does (`conversions.rs`): `map f xs` with a `Sensitivity (List a)`
    /// request converts it to a `ListConstriction (Sensitivity a)`, which
    /// `🧶mapList` takes. `convert` is false for the call that this function
    /// makes with the converted request.
    pub(super) fn higher_order_call(
        &mut self,
        call: SourceCall,
        site: &Site,
        incoming: &TypedValue,
    ) -> Result<(), EditError> {
        let request_type = call.request_type.clone();
        let prepared = match self.prepare_companions(call, "")? {
            Prepared::Call(prepared) => prepared,
            Prepared::Optional => {
                let (request, ty) = self.optional_request(incoming.clone(), request_type)?;
                return self.call(site.clone(), request, ty);
            }
            Prepared::Converted(conversion) => {
                let Some(converted) = self.convert_request(site, incoming, &conversion)? else {
                    return conversions::UNANSWERED.refuse(self, site);
                };
                // The declarations of a call hold its request, so the call
                // is checked again with the converted one.
                let (fun, args) = self.application_parts(site, "")?;
                let name = self.probes.reference(&converted)?;
                let call =
                    self.checked_call(site, fun, args, &conversion.request, &name, "")?;
                return self.higher_order_call(
                    SourceCall {
                        name: call.name,
                        args: call.args,
                        actuals: call.actuals,
                        declarations: call.declarations,
                        output: call.output,
                        request_type: conversion.request,
                        rules: call.rules.len(),
                        bodies: call.bodies,
                    },
                    site,
                    &converted,
                );
            }
        };
        let PreparedCall {
            mut call,
            policies,
            forward_only,
            selected,
            input,
            plain,
            ..
        } = prepared;
        let leading = (0..call.args.len())
            .filter_map(|i| {
                if policies.contains_key(&i) {
                    Some(format!("companion{i}"))
                } else if forward_only.contains(&i) {
                    Some(format!("arg{i}"))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let values = call
            .args
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !policies.contains_key(i) && !forward_only.contains(i))
            .collect::<Vec<_>>();
        for (_, arg) in &values {
            self.reject_partial_solver_pin(arg)?;
        }
        let pins =
            self.retain_argument_pins(&values.iter().map(|(_, a)| a.clone()).collect::<Vec<_>>())?;
        let mut states = Vec::new();
        for ((i, arg), pinned) in values.iter().zip(&pins) {
            let mut value = format!("arg{i}");
            if *pinned {
                value = self.pin_source(arg, &value)?;
            }
            // An unravel that takes plain values does not see the pins. The
            // engine holds them above and checks them at the end.
            states.push(if plain {
                value
            } else {
                let pin = self.pin(arg.ty.as_ref(), &format!("({value})"), *pinned);
                records::feed(&value, &pin)
            });
        }
        let state_types = values
            .iter()
            .map(|(_, arg)| {
                if plain {
                    arg.ty.clone().unwrap()
                } else {
                    Ty::feed(arg.ty.as_ref().unwrap())
                }
            })
            .collect::<Vec<_>>();
        let state_type = if state_types.len() == 1 {
            state_types[0].clone()
        } else {
            Ty::Tuple(state_types)
        };
        call.declarations.push_str(&format!(
            "states :: {}\nstates = {}\n",
            state_type.source(),
            group(&states)
        ));
        // The original checked declarations already include `request`.
        self.probes.declarations = call.declarations;
        let (proposal, _) = self.probes.evaluate_lazy_call(
            &format!("rule{} {}", selected, leading.join(" ")),
            &[("states", state_type), ("request", call.request_type)],
            &Ty::Named("Unravelled".into(), vec![input.clone()]),
        )?;
        let request = match self.probes.unravelled_payload(&proposal, &input)? {
            RuleAnswer::Unravel(value) => value,
            RuleAnswer::Splice => return self.materialize(site, incoming, &request_type),
            RuleAnswer::Snag => return self.snag(site),
        };
        self.retain_callback_branches(site, &call.output)?;
        // A snag below an argument pins that argument for the next attempt,
        // as in `apply_field_rule`.
        let mut values = values;
        for (_, arg) in &mut values {
            arg.whole = Whole::No;
            if !self.snag_pinned(arg) {
                arg.input = Some(Arc::new((input_key(arg), arg.depth())));
            }
        }
        if values.len() == 1 {
            return self.schedule(values.into_iter().next().unwrap().1, request, input);
        }
        let Ty::Tuple(types) = input else {
            return Err(EditError::Internal(
                "higher-order input request tuple".into(),
            ));
        };
        if types.len() != values.len() {
            return Err(EditError::Internal(
                "higher-order input request arity".into(),
            ));
        }
        for (i, ((_, site), ty)) in values.into_iter().zip(types).enumerate() {
            let request = self.probes.project_live(&request, Field::Index(i))?;
            self.schedule(site, request, ty)?;
        }
        Ok(())
    }
}
