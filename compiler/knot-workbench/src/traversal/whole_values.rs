//! Requests that name one whole value, and the unravel that splits a request
//! at a written-out value.
//!
//! The engine makes a request for exactly one value at three places: for an
//! input that is pinned, for a source value that a pass decided, and for a
//! computed value with one part changed (`projection_updates.rs`). The form of
//! the request depends on the type of the value:
//!
//! | Type of the value | Request |
//! | --- | --- |
//! | a type with a `Sensitivity` instance, whose values hold no function and no `IO` action | `exactly value` |
//! | any other with an `Eq` instance, such as `Map.Map k v` or a tuple of four | `value`, through the instance `Eq t => Constriction t t` |
//! | any other, such as a function | none: `Walker::exact_request` returns an error, and `Walker::retain_argument_pins` pins the source that the value reads |
//!
//! `Site::whole` is `Whole::Yes` where the request for a site names one whole
//! value.
//! The request keeps its type `Sensitivity a`, and three rules differ:
//!
//! | Site | `Whole::Yes` | Any other request |
//! | --- | --- | --- |
//! | a list with more elements than the request names | the engine replaces the rest of the list with `[]` | the unravel of `:` snags |
//! | a part of a computed value | the request for the whole value names the current value of every other part | the request for the whole value leaves every other part open |
//! | an expression that fits its request during a pass | the pass holds its source values | the pass holds them for a scalar request that names a value |
use super::*;

/// What a request for an expression names: `Site::whole`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Whole {
    /// The request can leave parts of the value open.
    #[default]
    No,
    /// The request names one whole value.
    Yes,
    /// The request is a tuple of requests. Bit `i` is 1 if the request for
    /// element `i` names one whole value.
    Elements(u64),
}
impl Whole {
    /// The value for a tuple of requests: `whole` holds true for each element
    /// whose request names one whole value.
    pub(super) fn elements(whole: impl Iterator<Item = bool>) -> Self {
        let bits = whole
            .take(64)
            .enumerate()
            .fold(0, |bits, (i, whole)| bits | (u64::from(whole) << i));
        match bits {
            0 => Whole::No,
            bits => Whole::Elements(bits),
        }
    }
    /// What the request for element `i` names, where this is what the
    /// request for the tuple names. The caller sets the value itself where
    /// it splits a request that is not a tuple of requests.
    pub(super) fn element(self, i: usize) -> Self {
        match self {
            Whole::Elements(bits) if i < 64 && bits >> i & 1 == 1 => Whole::Yes,
            _ => Whole::No,
        }
    }
}

