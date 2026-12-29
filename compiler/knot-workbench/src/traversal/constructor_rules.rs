//! Constructor policies use the same checked contracts and execution as calls.
use super::*;

/// An ordinary unravel rule attached to a constructor. Multiple entries keep
/// registration order. Source-level attachment syntax is still deferred.
#[derive(Clone, Debug)]
pub struct ConstructorRule {
    pub constructor: GlobalName,
    pub expression: String,
}

impl Walker<'_> {
    pub(super) fn register_constructor_rules(&mut self) -> Result<(), EditError> {
        for rule in self.constructor_rules {
            let arity = self.constructor_arity(&rule.constructor)?;
            if arity == 0 {
                return unsupported(
                    "constructor rules require fields; nullary values use materialization",
                );
            }
            self.probes.declarations.clear();
            let source = format!("rule =\n{}", indent(&rule.expression));
            let checked = self.probes.check(&source)?;
            let scheme = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel("rule".into()))
                .unwrap();
            let mut sub = checked.substitution.clone();
            let Some(knot_checker::ty::Structure::Fn(state, _)) = sub.head_normal(scheme.ty) else {
                return unsupported("constructor rule needs field feeds");
            };
            // One field: its plain value. Several: plain values or feeds.
            let plain = arity == 1 || !valid_feed_shape(&mut sub, state, arity);
            let feeds = (0..arity).map(|i| format!("feed{i}")).collect::<Vec<_>>();
            let values = feeds
                .iter()
                .map(|f| if plain { f.clone() } else { format!("{f}.value") })
                .collect::<Vec<_>>();
            let requests = (0..arity)
                .map(|i| format!("request{i}"))
                .collect::<Vec<_>>();
            let value = if rule.constructor.module == ["Prelude"] && rule.constructor.name == ":" {
                format!("({} : {})", values[0], values[1])
            } else {
                format!(
                    "({} {})",
                    global_source(&rule.constructor),
                    values.join(" ")
                )
            };
            let checks = requests
                .iter()
                .zip(&values)
                .map(|(r, v)| format!("fits {r} {v}"))
                .collect::<Vec<_>>()
                .join(" && ");
            self.probes.check(&format!("{source}validate {} request = case rule {} request of\n  Snag -> True\n  Splice -> True\n  Unravel ({}) -> fits request {value} && {checks}\n", group(&feeds), group(&feeds), group(&requests)))?;
        }
        Ok(())
    }

    pub(super) fn select_constructor_rule(
        &mut self,
        site: &Site,
        constructor: &GlobalName,
        args: &[Site],
        request_ty: &Ty,
    ) -> Result<Option<(String, Ty)>, EditError> {
        let mut rules = self
            .constructor_rules
            .iter()
            .filter(|rule| &rule.constructor == constructor)
            .map(|rule| rule.expression.clone())
            .collect::<Vec<_>>();
        if rules.is_empty() {
            return Ok(None);
        }
        // A polymorphic constructor can have rules for distinct concrete field
        // types. Filter only forward-specialization mismatches before dispatch.
        let feeds = args
            .iter()
            .map(|a| Ty::feed(a.ty.as_ref().unwrap()).source())
            .collect::<Vec<_>>();
        let plain = args
            .iter()
            .map(|a| a.ty.as_ref().unwrap().source())
            .collect::<Vec<_>>();
        let mut declarations = format!(
            "states :: {}\nstates = undefined\nvalues :: {}\nvalues = undefined\n",
            group(&feeds),
            group(&plain)
        );
        for (i, rule) in rules.iter().enumerate() {
            declarations.push_str(&format!("rule{i} =\n{}", indent(rule)));
        }
        self.probes.declarations.clear();
        let checked = self.probes.check(&declarations)?;
        let states = checked
            .schemes
            .get(&knot_checker::solve::SchemeKey::TopLevel("states".into()))
            .unwrap()
            .ty;
        let values = checked
            .schemes
            .get(&knot_checker::solve::SchemeKey::TopLevel("values".into()))
            .unwrap()
            .ty;
        rules = rules
            .into_iter()
            .enumerate()
            .filter_map(|(i, rule)| {
                let scheme = checked
                    .schemes
                    .get(&knot_checker::solve::SchemeKey::TopLevel(format!(
                        "rule{i}"
                    )))
                    .unwrap();
                let mut sub = checked.substitution.clone();
                let (ty, _) = knot_checker::solve::instantiate(&mut sub, scheme);
                let Some(knot_checker::ty::Structure::Fn(state, _)) = sub.head_normal(ty) else {
                    return Some(rule);
                };
                // Keep a rule whose inputs match this specialization, as
                // plain values or (for several fields) as feeds.
                let mut as_values = sub.clone();
                if knot_checker::unify::unify(&mut as_values, state, values).is_ok()
                    || (args.len() > 1
                        && knot_checker::unify::unify(&mut sub, state, states).is_ok())
                {
                    Some(rule)
                } else {
                    None
                }
            })
            .collect();
        if rules.is_empty() {
            return Ok(None);
        }
        self.select_field_rule(site, args, request_ty, &rules)?
            .map(Some)
            .ok_or_else(|| EditError::Unsupported("no compatible unravel annotation".into()))
    }

    pub(super) fn select_list_rule(
        &mut self,
        site: &Site,
        constructor: &GlobalName,
        args: &[Site],
        request: &Ty,
    ) -> Result<Option<(String, Ty)>, EditError> {
        if constructor.module != ["Prelude"] || constructor.name != ":" {
            return Ok(None);
        }
        self.select_field_rule(site, args, request, &["Prelude.unravelListCons".into()])
    }

    pub(super) fn select_field_rule(
        &mut self,
        site: &Site,
        args: &[Site],
        request_ty: &Ty,
        rules: &[String],
    ) -> Result<Option<(String, Ty)>, EditError> {
        let output = site
            .ty
            .as_ref()
            .ok_or_else(|| EditError::Internal("constructor output type".into()))?;
        let inputs = args
            .iter()
            .map(|arg| {
                arg.ty
                    .clone()
                    .ok_or_else(|| EditError::Internal("constructor argument type".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let input = if inputs.len() == 1 {
            inputs[0].clone()
        } else {
            Ty::Tuple(inputs)
        };
        let mut source = format!(
            "frame :: ({}, {})\nframe = undefined\nrequest :: {}\nrequest = undefined\n",
            output.source(),
            input.source(),
            request_ty.source()
        );
        for (i, rule) in rules.iter().enumerate() {
            source.push_str(&format!("rule{i} =\n{}", indent(rule)));
        }
        self.probes.declarations.clear();
        let checked = self.probes.check(&source)?;
        let plan = call_frame::CallPlan::new(checked, args.len())?;
        Ok(plan
            .try_select(rules.len())?
            .map(|(selected, input)| (plan.with_feeds(&rules[selected]), input)))
    }
}

fn valid_feed_shape(
    sub: &mut knot_checker::var::Substitution,
    state: knot_checker::var::TypeVarId,
    arity: usize,
) -> bool {
    use knot_checker::ty::Structure;
    let states = if arity == 1 {
        vec![state]
    } else if let Some(Structure::Tuple(states)) = sub.head_normal(state) {
        if states.len() != arity {
            return false;
        }
        states
    } else {
        return false;
    };
    states.into_iter().all(|state| {
        matches!(
            sub.head_normal(state),
            Some(Structure::App(head, _)) if head == Ref::Builtin("Feed".into())
        )
    })
}

/// Built-in list constructors are syntax; their reverse policy is registered
/// exactly like declared nominal constructors.
pub(super) fn constructor_pattern(constructor: &GlobalName, names: &[String]) -> String {
    if constructor.module == ["Prelude"] && constructor.name == ":" {
        format!("{} : {}", names[0], names[1])
    } else {
        format!("{} {}", global_source(constructor), names.join(" "))
    }
}
impl Walker<'_> {
    pub(super) fn constructor_arity(&self, constructor: &GlobalName) -> Result<usize, EditError> {
        if constructor.module == ["Prelude"] && constructor.name == ":" {
            return Ok(2);
        }
        self.find_declaration(constructor, |p| {
            if p.canonical.name != constructor.module {
                return None;
            }
            p.canonical.decls.iter().find_map(|d| {
                d.node
                    .constructors()?
                    .variants
                    .iter()
                    .find(|(name, _)| name == &constructor.name)
                    .map(|(_, fields)| fields.len())
            })
        })
        .ok_or_else(|| EditError::Unsupported("decomposer needs a declared constructor".into()))
    }
}

/// The type `Sensitivity value`: the request type that the derived data
/// family has for values of the type `value`.
pub(super) fn sensitivity_of(value: &Ty) -> Ty {
    Ty::Named(knot_canonical::derived::FAMILY.into(), vec![value.clone()])
}

impl Walker<'_> {
    /// Unwrap a `Sensitivity` request for the list at `site`: return the
    /// `ListConstriction` that `Sensitivity.List` holds, and its type.
    /// Returns `None` when `request_type` is not the `Sensitivity` type of
    /// the list's type.
    pub(super) fn list_sensitivity(
        &mut self,
        site: &Site,
        request: &TypedValue,
        request_type: &Ty,
    ) -> Result<Option<(TypedValue, Ty)>, EditError> {
        let Some(list @ Ty::Named(name, elements)) = &site.ty else {
            return Ok(None);
        };
        let [element] = elements.as_slice() else {
            return Ok(None);
        };
        if name != "List" || &sensitivity_of(list) != request_type {
            return Ok(None);
        }
        let inner = Ty::Named("ListConstriction".into(), vec![sensitivity_of(element)]);
        self.probes.declarations.clear();
        let unwrapped = self.probes.call_typed(
            "\\request -> case request of\n  Sensitivity.List inner -> inner",
            &[request.clone()],
            &inner,
        )?;
        Ok(Some((unwrapped, inner)))
    }
}

impl<'s> Walker<'s> {
    /// The function that gives the constructor of the generated
    /// `Sensitivity` instance that requests a value built with a
    /// constructor: `Sensitivity.M.T.C` for the constructor `C` of the type
    /// `T` that module `M` declares, and `None` for a constructor that no
    /// data type of a loaded module declares. The function borrows nothing
    /// from the walker, so a caller holds it while it queries the probes.
    pub(super) fn sensitivity_constructors(
        &self,
    ) -> impl Fn(&GlobalName) -> Option<GlobalName> + 's {
        let (snapshot, bundled) = (self.snapshot, self.bundled);
        move |constructor| {
            let ty = find_declaration_in(snapshot, bundled, constructor, |p| {
                if p.canonical.name != constructor.module {
                    return None;
                }
                p.canonical.decls.iter().find_map(|d| match &d.node {
                    CDecl::TypeDecl(ty, _, variants, ..)
                        if variants.iter().any(|(name, _)| name == &constructor.name) =>
                    {
                        Some(ty.clone())
                    }
                    _ => None,
                })
            })?;
            Some(GlobalName {
                module: constructor.module.clone(),
                name: knot_canonical::derived::derived_name(
                    &constructor.module,
                    &ty,
                    &constructor.name,
                ),
            })
        }
    }
}

