//! The function that chooses the value to write where a request asks for a
//! list that is longer than the current one. Each new element is the
//! `default` of the element type with its request applied:
//! `materialize request (Just default)`.
//!
//! The generated `materialize` of a data type finds `default` only by an
//! instance with no context in the module that declares the type. The
//! function here is source text that the engine checks in the scope of the
//! whole program, at concrete types, so it finds every instance.
use super::*;
use knot_canonical::derived;
use std::collections::BTreeSet;

/// The largest total size of the pairs of types whose parts `growth_policy`
/// reads for one edit. The size of a pair is the number of type constructors
/// in the two types and of parts. The checker takes about 0.03 ms for each
/// unit of this size.
///
/// The number of pairs alone does not bound the work: the type of a level of
/// `data Nest a = End | Nest (List a) (Nest (a, a))` is twice as large as the
/// type of the level above.
const MAX_WORK: usize = 200;

/// The functions that `growth_policy` returned for one edit.
#[derive(Default)]
pub(super) struct Policies {
    /// The function for the source of a value type and of a request type.
    known: BTreeMap<(String, String), Option<String>>,
    /// The total size of the pairs that `growth_policy` read for them.
    work: usize,
}

/// The source of the function that calls `materialize` with a request and
/// `Just` of a current value.
const MATERIALIZE_OVER: &str =
    "(\\wanted current -> Prelude.materialize wanted (Prelude.Just current))";

/// The parts of a request type and of the type of the value that it is for.
/// Each `usize` is the index of a part in the list of `Pair`.
enum Shape {
    /// A list request. `wrapped` is true for `Sensitivity (List a)`, which
    /// holds a `ListConstriction (Sensitivity a)`.
    List { element: usize, wrapped: bool },
    /// A request for each element of a tuple. `wrapped` is true for the
    /// `Sensitivity` request of the tuple, false for a tuple of requests.
    Tuple { parts: Vec<usize>, wrapped: bool },
    /// The `Sensitivity` request of a data type: for each constructor, the
    /// constructor of the request, that of the value, and the fields.
    Data(Vec<(GlobalName, GlobalName, Vec<usize>)>),
    /// `MaybeRequest s`, which holds the request `s` for the same value
    /// or no request.
    Optional(usize),
    /// Any other pair of types.
    Whole,
}

/// The type of a value and the type of the request for it.
struct Pair {
    value: Ty,
    request: Ty,
    shape: Shape,
}

impl Pair {
    /// The indices of the parts of the pair.
    fn parts(&self) -> Vec<usize> {
        match &self.shape {
            Shape::List { element, .. } => vec![*element],
            Shape::Optional(asked) => vec![*asked],
            Shape::Tuple { parts, .. } => parts.clone(),
            Shape::Data(variants) => variants
                .iter()
                .flat_map(|(_, _, fields)| fields.iter().copied())
                .collect(),
            Shape::Whole => vec![],
        }
    }
}

