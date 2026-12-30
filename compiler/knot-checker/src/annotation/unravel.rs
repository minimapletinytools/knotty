//! Ordered unravel-rule registration at a known forward specialization.
//! Each rule owns an isolated type arena: selection never refines caller types
//! or another candidate. Evidence is retained in that arena for typed companions.
use crate::{
    interface::instance::{resolve, Evidence, InstanceTable, ReduceError},
    predicate,
    print::print_type,
    record::RecordTable,
    solve::{free_vars, instantiate},
    ty::{Scheme, Structure},
    unify::{structure_children, unify},
    var::{Substitution, TypeVarId},
};
use crate::interface::relation;
use knot_canonical::ast::{CType, Ref};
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
    /// The contract of each unravel that applies to the call, in annotation
    /// order.
    pub registered: Vec<RegisteredRule>,
    pub selected: Option<SelectedRule>,
    /// The index of each unravel that does not apply to the call whatever
    /// the request, with the reason.
    pub inapplicable: Vec<(usize, String)>,
}
/// The reason that `register` returns no contract for an unravel.
enum Unregistered {
    /// The unravel breaks the protocol of unravels. The selection fails with
    /// this message.
    Malformed(String),
    /// The unravel is well formed and does not apply to the forward types of
    /// the call. The selection goes on with the next unravel.
    Inapplicable(String),
}
impl From<String> for Unregistered {
    fn from(message: String) -> Self {
        Unregistered::Malformed(message)
    }
}
impl From<&str> for Unregistered {
    fn from(message: &str) -> Self {
        Unregistered::Malformed(message.into())
    }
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
/// malformed contracts are registration errors. `select_converted` searches the
/// declared conversions for a call where this selects no rule.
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
    let mut inapplicable = Vec::new();
    let mut selected: Option<SelectedRule> = None;
    for (index, scheme) in rules.iter().enumerate() {
        let contract = match register(
            &base,
            table,
            records,
            scheme,
            input,
            output,
            expected_state,
            inputs.len(),
            &parameters,
        ) {
            Ok(contract) => contract,
            Err(Unregistered::Inapplicable(reason)) => {
                inapplicable.push((index, reason));
                continue;
            }
            Err(Unregistered::Malformed(message)) => {
                return Err(RegistrationError {
                    rule: Some(index),
                    message,
                })
            }
        };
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
        inapplicable,
    })
}

/// A direction of the declared conversions of requests (unravel-design.md
/// §5, "Conversions"). Each is a class of the Prelude with one method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    /// `FromSensitivity s t`: a request of the type `Sensitivity t` becomes
    /// one of the type `s`.
    FromSensitivity,
    /// `ToSensitivity s t`: a request of the type `s` becomes one of the type
    /// `Sensitivity t`.
    ToSensitivity,
}

impl Conversion {
    /// The name of the class that declares the conversions of this direction.
    pub fn interface(self) -> &'static str {
        match self {
            Conversion::FromSensitivity => "FromSensitivity",
            Conversion::ToSensitivity => "ToSensitivity",
        }
    }

    /// The name of the method of `interface` that converts a request.
    pub fn method(self) -> &'static str {
        match self {
            Conversion::FromSensitivity => "fromSensitivity",
            Conversion::ToSensitivity => "toSensitivity",
        }
    }
}

/// An unravel that takes the request of a call after one declared conversion.
#[derive(Debug)]
pub struct ConvertedRule {
    pub conversion: Conversion,
    /// The type of the converted request, in `selected.substitution`.
    pub request: TypeVarId,
    pub selected: SelectedRule,
}

/// Selects the unravel of `rules` that takes `request` after one declared
/// conversion, for a call where no unravel takes `request` itself
/// (`register_and_select` selected none). The arguments are those of
/// `register_and_select`.
///
/// A request of the type `Sensitivity t` goes through the `FromSensitivity`
/// instances whose second argument matches `t`, in the order of their
/// declaration. Any other request goes through the `ToSensitivity` instances
/// whose first argument matches its type. The first instance whose converted
/// type an unravel takes gives the answer, and the unravels of one instance
/// are tried in annotation order. An instance is passed over when the
/// matched argument does not fix every variable of its other argument, or
/// when its context has no evidence.
///
/// This reads the instance table and solves variables of the unravels only:
/// it never refines a type of the caller, and type inference never runs it.
pub fn select_converted(
    sub: &Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    rules: &[Scheme],
    inputs: &[TypeVarId],
    output: TypeVarId,
    request: TypeVarId,
) -> Result<Option<ConvertedRule>, RegistrationError> {
    let arguments: Vec<_> = inputs.iter().copied().map(UnravelArgument::Value).collect();
    select_converted_with_companions(sub, table, records, rules, &arguments, output, request)
}