/// What the engine reads from the declarations of the loaded modules to write
/// a `Sensitivity` request as source text (`Walker::sensitivity_requests`).
/// Neither function borrows from the walker, so a caller holds this while it
/// queries the probes.
pub(super) struct SensitivityRequests<'s> {
    /// The function of `Walker::sensitivity_constructors`.
    pub constructor: Box<dyn Fn(&GlobalName) -> Option<GlobalName> + 's>,
    /// A function that returns the open request of a type as an expression:
    /// the request of the type's `Sensitivity` instance that every value of
    /// the type fits.
    ///
    /// | Type | Open request |
    /// | --- | --- |
    /// | `Int`, `Integer`, `Float`, `String`, `()` | the type's constructor with `Nothing`: `(Sensitivity.Float Nothing)` |
    /// | `List a` | `(Sensitivity.List Prelude.AnyRemainder)` |
    /// | a pair, a triple | `Sensitivity.Tuple2.Any`, `Sensitivity.Tuple3.Any` |
    /// | a data type `T` that module `M` declares | `Sensitivity.M.T.Any` |
    /// | any other type, such as a function | `None` |
    ///
    /// The function reads no instance: the expression for a data type that
    /// has no `Sensitivity` instance does not check.
    pub open: Box<dyn Fn(&Ty) -> Option<String> + 's>,
}