impl Walker<'_> {
    /// The function that chooses the value of the type `value` for a request
    /// of the type `request` and the current value, as an expression of the
    /// type `request -> value -> Maybe value`. Returns `None` where
    /// `materialize` over the current value chooses the same value for every
    /// request.
    ///
    /// | Part of the value | The function |
    /// | --- | --- |
    /// | an element that a list has | chooses the element over the current one |
    /// | a new element of a list, and `Default` resolves for its type (`with_default`) | chooses the element over `default`, and calls `materialize` with the request for the element and `Nothing` where that gives no value that fits |
    /// | any other new element of a list | calls `materialize` with the request for the element and `Nothing` |
    /// | an element of a tuple, or a field where the current value has the constructor that a `Sensitivity` request names | chooses the part over the current one |
    /// | the value of a `MaybeRequest` | chooses it for the request that the `MaybeRequest` holds, and keeps the current one for `NoRequest` |
    /// | any other, and each part beyond the limit of the function | calls `materialize` with its request and `Just` of the current part |
    ///
    /// The limit is half of the part of `MAX_WORK` that the edit has left, so
    /// that a large type leaves work for the types that the edit reaches
    /// after it. The engine reads two types once for each edit, and every use
    /// of them in the edit has the same function.
    pub(super) fn growth_policy(
        &mut self,
        value: &Ty,
        request: &Ty,
    ) -> Result<Option<String>, EditError> {
        if !self.reaches_list(value) {
            return Ok(None);
        }
        let types = (value.source(), request.source());
        if let Some(known) = self.policies.known.get(&types) {
            return Ok(known.clone());
        }
        let (pairs, work) = self.request_pairs(value, request, MAX_WORK.saturating_sub(self.policies.work) / 2);
        let policy = self.policy_of(&pairs)?;
        if policy.is_some() {
            self.policies.work += work;
        }
        self.policies.known.insert(types, policy.clone());
        Ok(policy)
    }

    /// The function of `growth_policy` for the first of `pairs`, where
    /// `pairs` holds the parts of each pair in it.
    fn policy_of(&mut self, pairs: &[Pair]) -> Result<Option<String>, EditError> {
        let elements = pairs
            .iter()
            .filter_map(|pair| match pair.shape {
                Shape::List { element, .. } => Some(element),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        // `materialize` with `Nothing` starts these elements from `default`.
        let (mut defaults, searched): (BTreeSet<_>, BTreeSet<_>) = elements
            .into_iter()
            .partition(|element| self.starts_from_default(&pairs[*element]));
        if searched.is_empty() {
            return Ok(None);
        }
        let types = searched
            .iter()
            .map(|element| &pairs[*element].value)
            .collect::<Vec<_>>();
        let found = with_default(&mut self.probes, &types)?;
        let found = searched
            .into_iter()
            .zip(found)
            .filter_map(|(element, found)| found.then_some(element))
            .collect::<BTreeSet<_>>();
        // A pair needs a function where a list in it grows by an element of
        // `found`: the list itself, and each pair with a part that needs one.
        let mut needed = pairs
            .iter()
            .map(|pair| matches!(pair.shape, Shape::List { element, .. } if found.contains(&element)))
            .collect::<Vec<_>>();
        while let Some(next) = (0..pairs.len())
            .find(|i| !needed[*i] && pairs[*i].parts().iter().any(|part| needed[*part]))
        {
            needed[next] = true;
        }
        if !needed[0] {
            return Ok(None);
        }
        defaults.extend(found);
        // Every line starts to the right of the layout blocks of the
        // expressions that hold the policy.
        let margin = " ".repeat(40);
        let mut source = String::from("(let\n");
        for (index, pair) in pairs.iter().enumerate().filter(|(i, _)| needed[*i]) {
            for line in definition(index, pair, &needed, &defaults).lines() {
                source.push_str(&format!("{margin}  {line}\n"));
            }
        }
        source.push_str(&format!("{margin}in twineOver0)"));
        Ok(Some(source))
    }

    /// Returns true if `value` or a type that a field below it can have is a
    /// list. The function follows the names in the declarations and no type
    /// arguments, so it ends for every type.
    pub(super) fn reaches_list(&self, value: &Ty) -> bool {
        let mut known = BTreeSet::new();
        collect_names(value, &mut known);
        let mut pending = known.iter().cloned().collect::<Vec<_>>();
        while let Some(name) = pending.pop() {
            if name == "List" {
                return true;
            }
            let fields = self.request_type(&name, |module, ty| {
                let mut names = BTreeSet::new();
                for field in ty.variants.iter().flat_map(|(_, fields)| fields) {
                    collect_declared_names(field, module, &mut names);
                }
                names
            });
            for name in fields.into_iter().flatten() {
                if known.insert(name.clone()) {
                    pending.push(name);
                }
            }
        }
        false
    }

    /// The pair of `value` and `request`, and after it each pair that is a
    /// part of another, once, nearest parts first, and the total size of the
    /// pairs whose parts the walk read. A pair that would take this size
    /// above `limit` and each pair after it are a `Shape::Whole`, and the
    /// walk reads no parts of them.
    ///
    /// Each type that the walk builds is a part of a type within `limit`, so
    /// its size is at most `limit` times that of the declared type of the
    /// field. The parts of the last pair can take the size above `limit`.
    fn request_pairs(&self, value: &Ty, request: &Ty, limit: usize) -> (Vec<Pair>, usize) {
        let mut types = vec![(value.clone(), request.clone())];
        let mut pairs = Vec::<Pair>::new();
        let mut work = 0;
        let mut full = false;
        while let Some((value, request)) = types.get(pairs.len()).cloned() {
            let own = size(&value) + size(&request);
            full |= work + own > limit;
            if full {
                pairs.push(Pair { value, request, shape: Shape::Whole });
                continue;
            }
            let mut part = |value: Ty, request: Ty| {
                let pair = (value, request);
                types.iter().position(|known| known == &pair).unwrap_or_else(|| {
                    types.push(pair);
                    types.len() - 1
                })
            };
            let sensitivity = constructor_rules::sensitivity_of;
            let wrapped = request == sensitivity(&value);
            let shape = match (&value, &request) {
                (_, Ty::Named(name, asked)) if name == "MaybeRequest" && asked.len() == 1 => {
                    Shape::Optional(part(value.clone(), asked[0].clone()))
                }
                (Ty::Named(list, element), _) if list == "List" && element.len() == 1 => {
                    let element = &element[0];
                    match &request {
                        _ if wrapped => Shape::List {
                            element: part(element.clone(), sensitivity(element)),
                            wrapped,
                        },
                        Ty::Named(name, asked) if name == "ListConstriction" && asked.len() == 1 => {
                            Shape::List {
                                element: part(element.clone(), asked[0].clone()),
                                wrapped,
                            }
                        }
                        _ => Shape::Whole,
                    }
                }
                (Ty::Tuple(values), _) if wrapped => Shape::Tuple {
                    parts: values
                        .iter()
                        .map(|value| part(value.clone(), sensitivity(value)))
                        .collect(),
                    wrapped,
                },
                (Ty::Tuple(values), Ty::Tuple(asked)) if values.len() == asked.len() => {
                    Shape::Tuple {
                        parts: values
                            .iter()
                            .zip(asked)
                            .map(|(value, asked)| part(value.clone(), asked.clone()))
                            .collect(),
                        wrapped,
                    }
                }
                (Ty::Named(name, args), _) if wrapped => self
                    .variants(name, args)
                    .map(|variants| {
                        Shape::Data(
                            variants
                                .into_iter()
                                .map(|(asked, built, fields)| {
                                    let fields = fields
                                        .into_iter()
                                        .map(|field| {
                                            let asked = sensitivity(&field);
                                            part(field, asked)
                                        })
                                        .collect();
                                    (asked, built, fields)
                                })
                                .collect(),
                        )
                    })
                    .unwrap_or(Shape::Whole),
                _ => Shape::Whole,
            };
            let pair = Pair { value, request, shape };
            work += own + pair.parts().len();
            pairs.push(pair);
        }
        (pairs, work)
    }

    /// For each constructor of the data type `name` with the arguments
    /// `args`: the constructor of its `Sensitivity` request, the constructor,
    /// and the types of the fields. Returns `None` for a type with no
    /// generated `Sensitivity` instance.
    fn variants(&self, name: &str, args: &[Ty]) -> Option<Vec<(GlobalName, GlobalName, Vec<Ty>)>> {
        self.request_type(name, |module, ty| {
            let arguments = ty.params.iter().map(String::as_str).zip(args).collect();
            ty.variants
                .iter()
                .map(|(constructor, fields)| {
                    let global = |name: String| GlobalName {
                        module: module.to_vec(),
                        name,
                    };
                    let fields = fields
                        .iter()
                        .map(|field| records::instantiate(field, &arguments, module))
                        .collect::<Option<Vec<_>>>()?;
                    Some((
                        global(derived::derived_name(module, &ty.name, constructor)),
                        global(constructor.clone()),
                        fields,
                    ))
                })
                .collect::<Option<Vec<_>>>()
        })
        .flatten()
    }

    /// What `read` returns for the module of the data type `name` and what
    /// the compiler recorded of the type for its `Sensitivity` instance.
    /// `name` is the name that `Ty::Named` holds. Returns `None` for a type
    /// with no generated instance.
    fn request_type<T>(
        &self,
        name: &str,
        read: impl Fn(&[String], &derived::RequestType) -> T,
    ) -> Option<T> {
        let Some((module, ty)) = name.rsplit_once('.') else {
            let found = knot_canonical::prelude::prelude().requests.get(name)?;
            return Some(read(&["Prelude".to_owned()], found));
        };
        let declared = GlobalName {
            module: module.split('.').map(str::to_owned).collect(),
            name: ty.to_owned(),
        };
        find_declaration_in(self.snapshot, self.bundled, &declared, |program| {
            let module = &program.canonical;
            (module.name == declared.module)
                .then(|| module.requests.get(ty).map(|found| read(&module.name, found)))
        })
        .flatten()
    }

    /// Returns true if `materialize request Nothing` equals `materialize
    /// request (Just default)` for every request of the pair, because the
    /// instance itself starts from `default`.
    ///
    /// | Value, with its `Sensitivity` request | Result |
    /// | --- | --- |
    /// | `Int`, `Integer`, `Float`, `String`, `()`, a list | true |
    /// | a tuple | true where it is true for each element |
    /// | a data type | true where the module that declares it gives it a `Default` instance with no context (`RequestType::default`) |
    ///
    /// Returns false for any other type, and for any other request.
    fn starts_from_default(&self, pair: &Pair) -> bool {
        pair.request == constructor_rules::sensitivity_of(&pair.value)
            && self.instance_starts_from_default(&pair.value)
    }

    fn instance_starts_from_default(&self, value: &Ty) -> bool {
        match value {
            Ty::Unit => true,
            Ty::Function(..) => false,
            Ty::Tuple(parts) => parts.iter().all(|part| self.instance_starts_from_default(part)),
            Ty::Named(name, _) => {
                matches!(name.as_str(), "Int" | "Integer" | "Float" | "String" | "List")
                    || self.request_type(name, |_, ty| ty.default).unwrap_or(false)
            }
        }
    }
}

/// The number of type constructors in `ty`.
fn size(ty: &Ty) -> usize {
    match ty {
        Ty::Named(_, parts) | Ty::Tuple(parts) => 1 + parts.iter().map(size).sum::<usize>(),
        Ty::Function(from, to) => 1 + size(from) + size(to),
        Ty::Unit => 1,
    }
}

/// Add the name of each type in `ty` to `names`, as `Ty::Named` holds it.
fn collect_names(ty: &Ty, names: &mut BTreeSet<String>) {
    match ty {
        Ty::Named(name, parts) => {
            names.insert(name.clone());
            parts.iter().for_each(|part| collect_names(part, names));
        }
        Ty::Tuple(parts) => parts.iter().for_each(|part| collect_names(part, names)),
        Ty::Function(..) | Ty::Unit => {}
    }
}

/// `collect_names` for `ty`, a type as `module` writes it. A type variable
/// adds no name: the type that it stands for is an argument somewhere above.
fn collect_declared_names(ty: &CType, module: &[String], names: &mut BTreeSet<String>) {
    match ty {
        CType::Named(name, parts) => {
            names.insert(records::type_name(&reference(name, module)));
            parts.iter().for_each(|part| collect_declared_names(part, module, names));
        }
        CType::Tuple(parts) | CType::VarApp(_, parts) => {
            parts.iter().for_each(|part| collect_declared_names(part, module, names))
        }
        CType::Var(_) | CType::Fn(..) | CType::Unit => {}
    }
}

/// The binding of the function `twineOver<index>`, the function of
/// `growth_policy` for `pair`. `needed` is true at the index of each pair
/// that has such a function; `materialize` chooses the value of any other
/// part. `defaults` holds the index of each element type that has a
/// `default`.
///
/// The binding is a pattern, `(twineOver<index>, ()) = (.., ())`, because the
/// checker generalizes no variable of a pattern. The checker would generalize
/// a function bound by its name, and each use of it would copy the
/// constraints of every function that it calls. A list calls the function of
/// its element twice, so the constraints would multiply at each level of
/// nested lists.
fn definition(
    index: usize,
    pair: &Pair,
    needed: &[bool],
    defaults: &BTreeSet<usize>,
) -> String {
    let names = |prefix: &str, count: usize| {
        (0..count).map(|i| format!("{prefix}{i}")).collect::<Vec<_>>()
    };
    let over = |part: usize| match needed[part] {
        true => format!("twineOver{part}"),
        false => MATERIALIZE_OVER.to_owned(),
    };
    // Choose each of `parts` over the part of the current value.
    let chosen = |parts: &[usize]| {
        parts
            .iter()
            .enumerate()
            .map(|(i, part)| match needed[*part] {
                true => format!("      chosen{i} <- twineOver{part} asked{i} held{i}\n"),
                false => format!(
                    "      chosen{i} <- Prelude.materialize asked{i} (Prelude.Just held{i})\n"
                ),
            })
            .collect::<String>()
    };
    let head = format!("(twineOver{index}, ()) = (\\request current -> ");
    let otherwise = "  _ -> Prelude.materialize request (Prelude.Just current)\n";
    let body = match &pair.shape {
        Shape::List { element, wrapped } => {
            let kept = over(*element);
            let added = match defaults.contains(element) {
                true => format!("(Prelude.materializeFrom {kept} Prelude.default)"),
                false => "(\\wanted -> Prelude.materialize wanted Prelude.Nothing)".into(),
            };
            let list = format!("Prelude.materializeList {kept} {added}");
            match wrapped {
                true => format!(
                    "{head}case request of\n  {} wanted -> {list} wanted current\n",
                    derived::builtin_name("List")
                ),
                false => format!("{head}{list} request current\n"),
            }
        }
        Shape::Optional(asked) => format!(
            "{head}case request of\n  Prelude.NoRequest -> Prelude.Just current\n  Prelude.JustRequest wanted -> {} wanted current\n",
            over(*asked)
        ),
        Shape::Tuple { parts, wrapped } => {
            let count = parts.len();
            let (asked, held) = (names("asked", count), names("held", count));
            let body = format!(
                "do\n      let {} = current\n{}      Prelude.Just {}\n",
                group(&held),
                chosen(parts),
                group(&names("chosen", count))
            );
            match wrapped {
                true => format!(
                    "{head}case request of\n  {} {} -> {body}{otherwise}",
                    derived::tuple_parts_name(count),
                    asked.join(" ")
                ),
                false => format!("{head}case request of\n  {} -> {body}", group(&asked)),
            }
        }
        Shape::Data(variants) => {
            let mut body = format!("{head}case request of\n");
            for (asked, built, fields) in variants
                .iter()
                .filter(|(_, _, fields)| fields.iter().any(|field| needed[*field]))
            {
                let count = fields.len();
                body.push_str(&format!(
                    "  {} -> case current of\n    {} -> do\n{}      Prelude.Just ({} {})\n  {otherwise}",
                    constructor_rules::constructor_pattern(asked, &names("asked", count)),
                    constructor_rules::constructor_pattern(built, &names("held", count)),
                    chosen(fields),
                    global_source(built),
                    names("chosen", count).join(" ")
                ));
            }
            body + otherwise
        }
        Shape::Whole => format!("{head}Prelude.materialize request (Prelude.Just current)\n"),
    };
    body + " , ())\n"
}

/// For each of `types`, true if the checker resolves `Default` for the type
/// (`knot_checker::annotation::unravel::has_default`).
///
/// The instances are those of the Prelude and of every module that the
/// program loads: the entry module and each module that it imports, directly
/// or through another module. The probe imports all of them. The checker
/// reads the same instances for the entry module and reports two instances
/// for one type there as an error, so at most one instance matches, and every
/// module that finds an instance for a type finds the same one.
fn with_default(probes: &mut Probes, types: &[&Ty]) -> Result<Vec<bool>, EditError> {
    probes.instances(types, |substitution, table, ids| {
        ids.iter()
            .map(|id| knot_checker::annotation::unravel::has_default(substitution, table, *id))
            .collect()
    })
}