/// `select_converted` for a call with callback arguments: the arguments are
/// those of `register_and_select_with_companions`, which selected no unravel
/// for `request` itself.
pub fn select_converted_with_companions(
    sub: &Substitution,
    table: &InstanceTable,
    records: &RecordTable,
    rules: &[Scheme],
    arguments: &[UnravelArgument],
    output: TypeVarId,
    request: TypeVarId,
) -> Result<Option<ConvertedRule>, RegistrationError> {
    let family = knot_canonical::derived::family_ref();
    let mut base = sub.clone();
    let (conversion, known) = match base.head_normal(request) {
        Some(Structure::App(head, args)) if head == family && args.len() == 1 => {
            (Conversion::FromSensitivity, args[0])
        }
        _ => (Conversion::ToSensitivity, request),
    };
    for instance in table.relations_in_order(conversion.interface()) {
        let [constriction, value] = instance.targets.as_slice() else {
            continue;
        };
        let (pattern, other) = match conversion {
            Conversion::FromSensitivity => (value, constriction),
            Conversion::ToSensitivity => (constriction, value),
        };
        let mut sub = base.clone();
        let Some(vars) = relation::matches(&mut sub, std::slice::from_ref(pattern), &[known])
        else {
            continue;
        };
        if !pattern_variables(other).iter().all(|v| vars.contains_key(*v)) {
            continue;
        }
        let other = relation::instantiate(&mut sub, other, &vars);
        let (constriction, converted) = match conversion {
            Conversion::FromSensitivity => (other, other),
            Conversion::ToSensitivity => (
                known,
                sub.fresh_bound(Structure::App(family.clone(), vec![other])),
            ),
        };
        let value = match conversion {
            Conversion::FromSensitivity => known,
            Conversion::ToSensitivity => other,
        };
        let predicate = predicate::pack(&mut sub, vec![constriction, value]);
        if complete(&mut sub, table, &HashMap::new(), conversion.interface(), predicate).is_err() {
            continue;
        }
        let selection = register_and_select_with_companions(
            &sub, table, records, rules, arguments, output, converted,
        )?;
        if let Some(selected) = selection.selected {
            return Ok(Some(ConvertedRule {
                conversion,
                request: converted,
                selected,
            }));
        }
    }
    Ok(None)
}