/// Returns true if `constructor` is `:`, the constructor of a list with a first
/// element.
pub(super) fn is_cons(constructor: &GlobalName) -> bool {
    constructor.module == ["Prelude"] && constructor.name == ":"
}

impl<'s> Walker<'s> {
    /// The functions that write a `Sensitivity` request as source text. See
    /// `SensitivityRequests`.
    pub(super) fn sensitivity_requests(&self) -> SensitivityRequests<'s> {
        use knot_canonical::derived;
        let (snapshot, bundled) = (self.snapshot, self.bundled);
        let open = move |ty: &Ty| match ty {
            Ty::Unit => Some(format!("({} Nothing)", derived::builtin_name("Unit"))),
            Ty::Tuple(parts) if matches!(parts.len(), 2 | 3) => {
                Some(derived::tuple_name(parts.len(), derived::WILDCARD))
            }
            Ty::Named(name, args) => match (name.as_str(), args.len()) {
                ("Int" | "Integer" | "Float" | "String", 0) => {
                    Some(format!("({} Nothing)", derived::builtin_name(name)))
                }
                ("List", 1) => Some(format!(
                    "({} Prelude.AnyRemainder)",
                    derived::builtin_name("List")
                )),
                _ => {
                    // `Ty::Named` holds the name that `records::type_name`
                    // gives a type: the module's name goes before the last
                    // dot, and a type of the Prelude has none.
                    let (module, ty) = match name.rsplit_once('.') {
                        Some((module, ty)) => {
                            (module.split('.').map(str::to_owned).collect(), ty)
                        }
                        None => (vec!["Prelude".to_owned()], name.as_str()),
                    };
                    let declared = GlobalName {
                        module,
                        name: ty.to_owned(),
                    };
                    find_declaration_in(snapshot, bundled, &declared, |p| {
                        if p.canonical.name != declared.module {
                            return None;
                        }
                        p.canonical.decls.iter().find_map(|d| match &d.node {
                            CDecl::TypeDecl(name, _, variants, ..)
                                if name == ty && !variants.is_empty() =>
                            {
                                Some(derived::derived_name(
                                    &declared.module,
                                    ty,
                                    derived::WILDCARD,
                                ))
                            }
                            _ => None,
                        })
                    })
                }
            },
            Ty::Tuple(_) | Ty::Function(..) => None,
        };
        SensitivityRequests {
            constructor: Box::new(self.sensitivity_constructors()),
            open: Box::new(open),
        }
    }
}