impl Walker<'_> {
    /// True if `request` is the type `value` itself and no `Sensitivity`
    /// request names one value of the type (`exactness_problem`). An unravel
    /// of the program that takes `Maybe value` takes such a request as `Just`
    /// of it.
    pub(super) fn names_plain_value(&self, request: &Ty, value: &Ty) -> bool {
        request == value && self.exactness_problem(value).is_some()
    }
    /// `Just request` and its type, for the plain value `request` of the type
    /// `ty` (`names_plain_value`).
    pub(super) fn optional_request(
        &mut self,
        request: TypedValue,
        ty: Ty,
    ) -> Result<(TypedValue, Ty), EditError> {
        let optional = Ty::Named("Maybe".into(), vec![ty]);
        self.probes.declarations.clear();
        let request = self.probes.call_typed("Prelude.Just", &[request], &optional)?;
        Ok((request, optional))
    }
    /// The type of the request for exactly one value of the type `value`. The
    /// table of this module gives the two forms.
    pub(super) fn exact_type(&self, value: &Ty) -> Ty {
        match self.exactness_problem(value) {
            None => constructor_rules::sensitivity_of(value),
            Some(_) => value.clone(),
        }
    }
    /// The expression for the request for exactly the value of `expression`,
    /// a name or an expression in parentheses of the type `value`. Its type
    /// is `exact_type(value)`.
    pub(super) fn exactly(&self, value: &Ty, expression: &str) -> String {
        match self.exactness_problem(value) {
            None => format!("(Prelude.exactly {expression})"),
            Some(_) => expression.to_owned(),
        }
    }
    /// The request for exactly `value`, and its type. Returns the error
    /// `Unsupported` for a value that no request can name
    /// (`incomparable`).
    pub(super) fn exact_request(
        &mut self,
        value: &TypedValue,
    ) -> Result<(TypedValue, Ty), EditError> {
        let ty = Ty::from_value(value.value_type());
        if self.exactness_problem(&ty).is_some() {
            return match self.incomparable(&ty)? {
                None => Ok((value.clone(), ty)),
                Some(reason) => unsupported(&reason),
            };
        }
        let request = constructor_rules::sensitivity_of(&ty);
        let reference = self.probes.reference(value)?;
        self.probes.declarations.clear();
        self.probes
            .evaluate_lazy(&format!("Prelude.exactly {reference}"), Some(&request))
    }
    /// The reason that no request names one value of the type `ty`, or `None`
    /// where one does: the type has no `Eq` instance, and `exactly` does not
    /// name one value of it (`exactness_problem`).
    pub(super) fn incomparable(&mut self, ty: &Ty) -> Result<Option<String>, EditError> {
        let Some(problem) = self.exactness_problem(ty) else {
            return Ok(None);
        };
        // No instance of `Eq` is for a function type.
        let comparable = !matches!(ty, Ty::Function(..))
            && self.probes.instances(&[ty], |types, table, ids| {
                knot_checker::annotation::unravel::has_equality(types, table, ids[0])
            })?;
        Ok((!comparable).then(|| {
            format!(
                "the engine cannot keep a value of the type {} unchanged, because it cannot compare two values of the type: the type has no Eq instance, and {problem}",
                ty.display()
            )
        }))
    }
    /// The error of a check that `request`, of the type `asked`, fits a value
    /// of the type `value`. Where the program has no instance `Constriction
    /// asked value`, the error names the instance that is missing. `error` is
    /// the error of the query, which the function returns in every other
    /// case.
    pub(super) fn unchecked(&mut self, error: EditError, asked: &Ty, value: &Ty) -> EditError {
        if !matches!(error, EditError::Check(_)) {
            return error;
        }
        let missing = self.probes.instances(&[asked, value], |types, table, ids| {
            knot_checker::annotation::unravel::missing_constriction(types, table, ids[0], ids[1])
        });
        match missing {
            Ok(Some(instance)) => EditError::Unsupported(format!(
                "a request of the type {} for a value of the type {} needs an instance {instance}",
                asked.display(),
                value.display()
            )),
            _ => error,
        }
    }

    /// Select the unravel that splits a request for the value at `site`, an
    /// application of `constructor` to `args`, or a tuple of `args` where
    /// `constructor` is `None`. It is the engine's one unravel for a
    /// constructor, a record, a tuple and a list literal. It matches the
    /// request and sends one request to each argument:
    ///
    /// | Type of the request | The unravel matches | It sends each argument |
    /// | --- | --- | --- |
    /// | `Sensitivity value` | the request | the request that the constructor of the request holds |
    /// | `Maybe value`, `value` has a `Sensitivity` instance | `sensitivityOf request`, which `toSensitivity` of the instance `ToSensitivity (Maybe a) a` returns | the same |
    /// | `Maybe value`, `value` has none | the value that the request holds | the request for exactly the field of that value |
    /// | `value`, which has no `Sensitivity` instance, from the engine (`Whole::Yes`) | the request | the same |
    ///
    /// Each request in the last three rows names one whole value, and so does
    /// each that the unravel sends for it (`Site::whole`). The function sets
    /// `Site::whole` of each of `args`.
    ///
    /// The unravel answers `Splice` for a request that names another
    /// constructor. The request `Any` of a tuple fits every tuple, so the
    /// walker ends before it runs the unravel, which answers `Snag`.
    ///
    /// Returns `None` for a request of any other type, for a constructor with
    /// no field, and for a list request of the type `Sensitivity (List a)`
    /// that does not name one whole value: `Prelude.unravelListCons` splits
    /// that one.
    pub(super) fn select_split_rule(
        &mut self,
        site: &Site,
        constructor: Option<&GlobalName>,
        args: &mut [Site],
        request: &Ty,
    ) -> Result<Option<(String, Ty)>, EditError> {
        let Some(value) = &site.ty else {
            return Ok(None);
        };
        if args.is_empty() {
            return Ok(None);
        }
        let optional = projection_updates::exact(request, value);
        let structural = request == &constructor_rules::sensitivity_of(value);
        if !optional && !structural && request != value {
            return Ok(None);
        }
        // A request that is already a `Sensitivity` request splits by the
        // constructors of its instance. The engine builds any other with
        // `exactly`, which has to name one value.
        let instance = if structural {
            self.sensitivity_problem(value).is_none()
        } else {
            self.exactness_problem(value).is_none()
        };
        // The engine splits its own request for one whole value. A plain value
        // that the application sends replaces the whole expression.
        if structural != instance && !optional {
            return Ok(None);
        }
        if !instance && !optional && site.whole != Whole::Yes {
            return Ok(None);
        }
        let whole = site.whole == Whole::Yes || optional || !instance;
        let list = constructor.is_some_and(constructor_rules::is_cons);
        if list && !whole {
            return Ok(None);
        }
        let names = (0..args.len())
            .map(|i| format!("field{i}"))
            .collect::<Vec<_>>();
        let mut requests = names.clone();
        let mut otherwise = "Splice";
        let (asked, pattern) = if instance {
            let pattern = match constructor {
                _ if list => {
                    let wrapper = knot_canonical::derived::builtin_name("List");
                    requests[1] = format!("({wrapper} {})", names[1]);
                    format!("{wrapper} (Prelude.Prepend {})", names.join(" "))
                }
                Some(constructor) => {
                    let Some(requested) = self.sensitivity_constructors()(constructor) else {
                        return Ok(None);
                    };
                    if self.constructor_arity(&requested).ok() != Some(args.len()) {
                        return Ok(None);
                    }
                    constructor_rules::constructor_pattern(&requested, &names)
                }
                None => {
                    otherwise = "Snag";
                    let wrapper = knot_canonical::derived::tuple_parts_name(names.len());
                    format!("{wrapper} {}", names.join(" "))
                }
            };
            match optional {
                true => ("Prelude.sensitivityOf request", pattern),
                false => ("request", pattern),
            }
        } else {
            for (request, arg) in requests.iter_mut().zip(args.iter()) {
                let ty = arg
                    .ty
                    .as_ref()
                    .ok_or_else(|| EditError::Internal("constructor argument type".into()))?;
                *request = self.exactly(ty, request);
            }
            let held = match constructor {
                Some(constructor) => constructor_rules::constructor_pattern(constructor, &names),
                None => group(&names),
            };
            match optional {
                true => ("request", format!("Just ({held})")),
                false => ("request", held),
            }
        };
        // A pattern for a tuple that holds the value itself matches every
        // value.
        let otherwise = match constructor.is_some() || instance || optional {
            true => format!("\n  _ -> {otherwise}"),
            false => String::new(),
        };
        let rule = format!(
            "\\_ request -> case {asked} of\n  {pattern} -> Unravel {}{otherwise}",
            group(&requests)
        );
        for arg in args.iter_mut() {
            arg.whole = match whole {
                true => Whole::Yes,
                false => Whole::No,
            };
        }
        if let Some(selected) = self.select_field_rule(site, args, request, &[rule])? {
            return Ok(Some(selected));
        }
        for arg in args.iter() {
            if let Some(reason) = self.incomparable(arg.ty.as_ref().unwrap())? {
                return unsupported(&reason);
            }
        }
        Err(EditError::Check(
            "a request for a written-out value requires compatible field validators".into(),
        ))
    }
}
