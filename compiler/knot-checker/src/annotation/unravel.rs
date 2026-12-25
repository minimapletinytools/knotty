//! Ordered unravel-rule registration at a known forward specialization.
//! Each rule owns an isolated type arena: selection never refines caller types
//! or another candidate. Evidence is retained in that arena for typed companions.
use crate::{
    interface::instance::{resolve, Evidence, InstanceTable},
    predicate,
    print::print_type,
    record::RecordTable,
    solve::{free_vars, instantiate},
    ty::{Scheme, Structure},
    unify::{structure_children, unify},
    var::{Substitution, TypeVarId},
};
use knot_canonical::ast::Ref;
use std::collections::{HashMap, HashSet};

/// Callback positions are supplied by the caller. Their functions are fixed capabilities, not
/// editable values requiring an Eq/function-valued Constriction dictionary.
#[derive(Clone, Copy, Debug)]
pub enum UnravelArgument {
    Value(TypeVarId),
    /// Infer the package from the corresponding leading rule parameter.
    InferredCallback(TypeVarId),
    Callback {
        forward: TypeVarId,
        companion: TypeVarId,
    },
}

/// Type IDs belong to the owning registered/selected rule's substitution.
#[derive(Clone, Debug)]
pub struct CallbackContract {
    /// The companion takes plain values, not `Feed`s. Always
    /// so for a callback of one argument.
    pub plain: bool,
    pub argument: usize,
    /// Invocation arity from the companion's feed shape, checked against forward.
    pub arity: usize,
    pub companion: TypeVarId,
    pub input_constraint: TypeVarId,
    pub output_constraint: TypeVarId,
    pub input_validation: Evidence,
    pub output_validation: Evidence,
}

#[derive(Debug)]
pub struct RegisteredRule {
    /// The rule takes plain values, not `Feed`s. Always so
    /// for a rule with one input: a single input has no other input to route
    /// around a pin to.
    pub plain: bool,
    pub substitution: Substitution,
    pub rule_type: TypeVarId,
    pub input_constraint: TypeVarId,
    pub output_constraint: TypeVarId,
    pub input_validation: Evidence,
    pub output_validation: Evidence,
    pub callbacks: Vec<CallbackContract>,
    obligations: Vec<(TypeVarId, String)>,
}
#[derive(Debug)]
pub struct SelectedRule {
    /// See `RegisteredRule::plain`.
    pub plain: bool,
    /// Index in attachment order, independent of helper-definition order.
    pub index: usize,
    pub exact: bool,
    pub substitution: Substitution,
    pub input_constraint: TypeVarId,
    pub output_constraint: TypeVarId,
    pub rule_dictionaries: Vec<Evidence>,
    pub input_validation: Evidence,
    pub output_validation: Evidence,
    pub callbacks: Vec<CallbackContract>,
}
#[derive(Debug)]
pub struct RuleSelection {
    pub registered: Vec<RegisteredRule>,
    pub selected: Option<SelectedRule>,
}
#[derive(Debug)]
pub struct RegistrationError {
    pub rule: Option<usize>,
    pub message: String,
}

/// `Feed input`.
fn feed(sub: &mut Substitution, input: TypeVarId) -> TypeVarId {
    sub.fresh_bound(Structure::App(Ref::Builtin("Feed".into()), vec![input]))
}

fn is_feed(sub: &mut Substitution, ty: TypeVarId) -> bool {
    matches!(sub.head_normal(ty), Some(Structure::App(head, _)) if head == Ref::Builtin("Feed".into()))
}

/// The `forward` and `unravel` field types of `ty`, if it is a companion: a
/// record with exactly those two fields, such as the Prelude's `Unraveller`.
pub fn companion_fields(
    sub: &mut Substitution,
    records: &RecordTable,
    ty: TypeVarId,
) -> Option<(TypeVarId, TypeVarId)> {
    let (info, types) = records.fields_of(sub, ty)?;
    if types.len() != 2 {
        return None;
    }
    Some((types[info.index("forward")?], types[info.index("unravel")?]))
}