impl Walker<'_> {
    /// The reason that a companion or a lifted request cannot hold a
    /// `Sensitivity` request for a value of the type `ty`, or `None` where the
    /// instances of the family and of `Constriction` for `ty` resolve.
    ///
    /// | Type | Reason |
    /// | --- | --- |
    /// | a data type whose declaration rules an instance out | the one that the compiler recorded for its module (`knot_canonical::derived::Requests::reason`), down to the field that no instance can hold |
    /// | a data type with an instance | the reason of the first argument with one, among the arguments whose parameter a field mentions: the context of the instance names those alone |
    /// | a function type, a tuple of more than three elements, `Map.Map` | that the type has no instance |
    pub(super) fn sensitivity_problem(&self, ty: &Ty) -> Option<String> {
        use knot_canonical::{derived, prelude};
        match ty {
            Ty::Unit => None,
            Ty::Function(..) => Some(format!("`{}` is a function type", ty.display())),
            Ty::Tuple(parts) if prelude::has_derived_tuple_instance(parts.len()) => {
                parts.iter().find_map(|part| self.sensitivity_problem(part))
            }
            Ty::Tuple(parts) => Some(format!(
                "a tuple of {} elements has no {} instance",
                parts.len(),
                derived::FAMILY
            )),
            Ty::Named(name, args) if name == "List" => {
                args.iter().find_map(|arg| self.sensitivity_problem(arg))
            }
            Ty::Named(name, _)
                if matches!(name.as_str(), "Int" | "Integer" | "Float" | "String") =>
            {
                None
            }
            Ty::Named(name, args) => {
                // Which arguments the instance of a declared type depends on,
                // or why the type has no instance.
                let read = |requests: &derived::Requests, ty: &str| match requests.get(ty) {
                    Some(found) => {
                        let used = found.used_params();
                        Some(Ok(found.params.iter().map(|p| used.contains(p)).collect::<Vec<_>>()))
                    }
                    None => requests.reason(ty).map(|reason| Err(reason.to_owned())),
                };
                // See `sensitivity_requests` for the two forms of the name.
                let found = match name.rsplit_once('.') {
                    Some((module, ty)) => {
                        let declared = GlobalName {
                            module: module.split('.').map(str::to_owned).collect(),
                            name: ty.to_owned(),
                        };
                        find_declaration_in(self.snapshot, self.bundled, &declared, |p| {
                            (p.canonical.name == declared.module)
                                .then(|| read(&p.canonical.requests, ty))
                        })
                        .flatten()
                    }
                    None => read(&prelude::prelude().requests, name),
                };
                match found {
                    Some(Ok(used)) => args
                        .iter()
                        .zip(used)
                        .filter(|(_, used)| *used)
                        .find_map(|(arg, _)| self.sensitivity_problem(arg)),
                    Some(Err(reason)) => Some(format!(
                        "`{name}` has no {} instance: {reason}",
                        derived::FAMILY
                    )),
                    None => Some(format!("`{name}` has no {} instance", derived::FAMILY)),
                }
            }
        }
    }
}