/// The names of the type variables of the instance pattern `ty`.
fn pattern_variables(ty: &CType) -> Vec<&String> {
    match ty {
        CType::Var(name) => vec![name],
        CType::Named(_, args) | CType::Tuple(args) | CType::VarApp(_, args) => {
            args.iter().flat_map(pattern_variables).collect()
        }
        CType::Fn(from, to) => {
            let mut names = pattern_variables(from);
            names.extend(pattern_variables(to));
            names
        }
        CType::Unit => vec![],
    }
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
) -> Result<RegisteredRule, Unregistered> {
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
        // `Feed.pinned` is a `Sensitivity` request.
        if let (true, Some(Structure::Tuple(parts))) = (written_as_feeds, sub.head_normal(state)) {
            let inputs = match sub.head_normal(input) {
                Some(Structure::Tuple(inputs)) if inputs.len() == parts.len() => inputs,
                _ => vec![],
            };
            for ty in inputs {
                if closed(&mut sub, ty) {
                    if let Err(error) = complete(&mut sub, table, &HashMap::new(), "Sensitive", ty) {
                        return Err(Unregistered::Inapplicable(format!(
                            "the unravel takes a Feed of an input whose type has no Sensitivity: {error}"
                        )));
                    }
                }
            }
        }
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
                default_callback_requests(&mut sub, table, *forward, Some(unravel), &request_vars)?;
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
// generated default. Explicit companions and declared request shapes win.
//
// | Type of an argument `a` of the callback | Default request for the argument |
// | --- | --- |
// | has a `Sensitivity` instance | `Sensitivity a` |
// | any other | none: the unravel does not apply to the call (`Unregistered::Inapplicable`), and the reason names the type |
//
// A callback of several arguments gets the tuple of the defaults of its
// arguments.
fn default_callback_requests(
    sub: &mut Substitution,
    table: &InstanceTable,
    mut forward: TypeVarId,
    unravel: Option<TypeVarId>,
    determined: &HashSet<TypeVarId>,
) -> Result<(), Unregistered> {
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
    let request = requests[0];
    let open = |sub: &mut Substitution, ty: TypeVarId| {
        sub.head_normal(ty).is_none() && !determined.contains(&sub.find(ty))
    };
    // The request variable of each argument that takes the default.
    let targets = if open(sub, request) {
        match inputs.as_slice() {
            [] => return Ok(()),
            [_] => vec![request],
            inputs => {
                let parts = inputs.iter().map(|_| sub.fresh_unbound()).collect::<Vec<_>>();
                let tuple = sub.fresh_bound(Structure::Tuple(parts.clone()));
                unify(sub, request, tuple)
                    .map_err(|_| "incompatible generated callback request".to_string())?;
                parts
            }
        }
    } else {
        match sub.head_normal(request) {
            Some(Structure::Tuple(parts)) if parts.len() == inputs.len() => parts,
            _ => return Ok(()),
        }
    };
    for (part, input) in targets.into_iter().zip(inputs) {
        if !open(sub, part) {
            continue;
        }
        let Some(default) = sensitivity_request(sub, table, input) else {
            return Err(Unregistered::Inapplicable(format!(
                "the companion of a callback returns a Sensitivity request for each argument, and the argument type {} has no Sensitivity instance",
                print_type(sub, input)
            )));
        };
        unify(sub, part, default)
            .map_err(|_| "incompatible generated callback request".to_string())?;
    }
    Ok(())
}

/// `Sensitivity input`, where `input` is a closed type with a `Sensitivity`
/// instance: the instance of `Constriction (Sensitivity input) input`
/// resolves with nothing left over.
fn sensitivity_request(
    sub: &mut Substitution,
    table: &InstanceTable,
    input: TypeVarId,
) -> Option<TypeVarId> {
    if !closed(sub, input) {
        return None;
    }
    let mut scratch = sub.clone();
    let request = scratch.fresh_bound(Structure::App(
        knot_canonical::derived::family_ref(),
        vec![input],
    ));
    let pair = predicate::pack(&mut scratch, vec![request, input]);
    complete(&mut scratch, table, &HashMap::new(), "Constriction", pair).ok()?;
    Some(sub.fresh_bound(Structure::App(
        knot_canonical::derived::family_ref(),
        vec![input],
    )))
}

/// True if the instance `ToSensitivity request value` resolves with nothing
/// left over, for the closed types `request` and `value` of `sub`: a program
/// can call `toSensitivity` on a request of the type `request` for a
/// `Sensitivity value`. The function makes new types in `sub`, so a caller
/// that keeps `sub` passes a copy.
pub fn converts_to_sensitivity(
    sub: &mut Substitution,
    table: &InstanceTable,
    request: TypeVarId,
    value: TypeVarId,
) -> bool {
    if !closed(sub, request) || !closed(sub, value) {
        return false;
    }
    let pair = predicate::pack(sub, vec![request, value]);
    complete(sub, table, &HashMap::new(), "ToSensitivity", pair).is_ok()
}

/// True if the instance `Default value` resolves with nothing left over, for
/// the closed type `value` of `sub`: `default` has a value of the type. False
/// for a type with a type variable. `table` holds the instances to search. An
/// instance with a context resolves where its context does, and a tuple where
/// each of its elements does.
pub fn has_default(sub: &mut Substitution, table: &InstanceTable, value: TypeVarId) -> bool {
    closed(sub, value) && complete(sub, table, &HashMap::new(), "Default", value).is_ok()
}

/// True if the instance `Eq value` resolves with nothing left over, for the
/// closed type `value` of `sub`: a program can compare two values of the type
/// with `==`. False for a type with a type variable.
pub fn has_equality(sub: &mut Substitution, table: &InstanceTable, value: TypeVarId) -> bool {
    closed(sub, value) && complete(sub, table, &HashMap::new(), "Eq", value).is_ok()
}

/// The constraint that keeps the instance `Constriction request value` from
/// resolving, as source text, or `None` if the instance resolves: `Eq Shape`
/// for `Constriction (Maybe Shape) Shape`. `missing_conversion` describes
/// how the function finds the constraint and what it does to `sub`.
pub fn missing_constriction(
    sub: &mut Substitution,
    table: &InstanceTable,
    request: TypeVarId,
    value: TypeVarId,
) -> Option<String> {
    missing_constraint(sub, table, "Constriction", &[request, value], 0)
}

/// The constraint that keeps the instance `interface request value` of
/// `conversion` from resolving, as source text, or `None` if the instance
/// resolves. `request` and `value` are closed types of `sub`.
///
/// Where an instance matches the two types, the answer is the first
/// constraint of its context that does not resolve, found in the same way:
/// for `FromSensitivity (Maybe (Float, Shape)) (Float, Shape)` it is
/// `FromSensitivity (Maybe Shape) Shape`, the instance that a program can
/// declare. Where no instance matches, the answer is the constraint itself.
/// The function makes new types in `sub`, so a caller that keeps `sub` passes
/// a copy.
pub fn missing_conversion(
    sub: &mut Substitution,
    table: &InstanceTable,
    conversion: Conversion,
    request: TypeVarId,
    value: TypeVarId,
) -> Option<String> {
    missing_constraint(sub, table, conversion.interface(), &[request, value], 0)
}

/// `missing_conversion` for the constraint `interface args`. `depth` counts
/// the instances between this constraint and the one that the caller asked
/// about.
fn missing_constraint(
    sub: &mut Substitution,
    table: &InstanceTable,
    interface: &str,
    args: &[TypeVarId],
    depth: usize,
) -> Option<String> {
    let pair = predicate::pack(sub, args.to_vec());
    if complete(sub, table, &HashMap::new(), interface, pair).is_ok() {
        return None;
    }
    // The constraint as source text: an applied type goes in parentheses.
    let written = |sub: &Substitution| {
        let mut sub = sub.clone();
        let mut text = interface.to_string();
        for arg in args {
            let compound = match sub.head_normal(*arg) {
                Some(Structure::App(_, held) | Structure::Ctor(_, held)) => !held.is_empty(),
                Some(Structure::Fn(..)) => true,
                _ => false,
            };
            let ty = print_type(&mut sub, *arg);
            text.push_str(&if compound { format!(" ({ty})") } else { format!(" {ty}") });
        }
        text
    };
    if depth >= 32 {
        return Some(written(sub));
    }
    for instance in table.relations_in_order(interface) {
        if instance.targets.len() != args.len() {
            continue;
        }
        let mut scratch = sub.clone();
        let Some(vars) = relation::matches(&mut scratch, &instance.targets, args) else {
            continue;
        };
        *sub = scratch;
        for constraint in &instance.context {
            if !constraint.args.iter().all(|ty| pattern_variables(ty).iter().all(|v| vars.contains_key(*v))) {
                continue;
            }
            let held: Vec<_> =
                constraint.args.iter().map(|ty| relation::instantiate(sub, ty, &vars)).collect();
            if let Some(missing) =
                missing_constraint(sub, table, &constraint.interface, &held, depth + 1)
            {
                return Some(missing);
            }
        }
        break;
    }
    Some(written(sub))
}

/// The type of the request that each unravel of `rules` takes, as source
/// text and in annotation order, without repeats: the last parameter of the
/// unravel. A type variable of the unravel has the name that `print_type`
/// gives it.
pub fn taken_requests(sub: &Substitution, rules: &[Scheme]) -> Vec<String> {
    let mut taken = Vec::new();
    for scheme in rules {
        let mut sub = sub.clone();
        let (mut ty, _) = instantiate(&mut sub, scheme);
        let mut last = None;
        while let Some(Structure::Fn(parameter, rest)) = sub.head_normal(ty) {
            last = Some(parameter);
            ty = rest;
        }
        let Some(last) = last else { continue };
        let text = print_type(&mut sub, last);
        if !taken.contains(&text) {
            taken.push(text);
        }
    }
    taken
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
        Err(ReduceError::NoDerivedInstance { interface, ty, reason }) => Err(format!(
            "missing {interface} evidence for {}: {reason}",
            print_type(sub, ty)
        )),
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