/// Whether a rule's first parameter is for a callback: a companion record, or
/// the callback itself as a plain function.
pub fn has_companion_prefix(sub: &Substitution, records: &RecordTable, scheme: &Scheme) -> bool {
    let mut sub = sub.clone();
    let Some(Structure::Fn(parameter, _)) = sub.head_normal(scheme.ty) else {
        return false;
    };
    // A callback taken as the plain function. Feeds are never functions.
    matches!(sub.head_normal(parameter), Some(Structure::Fn(..)))
        || companion_fields(&mut sub, records, parameter).is_some()
}

/// All type IDs and schemes must belong to `sub`. Forward input/output and
/// incoming request types must already be closed; signature inference stays
/// with the caller. Every rule is checked even if an earlier one wins.
/// A valid rule with unsatisfied specialization constraints is inapplicable;
/// malformed contracts are registration errors. Conversion search is separate.
pub fn register_and_select_unary(
    sub: &Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    rules: &[Scheme],
    input: TypeVarId,
    output: TypeVarId,
    request: TypeVarId,
) -> Result<RuleSelection, RegistrationError> {
    register_and_select(sub, table, records, rules, &[input], output, request)
}

/// Arguments are explicit: a unary tuple argument is not a multiargument call.
/// Two or more arguments use a tuple of states and a tuple input validator.
pub fn register_and_select(
    sub: &Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    rules: &[Scheme],
    inputs: &[TypeVarId],
    output: TypeVarId,
    request: TypeVarId,
) -> Result<RuleSelection, RegistrationError> {
    register_and_select_with_companions(
        sub,
        table,
        records,
        rules,
        &inputs
            .iter()
            .copied()
            .map(UnravelArgument::Value)
            .collect::<Vec<_>>(),
        output,
        request,
    )
}

