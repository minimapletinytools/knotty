//! Checked input updates. Constructor/pattern mismatches reject rather than
//! inventing a source location or changing a different input branch.
//!
//! What the helper of a node that returns or projects a part returns, from
//! the type of the request of the node:
//!
//! | Part of | Request of the node | The helper returns |
//! | --- | --- | --- |
//! | the input, companion answers `Request` | a `Sensitivity` request for the part, or a type with a `ToSensitivity` instance for the part | the request for the input so far, with the converted request put in at the part (`Compiler::requested_input`) |
//! | the input, companion answers `Request` | any other | the request for the input so far, with `exactly` of the value that `Walker::candidate_policy` chooses for the part put in at the part |
//! | the input, companion answers `Value` | any | the candidate with the value that `Walker::candidate_policy` chooses at the part |
//! | a value that the body computes, whose type has a `Sensitivity` instance | converts to a `Sensitivity` request, and does not name one whole value (`whole_values.rs`) | what the helper of the computation returns for the `Sensitivity` request that holds the converted request at the part and the open request of each other part |
//! | a value that the body computes | any other | what the helper of the computation returns for the request for exactly its value with the chosen value at the part |
use super::*;

impl Compiler<'_, '_> {
    pub(super) fn projected_input(
        &mut self,
        site: &Site,
        request: &Ty,
        forward: &str,
    ) -> Result<String, EditError> {
        let mut base = site.clone();
        let mut path = std::mem::take(&mut base.projections);
        let root = self.multi_root(&base);
        if let Some(index) = root {
            let inputs = self.multi.as_ref().unwrap();
            base.expr = Arc::new(Spanned::new(base.expr.span, CExpr::Var(Ref::TopLevel(self.symbol.clone()))));
            base.ty = Some(self.input.clone());
            let prefix = base
                .projected(
                    ProjectionKind::Tuple { arity: 3, index: 0 },
                    Some(Ty::Tuple(inputs.types.clone())),
                )
                .projected(
                    ProjectionKind::Tuple {
                        arity: inputs.types.len(),
                        index,
                    },
                    Some(inputs.types[index].clone()),
                );
            let mut projections = prefix.projections;
            projections.extend(path);
            path = projections;
        }
        if matches!(&base.expr.node, CExpr::Var(Ref::Local(_))) {
            base.ty = path.first().and_then(|p| p.input.clone());
            let mut resolved = self.walker.resolve_local(base)?;
            resolved.projections.extend(path);
            resolved.ty = site.ty.clone();
            resolved.whole = site.whole;
            let child = self.emit(resolved, request)?;
            return Ok(format!("{} input current request", child.unravel));
        }
        if !(base.module.is_empty()
            && matches!(&base.expr.node, CExpr::Var(Ref::TopLevel(name)) if name == &self.symbol))
        {
            let Some(first) = path.first() else {
                return unsupported("missing input projection");
            };
            // `record.field` is the part `field` of `record`: start the path
            // at `record`, so a part of the input gets a request by its path
            // from the input and no request for the whole of `record.field`.
            if let CExpr::FieldAccess(record, field) = &base.expr.node {
                let mut selected = base
                    .child(record)
                    .projected(ProjectionKind::Field(field.clone()), first.input.clone());
                selected.projections.extend(path);
                selected.ty = site.ty.clone();
                let child = self.emit(selected, request)?;
                return Ok(format!("{} input current request", child.unravel));
            }
            base.ty = first.input.clone();
            if let ProjectionKind::Match { pattern, module } = &first.kind {
                let matched = format!("{forward}Matched");
                self.forward(&base, &matched)?;
                base.projections.extend(path[1..].iter().cloned());
                base.ty = site.ty.clone();
                let child = self.emit(base, request)?;
                return Ok(self.pass(
                    &format!("{} input current request", child.unravel),
                    &format!(
                        "(case {matched} value of\n    {} -> True\n    _ -> False)",
                        syntax::pattern(pattern, module)
                    ),
                ));
            }
            if let Some(mut child) = projections::direct(self.walker.probes.records(), &base, &first.kind) {
                child.projections.extend(path[1..].iter().cloned());
                child.ty = site.ty.clone();
                let child = self.emit(child, request)?;
                return Ok(format!("{} input current request", child.unravel));
            }
            return self.computed_projection(
                base,
                &path,
                site.ty.as_ref().unwrap(),
                request,
                forward,
            );
        }
        let leaf = site.ty.as_ref().unwrap();
        let input = self.input.clone();
        if self.answer == Answer::Request {
            // `current` is the request for the argument, or for the tuple of
            // the arguments of a callback of several: `path` starts there.
            let (value, path, original) = match &self.multi {
                Some(inputs) => (
                    Ty::Tuple(inputs.types.clone()),
                    &path[1..],
                    multi::tuple_field("input", 3, 0),
                ),
                None => (input, &path[..], "input".to_owned()),
            };
            return self.requested_input(path, &value, leaf, request, forward, &original, site.whole);
        }
        let setter = self.setter(&path, &input, leaf, &format!("{forward}Set"))?;
        let selector = self.walker.candidate_policy(leaf, request)?;
        self.walker.pin_typed_policy_expression(
            &selector,
            &candidates::policy_type(leaf, request, leaf.clone()),
        )?;
        let chosen = format!("({selector}) ({forward} {}) request", self.current_value());
        let candidate = self.mark_multi_request(root, "updated");
        Ok(format!("if fits request ({forward} current) then Just (current, \\value -> fits request ({forward} value)) else\n  do\n    chosen <- {chosen}\n    updated <- {setter} chosen current\n    let candidate = {candidate}\n    pure (candidate, \\value -> fits request ({forward} value))"))
    }
    /// The expression of a node of a companion that answers `Request`, for a
    /// node that is the part that `path` selects of `original`. `original`
    /// is the expression for the value that `current` holds the request for,
    /// whose type is `value`. `leaf` is the type of the part, `request` the
    /// type of the request of the node, and `forward` the name of the
    /// function that gives the value of the node.
    ///
    /// The expression returns `current` (`Compiler::carried`) with the
    /// request for the part added. The table of this module gives the
    /// request for the part. Where every step of `path` has a `Sensitivity`
    /// constructor that holds the part (`projection_updates::compile_request`):
    ///
    /// | Request so far at the part | The expression |
    /// | --- | --- |
    /// | the open request | puts the request for the part there, as it is |
    /// | the request of an earlier node | keeps the request so far, and adds the function that closes the part to `current` |
    /// | none: the request so far holds another constructor on `path` | returns `Nothing` |
    ///
    /// Only a node whose part holds, or is in, or is the same as the part of
    /// a node before it can find a request there (`Compiler::meets`). The
    /// expression of any other node returns `Nothing` in the second row.
    ///
    /// In the first two rows the expression also adds the request for the
    /// part to the requests that `current` collects, as a request for the
    /// whole value with every other part open. `Compiler::combined` closes
    /// the parts when the companion has the request of every node.
    ///
    /// For any other `path`, the expression replaces the request so far with
    /// `exactly` of the value that `materialize` returns for the request so
    /// far and `Just original`, with the chosen value written at the part.
    ///
    /// `exactly` takes the `Sensitive` instance of `value` or of `leaf`.
    /// `Walker::takes_requests` refused the companion of an argument whose
    /// type has no `Sensitivity` instance, and every part of a value whose
    /// type has one has a type with one.
    pub(super) fn requested_input(
        &mut self,
        path: &[projections::Projection],
        value: &Ty,
        leaf: &Ty,
        request: &Ty,
        forward: &str,
        original: &str,
        whole: Whole,
    ) -> Result<String, EditError> {
        let fitting = format!("\\value -> fits request ({forward} value)");
        self.grows |=
            whole != Whole::Yes
            && !projection_updates::exact(request, leaf)
            && self.walker.reaches_list(leaf);
        let ambient = self.metadata();
        let requested = self.walker.sensitivity_requests();
        let setter = projection_updates::compile_request(
            &mut self.walker.probes,
            &ambient,
            path,
            value,
            leaf,
            &format!("{forward}Ask"),
            &requested,
        )?;
        let Some((setter, declarations)) = setter else {
            let written = self.setter(path, value, leaf, &format!("{forward}Set"))?;
            let chosen = self.chosen_part(leaf, request, forward)?;
            // The request for exactly one value names every part.
            self.landings.push(Vec::new());
            let base = self.materialize_requests(value, "held", &format!("({original})"))?;
            return Ok(format!(
                "case current of\n  (held, landed, closes) -> do\n    chosen <- {chosen}\n    base <- {base}\n    updated <- {written} chosen base\n    pure ((Prelude.exactly updated, (\\_ -> Just (Prelude.exactly updated)) : landed, closes), {fitting})"
            ));
        };
        let Some(open) = (requested.open)(value) else {
            return Err(EditError::Internal("open request of a callback input".into()));
        };
        self.declarations.push_str(&declarations);
        let meets = self.meets(path);
        let wanted = match self.as_sensitivity(request, leaf, forward)? {
            Some(converted) => format!("  wanted <- {converted}\n"),
            None => {
                let chosen = self.chosen_part(leaf, request, forward)?;
                format!("  chosen <- {chosen}\n  let wanted = Prelude.exactly chosen\n")
            }
        };
        if self.walker.locating.is_some() {
            // `Compiler::combined` combines the collected requests.
            return Ok(format!(
                "do\n{wanted}  case current of\n    (held, landed, closes) -> Just ((held, {setter} False wanted {open} : landed, closes), {fitting})"
            ));
        }
        // The part holds the request of an earlier node where the function
        // of `compile_request` puts a request there only with `over`.
        let occupied = if meets {
            self.closing = true;
            let part = format!("{forward} {}", self.candidate_of("final"));
            format!(
                "case {setter} True wanted held ({original}) of\n        Nothing -> Nothing\n        Just _ -> Just ((held, {setter} False wanted {open} : landed, (\\final kept -> {setter} True (Prelude.exactly ({part})) kept ({original})) : closes), {fitting})"
            )
        } else {
            "Nothing".into()
        };
        Ok(format!(
            "do\n{wanted}  case current of\n    (held, landed, closes) -> case {setter} False wanted held ({original}) of\n      Just asked -> Just ((asked, {setter} False wanted {open} : landed, closes), {fitting})\n      Nothing -> {occupied}"
        ))
    }
    /// `projection_updates::as_sensitivity` of `request`, the request of the
    /// node whose value the function `forward` gives. In a traversal that
    /// locates, `projection_updates::located_sensitivity`.
    fn as_sensitivity(
        &mut self,
        request: &Ty,
        leaf: &Ty,
        forward: &str,
    ) -> Result<Option<String>, EditError> {
        let current = format!("{forward} {}", self.current_value());
        let probes = &mut self.walker.probes;
        match self.walker.locating.is_some() {
            true => projection_updates::located_sensitivity(
                probes,
                "request",
                request,
                leaf,
                Some(&current),
            ),
            false => projection_updates::as_sensitivity(probes, "request", request, leaf),
        }
    }
    /// The expression for the value that the policy of
    /// `Walker::candidate_policy` chooses for the node whose value the
    /// function `forward` gives, of the type `leaf`, and its request, of the
    /// type `request`. The edit pins the source that the policy reads.
    fn chosen_part(&mut self, leaf: &Ty, request: &Ty, forward: &str) -> Result<String, EditError> {
        let selector = self.walker.candidate_policy(leaf, request)?;
        self.walker.pin_typed_policy_expression(
            &selector,
            &candidates::policy_type(leaf, request, leaf.clone()),
        )?;
        Ok(format!("({selector}) ({forward} {}) request", self.current_value()))
    }
    /// The expression for the value of the type `value` that fits the request
    /// `wanted`, over the value `current`, where `wanted` is a request that
    /// the nodes so far put together. It is `Walker::materialize_over` where
    /// one of these requests can add an open element to a list
    /// (`Compiler::grows`), and `materialize` otherwise.
    pub(super) fn materialize_requests(
        &mut self,
        value: &Ty,
        wanted: &str,
        current: &str,
    ) -> Result<String, EditError> {
        match self.grows {
            true => self.walker.materialize_over(
                value,
                &constructor_rules::sensitivity_of(value),
                wanted,
                current,
            ),
            false => Ok(format!("Prelude.materialize {wanted} (Just {current})")),
        }
    }
    /// Record `path` as the path of a node that puts a request on the input,
    /// and return true if the part that it selects can hold the request of a
    /// node recorded before: one of the two paths starts with the other.
    /// Two paths part where they select another field, element or
    /// constructor of the same value. A step that matches a pattern on the
    /// whole value selects no part, and the comparison leaves it out. Where
    /// one path names a field and the other the same value by a constructor,
    /// the function answers true.
    fn meets(&mut self, path: &[projections::Projection]) -> bool {
        let steps = path
            .iter()
            .filter(|step| !matches!(step.kind, ProjectionKind::Match { .. }))
            .map(|step| step.kind.clone())
            .collect::<Vec<_>>();
        let parts = |a: &ProjectionKind, b: &ProjectionKind| match (a, b) {
            (ProjectionKind::Field(a), ProjectionKind::Field(b)) => a != b,
            (
                ProjectionKind::Tuple { index: a, .. },
                ProjectionKind::Tuple { index: b, .. },
            ) => a != b,
            (
                ProjectionKind::Constructor { name: a, index: i, .. },
                ProjectionKind::Constructor { name: b, index: j, .. },
            ) => a != b || i != j,
            _ => false,
        };
        let meets = self
            .landings
            .iter()
            .any(|earlier| !earlier.iter().zip(&steps).any(|(a, b)| parts(a, b)));
        self.landings.push(steps);
        meets
    }
    /// Declare the function that returns the request for the input from
    /// `current` when the companion has the request of every node, and
    /// return its name. The function takes the value that `current` holds
    /// the request for, and `current`.
    ///
    /// | `current` | The function returns |
    /// | --- | --- |
    /// | no part has the requests of two nodes | the request so far |
    /// | a part has the requests of two nodes or more | the request so far with `exactly` of the part of `value` at each such part, where `value` fits every collected request; `Nothing` where it fits one of them not, or where `materialize` returns `Nothing` |
    ///
    /// In a traversal that locates, the function returns `combine` of every
    /// collected request, and stops with an error where `combine` returns
    /// `Nothing`.
    ///
    /// `value` is the value that the function starts at the value of the
    /// input and passes through `materialize` with each collected request,
    /// in the order of the nodes.
    pub(super) fn combined(&mut self) -> Result<String, EditError> {
        let name = format!("{}Combine", self.prefix);
        let requested = self.requested();
        let value = requested.source();
        let request = constructor_rules::sensitivity_of(&requested).source();
        let carried = self.carried().source();
        if self.walker.locating.is_some() {
            let Some(open) = (self.walker.sensitivity_requests().open)(&requested) else {
                return Err(EditError::Internal("open request of a callback input".into()));
            };
            self.declarations.push_str(&format!(
                "{name} :: {value} -> {carried} -> Maybe {request}\n\
                 {name} original carried = case carried of\n\
                 \x20 (_, landed, _) -> {name}All original landed {open}\n\
                 {name}All :: {value} -> List ({value} -> Maybe {request}) -> {request} -> Maybe {request}\n\
                 {name}All original landed held = case landed of\n\
                 \x20 [] -> Just held\n\
                 \x20 lift : rest -> case lift original of\n\
                 \x20   Nothing -> {name}All original rest held\n\
                 \x20   Just lifted -> case Prelude.combine @{request} @{value} lifted held of\n\
                 \x20     Nothing -> error \"{}\"\n\
                 \x20     Just both -> {name}All original rest both\n",
                "two requests for one part of the argument of a callback have no combined request"
            ));
            return Ok(name);
        }
        if !self.closing {
            // No node adds a closing function: the request so far is the
            // request for the input.
            self.declarations.push_str(&format!(
                "{name} :: {value} -> {carried} -> Maybe ({request})\n{name} original carried = case carried of\n  (held, _, _) -> Just held\n"
            ));
            return Ok(name);
        }
        let next = self.materialize_requests(&requested, "lifted", "value")?;
        self.declarations.push_str(&format!(
            "{name} :: {value} -> {carried} -> Maybe ({request})\n\
             {name} original carried = case carried of\n\
             \x20 (held, landed, closes) -> case closes of\n\
             \x20   [] -> Just held\n\
             \x20   _ -> do\n\
             \x20     requests <- {name}Requests original landed []\n\
             \x20     value <- {name}Value requests original\n\
             \x20     if {name}Fits requests value then {name}Close closes value held else Nothing\n\
             {name}Requests :: {value} -> List ({value} -> Maybe ({request})) -> List ({request}) -> Maybe (List ({request}))\n\
             {name}Requests original landed requests = case landed of\n\
             \x20 [] -> Just requests\n\
             \x20 lift : rest -> do\n\
             \x20   lifted <- lift original\n\
             \x20   {name}Requests original rest (lifted : requests)\n\
             {name}Value :: List ({request}) -> {value} -> Maybe ({value})\n\
             {name}Value requests value = case requests of\n\
             \x20 [] -> Just value\n\
             \x20 lifted : rest -> do\n\
             \x20   next <- {next}\n\
             \x20   {name}Value rest next\n\
             {name}Fits :: List ({request}) -> {value} -> Bool\n\
             {name}Fits requests value = case requests of\n\
             \x20 [] -> True\n\
             \x20 lifted : rest -> Prelude.fits lifted value && {name}Fits rest value\n\
             {name}Close :: List ({value} -> {request} -> Maybe ({request})) -> {value} -> {request} -> Maybe ({request})\n\
             {name}Close closes value held = case closes of\n\
             \x20 [] -> Just held\n\
             \x20 close : rest -> do\n\
             \x20   closed <- close value held\n\
             \x20   {name}Close rest value closed\n"
        ));
        Ok(name)
    }
    /// Ask the computation of a value for what puts `request` at the part of
    /// the value that `path` selects (see the table of this module).
    fn computed_projection(
        &mut self,
        mut base: Site,
        path: &[projections::Projection],
        leaf: &Ty,
        request: &Ty,
        forward: &str,
    ) -> Result<String, EditError> {
        let original = format!("{forward}Aggregate");
        let (value, _) = self.forward(&base, &original)?;
        base.ty = Some(value.clone());
        let current = format!("{original} {}", self.current_value());
        let fitting = format!("fits request ({forward} value)");
        // A request that names one whole value gives one for the computed
        // value (`Walker::lift_projection`).
        let locating = self.walker.locating.is_some();
        let structural = match !locating
            && (base.whole == Whole::Yes || projection_updates::exact(request, leaf))
        {
            true => None,
            false => self.request_setter(
                path,
                &value,
                leaf,
                request,
                forward,
                &format!("{forward}AggregateAsk"),
            )?,
        };
        let open = (self.walker.sensitivity_requests().open)(&value);
        if let (Some((converted, setter)), Some(open)) = (structural, open) {
            let child = self.emit(base, &constructor_rules::sensitivity_of(&value))?;
            return Ok(format!(
                "do\n  wanted <- {converted}\n  aggregate <- {setter} False wanted {open} ({current})\n{}",
                indent(&self.then(
                    &format!("{} input current aggregate", child.unravel),
                    &fitting
                ))
            ));
        }
        let setter = self.setter(path, &value, leaf, &format!("{forward}AggregateSet"))?;
        let selector = self.walker.candidate_policy(leaf, request)?;
        self.walker.pin_typed_policy_expression(
            &selector,
            &candidates::policy_type(leaf, request, leaf.clone()),
        )?;
        if let Some(reason) = self.walker.incomparable(&value)? {
            return unsupported(&reason);
        }
        base.whole = Whole::Yes;
        let asked = self.walker.exact_type(&value);
        let whole = self.walker.exactly(&value, "aggregate");
        let child = self.emit(base, &asked)?;
        Ok(format!(
            "do\n  chosen <- ({selector}) {} request\n  aggregate <- {setter} chosen ({current})\n{}",
            format!("({forward} {})", self.current_value()),
            indent(&self.then(
                &format!("{} input current {whole}", child.unravel),
                &fitting
            ))
        ))
    }
    /// Declare the function that puts a `Sensitivity` request for the part
    /// that `path` selects, of the type `leaf`, into the `Sensitivity`
    /// request for a value of the type `value` that the body computes
    /// (`projection_updates::compile_request`). Returns the expression that
    /// converts `request`, of the type `asked`, to the request for the part,
    /// and the name of the function. Returns `None` where the request does
    /// not convert, where `value` has no `Sensitivity` instance
    /// (`sensitivity_problem`), where the path has a step with no
    /// `Sensitivity` constructor or a part with no open request, and where
    /// the declarations do not check.
    fn request_setter(
        &mut self,
        path: &[projections::Projection],
        value: &Ty,
        leaf: &Ty,
        asked: &Ty,
        forward: &str,
        prefix: &str,
    ) -> Result<Option<(String, String)>, EditError> {
        if self.walker.sensitivity_problem(value).is_some() {
            return Ok(None);
        }
        let ambient = self.metadata();
        let Some(converted) = self.as_sensitivity(asked, leaf, forward)? else {
            return Ok(None);
        };
        let requested = self.walker.sensitivity_requests();
        let Some((name, declarations)) = projection_updates::compile_request(
            &mut self.walker.probes,
            &ambient,
            path,
            value,
            leaf,
            prefix,
            &requested,
        )?
        else {
            return Ok(None);
        };
        self.walker.probes.declarations = ambient;
        match self.walker.probes.check(&declarations) {
            Ok(_) => {}
            Err(EditError::Check(_)) => return Ok(None),
            Err(error) => return Err(error),
        }
        self.declarations.push_str(&declarations);
        Ok(Some((converted, name)))
    }
    fn setter(
        &mut self,
        path: &[projections::Projection],
        value: &Ty,
        leaf: &Ty,
        prefix: &str,
    ) -> Result<String, EditError> {
        let ambient = self.metadata();
        let (name, declarations) = projection_updates::compile(
            &mut self.walker.probes,
            &ambient,
            path,
            value,
            leaf,
            prefix,
        )?;
        self.declarations.push_str(&declarations);
        Ok(name)
    }
}