/// Higher-order rules receive one leading companion record (`Unraveller`) per
/// callback, in forward-argument order, then the ordinary grouped value states
/// and output request. Explicit packages must be concrete; inferred packages
/// specialize independently for each rule from forward types and the request.
/// This registers evidence; it neither chooses callback inverses nor executes
/// a rule. Prefixes use ordinary function application, with no function names.
pub fn register_and_select_with_companions(
    sub: &Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    rules: &[Scheme],
    arguments: &[UnravelArgument],
    output: TypeVarId,
    request: TypeVarId,
) -> Result<RuleSelection, RegistrationError> {
    let mut base = sub.clone();
    let mut parameters = Vec::new();
    let mut inputs = Vec::new();
    for (index, arg) in arguments.iter().enumerate() {
        match arg {
            UnravelArgument::Value(ty) => inputs.push(*ty),
            UnravelArgument::InferredCallback(forward) => {
                parameters.push((index, *forward, None));
            }
            UnravelArgument::Callback { forward, companion } => {
                check_companion(&mut base, table, records, index, *forward, *companion, false).map_err(
                    |message| RegistrationError {
                        rule: None,
                        message,
                    },
                )?;
                parameters.push((index, *forward, Some(*companion)));
            }
        }
    }
    if inputs.is_empty() {
        return Err(RegistrationError {
            rule: None,
            message: "an unravel call requires at least one editable value argument".into(),
        });
    }
    let states: Vec<_> = inputs
        .iter()
        .map(|&input| feed(&mut base, input))
        .collect();
    let group = |sub: &mut Substitution, types: &[TypeVarId]| {
        if types.len() == 1 {
            types[0]
        } else {
            sub.fresh_bound(Structure::Tuple(types.to_vec()))
        }
    };
    let input = group(&mut base, &inputs);
    let expected_state = group(&mut base, &states);
    if ![input, output, request]
        .into_iter()
        .all(|t| closed(&mut base, t))
    {
        return Err(RegistrationError {
            rule: None,
            message: "forward and request types must be known before unravel dispatch".into(),
        });
    }
    let mut registered = Vec::with_capacity(rules.len());
    let mut selected: Option<SelectedRule> = None;
    for (index, scheme) in rules.iter().enumerate() {
        let contract = register(
            &base,
            table,
            records,
            scheme,
            input,
            output,
            expected_state,
            inputs.len(),
            &parameters,
        )
        .map_err(|message| RegistrationError {
            rule: Some(index),
            message,
        })?;
        let mut matched = contract.substitution.clone();
        let exact = predicate::same(&mut matched, contract.output_constraint, request);
        // The request is closed, and only fresh rule variables can be solved.
        if unify(&mut matched, contract.output_constraint, request).is_ok() {
            let dictionaries = contract
                .obligations
                .iter()
                .map(|(ty, interface)| {
                    complete(&mut matched, table, &HashMap::new(), interface, *ty)
                })
                .collect::<Result<Vec<_>, _>>();
            if let Ok(rule_dictionaries) = dictionaries {
                let evidence = validators(
                    &mut matched,
                    table,
                    &HashMap::new(),
                    input,
                    output,
                    contract.input_constraint,
                    contract.output_constraint,
                );
                let callbacks = contract
                    .callbacks
                    .iter()
                    .map(|callback| {
                        let forward = parameters
                            .iter()
                            .find(|(index, _, _)| *index == callback.argument)
                            .map(|(_, forward, _)| *forward)
                            .expect("a callback contract has a callback argument");
                        check_companion(
                            &mut matched,
                            table,
                            records,
                            callback.argument,
                            forward,
                            callback.companion,
                            false,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>();
                if let (Ok((input_validation, output_validation)), Ok(callbacks)) =
                    (evidence, callbacks)
                {
                    if selected.is_none() {
                        selected = Some(SelectedRule {
                            plain: contract.plain,
                            index,
                            exact,
                            substitution: matched,
                            input_constraint: contract.input_constraint,
                            output_constraint: contract.output_constraint,
                            rule_dictionaries,
                            input_validation,
                            output_validation,
                            callbacks,
                        });
                    }
                }
            }
        }
        registered.push(contract);
    }
    Ok(RuleSelection {
        registered,
        selected,
    })
}

#[allow(clippy::too_many_arguments)]
fn register(
    sub: &Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    scheme: &Scheme,
    input: TypeVarId,
    output: TypeVarId,
    expected_state: TypeVarId,
    arity: usize,
    parameters: &[(usize, TypeVarId, Option<TypeVarId>)],
) -> Result<RegisteredRule, String> {
    let mut sub = sub.clone();
    let (rule_type, obligations) = instantiate(&mut sub, scheme);
    let mut body = rule_type;
    let mut callbacks = Vec::new();
    for &(argument, forward, companion) in parameters {
        let Some(Structure::Fn(parameter, rest)) = sub.head_normal(body) else {
            return Err("unravel rule must accept its callback companions first".into());
        };
        // A rule may take a callback as the plain function. It then gets the
        // forward function only, and the callback needs no reverse rule.
        if companion.is_none() && matches!(sub.head_normal(parameter), Some(Structure::Fn(..))) {
            unify(&mut sub, parameter, forward)
                .map_err(|_| format!("callback type mismatch for argument {argument}"))?;
            body = rest;
            continue;
        }
        if let Some(companion) = companion {
            unify(&mut sub, parameter, companion)
                .map_err(|_| format!("incompatible unravel companion for argument {argument}"))?;
        }
        let Some((package_forward, _)) = companion_fields(&mut sub, records, parameter) else {
            return Err("unravel rule must accept a companion for each inferred callback; use explicit callback registration to disambiguate positions".into());
        };
        unify(&mut sub, package_forward, forward)
            .map_err(|_| format!("incompatible unravel companion for argument {argument}"))?;
        callbacks.push((argument, forward, parameter));
        body = rest;
    }
    let Some(Structure::Fn(state, rest)) = sub.head_normal(body) else {
        return Err("unravel rule must accept a Feed state and an output constraint".into());
    };
    let Some(Structure::Fn(output_constraint, result)) = sub.head_normal(rest) else {
        return Err("unravel rule must accept an output constraint as its second argument".into());
    };
    let Some(Structure::App(head, args)) = sub.head_normal(result) else {
        return Err("unravel rule must return Unravelled sIn".into());
    };
    if head != Ref::Builtin("Unravelled".into()) || args.len() != 1 {
        return Err("unravel rule must return Unravelled sIn".into());
    }
    let input_constraint = args[0];
    // One input: the plain value. Several: a tuple of plain values, or a
    // tuple of feeds when the rule wants to see which inputs are pinned.
    let plain = if arity == 1 {
        unify(&mut sub, state, input)
            .map_err(|_| "a rule with one input takes its value, not a feed".to_string())?;
        true
    } else {
        // Decide by how the rule is written, before unifying: a type
        // variable would unify with a feed as readily as with a value.
        let written_as_feeds = match sub.head_normal(state) {
            Some(Structure::Tuple(parts)) => parts.iter().all(|part| is_feed(&mut sub, *part)),
            // Not written out at all (a rule that ignores its inputs).
            None => true,
            _ => false,
        };
        let wanted = if written_as_feeds { expected_state } else { input };
        unify(&mut sub, state, wanted).map_err(|_| {
            "rule input must be a tuple with one value, or one `Feed a`, per forward argument"
                .to_string()
        })?;
        !written_as_feeds
    };
    // After fixing forward types, request types must determine the remaining
    // polymorphism. Never choose an upstream sensitivity by instance search.
    let request_vars: HashSet<_> = free_vars(&mut sub, output_constraint).into_iter().collect();
    for (argument, forward, companion) in callbacks.iter() {
        let explicit = parameters
            .iter()
            .find(|(index, _, _)| index == argument)
            .and_then(|(_, _, explicit)| *explicit);
        if explicit.is_none() {
            if let Some((_, unravel)) = companion_fields(&mut sub, records, *companion) {
                default_callback_requests(&mut sub, *forward, Some(unravel), &request_vars)?;
            }
        }
    }
    if std::iter::once(rule_type)
        .chain(obligations.iter().map(|(ty, _)| *ty))
        .flat_map(|t| free_vars(&mut sub, t))
        .any(|v| !request_vars.contains(&v))
    {
        return Err(
            "rule has type variables not determined by the forward input and incoming request"
                .into(),
        );
    }
    let mut given: HashMap<_, HashSet<_>> = HashMap::new();
    for (ty, interface) in &obligations {
        if closed(&mut sub, *ty) {
            complete(&mut sub, table, &HashMap::new(), interface, *ty)?;
        } else {
            given
                .entry(sub.find(*ty))
                .or_default()
                .insert(interface.clone());
        }
    }
    // Validate only after forward/state specialization and the determinacy
    // check. Generic request evidence remains conditional until selection.
    let callbacks = callbacks
        .into_iter()
        .map(|(argument, forward, companion)| {
            check_companion(&mut sub, table, records, argument, forward, companion, true)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Validation is a protocol requirement, even when the rule's own body
    // does not call fits. Generic requirements remain conditional until
    // the incoming request fixes their types; concrete missing instances fail.
    let in_pair = predicate::pack(&mut sub, vec![input_constraint, input]);
    let out_pair = predicate::pack(&mut sub, vec![output_constraint, output]);
    let input_validation = resolve(&mut sub, table, &given, "Constriction", in_pair)
        .map_err(|e| format!("input validator: {e:?}"))?;
    let output_validation = resolve(&mut sub, table, &given, "Constriction", out_pair)
        .map_err(|e| format!("output validator: {e:?}"))?;
    Ok(RegisteredRule {
        plain,
        substitution: sub,
        rule_type,
        input_constraint,
        output_constraint,
        input_validation,
        output_validation,
        callbacks,
        obligations,
    })
}

// Only unconstrained input-request variables of inferred companions receive the
// generated exact default. Explicit companions and declared request shapes win.
fn default_callback_requests(
    sub: &mut Substitution,
    mut forward: TypeVarId,
    unravel: Option<TypeVarId>,
    determined: &HashSet<TypeVarId>,
) -> Result<(), String> {
    let Some(Structure::Fn(_, rest)) = unravel.and_then(|ty| sub.head_normal(ty)) else {
        return Ok(());
    };
    let Some(Structure::Fn(_, result)) = sub.head_normal(rest) else {
        return Ok(());
    };
    let Some(Structure::App(head, requests)) = sub.head_normal(result) else {
        return Ok(());
    };
    if head != Ref::Builtin("Unravelled".into()) || requests.len() != 1 {
        return Ok(());
    }
    let mut inputs = Vec::new();
    while let Some(Structure::Fn(input, rest)) = sub.head_normal(forward) {
        inputs.push(input);
        forward = rest;
    }
    let exact = inputs
        .iter()
        .map(|&input| sub.fresh_bound(Structure::App(Ref::Builtin("Maybe".into()), vec![input])))
        .collect::<Vec<_>>();
    let request = requests[0];
    if sub.head_normal(request).is_none()
        && !determined.contains(&sub.find(request))
        && !exact.is_empty()
    {
        let default = if exact.len() == 1 {
            exact[0]
        } else {
            sub.fresh_bound(Structure::Tuple(exact))
        };
        unify(sub, request, default)
            .map_err(|_| "incompatible generated callback request".to_string())?;
    } else if let Some(Structure::Tuple(parts)) = sub.head_normal(request) {
        if parts.len() == exact.len() {
            for (part, default) in parts.into_iter().zip(exact) {
                if sub.head_normal(part).is_none() && !determined.contains(&sub.find(part)) {
                    unify(sub, part, default)
                        .map_err(|_| "incompatible generated callback request".to_string())?;
                }
            }
        }
    }
    Ok(())
}

fn check_companion(
    sub: &mut Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    argument: usize,
    forward: TypeVarId,
    companion: TypeVarId,
    generic: bool,
) -> Result<CallbackContract, String> {
    if !closed(sub, forward) || (!generic && !closed(sub, companion)) {
        return Err("callback and companion types must be known before unravel dispatch".into());
    }
    let Some((companion_forward, companion_unravel)) = companion_fields(sub, records, companion)
    else {
        return Err(
            "a companion must be a record with exactly forward and unravel fields, such as Unraveller"
                .into(),
        );
    };
    if !predicate::same(sub, companion_forward, forward) {
        return Err("companion forward type does not match the callback argument".into());
    }
    let Some(Structure::Fn(state, rest)) = sub.head_normal(companion_unravel) else {
        return Err("companion unravel field must accept the callback's inputs".into());
    };
    // The callback's own type says how many arguments one call takes.
    let mut arity = 0;
    let mut rest_of_forward = forward;
    while let Some(Structure::Fn(_, more)) = sub.head_normal(rest_of_forward) {
        arity += 1;
        rest_of_forward = more;
    }
    if arity == 0 {
        return Err("a callback must be a function".into());
    }
    let mut output = forward;
    let mut inputs = Vec::with_capacity(arity);
    let mut states = Vec::with_capacity(arity);
    for _ in 0..arity {
        let Some(Structure::Fn(input, rest)) = sub.head_normal(output) else {
            return Err("companion feed arity exceeds the callback's arguments".into());
        };
        if matches!(sub.head_normal(input), Some(Structure::Fn(..))) {
            return Err("callbacks that accept functions are not supported yet".into());
        }
        inputs.push(input);
        states.push(feed(sub, input));
        output = rest;
    }
    if matches!(sub.head_normal(output), Some(Structure::Fn(..))) {
        return Err("companion must cover every argument and return a non-function result".into());
    }
    let (input, expected) = if arity == 1 {
        (inputs[0], states[0])
    } else {
        (
            sub.fresh_bound(Structure::Tuple(inputs)),
            sub.fresh_bound(Structure::Tuple(states)),
        )
    };
    // One argument: the plain value. Several: plain values or feeds.
    let plain = if arity == 1 {
        if !predicate::same(sub, state, input) {
            return Err("a companion for one argument takes its value, not a feed".into());
        }
        true
    } else if predicate::same(sub, state, expected) {
        false
    } else if predicate::same(sub, state, input) {
        true
    } else {
        return Err("companion inputs must match its forward arguments in order".into());
    };
    let Some(Structure::Fn(output_constraint, result)) = sub.head_normal(rest) else {
        return Err("companion unravel field must accept an output constraint".into());
    };
    let Some(Structure::App(head, args)) = sub.head_normal(result) else {
        return Err("companion unravel field must return Unravelled sIn".into());
    };
    if head != Ref::Builtin("Unravelled".into()) || args.len() != 1 {
        return Err("companion unravel field must return Unravelled sIn".into());
    }
    let input_constraint = args[0];
    if arity > 1
        && !matches!(sub.head_normal(input_constraint), Some(Structure::Tuple(ref requests)) if requests.len() == arity)
    {
        return Err("companion must return one request per callback argument".into());
    }
    let (input_validation, output_validation) = if generic {
        let input_pair = predicate::pack(sub, vec![input_constraint, input]);
        let output_pair = predicate::pack(sub, vec![output_constraint, output]);
        (
            resolve(sub, table, &HashMap::new(), "Constriction", input_pair)
                .map_err(|e| format!("callback input validator: {e:?}"))?,
            resolve(sub, table, &HashMap::new(), "Constriction", output_pair)
                .map_err(|e| format!("callback output validator: {e:?}"))?,
        )
    } else {
        validators(
            sub,
            table,
            &HashMap::new(),
            input,
            output,
            input_constraint,
            output_constraint,
        )?
    };
    Ok(CallbackContract {
        plain,
        argument,
        arity,
        companion,
        input_constraint,
        output_constraint,
        input_validation,
        output_validation,
    })
}
fn validators(
    sub: &mut Substitution,
    table: &InstanceTable,
    given: &HashMap<TypeVarId, HashSet<String>>,
    input: TypeVarId,
    output: TypeVarId,
    s_in: TypeVarId,
    s_out: TypeVarId,
) -> Result<(Evidence, Evidence), String> {
    let in_pair = predicate::pack(sub, vec![s_in, input]);
    let out_pair = predicate::pack(sub, vec![s_out, output]);
    Ok((
        complete(sub, table, given, "Constriction", in_pair)?,
        complete(sub, table, given, "Constriction", out_pair)?,
    ))
}
fn complete(
    sub: &mut Substitution,
    table: &InstanceTable,
    given: &HashMap<TypeVarId, HashSet<String>>,
    interface: &str,
    ty: TypeVarId,
) -> Result<Evidence, String> {
    match resolve(sub, table, given, interface, ty) {
        Ok(evidence) if evidence.residuals().is_empty() => Ok(evidence),
        _ => Err(format!(
            "missing {interface} evidence for {}",
            print_type(sub, ty)
        )),
    }
}
fn closed(sub: &mut Substitution, ty: TypeVarId) -> bool {
    match sub.head_normal(ty) {
        Some(s) => structure_children(&s).into_iter().all(|t| closed(sub, t)),
        None => false,
    }
}
