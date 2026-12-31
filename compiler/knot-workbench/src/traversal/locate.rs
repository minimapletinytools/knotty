//! The whip locating unravel (unravel-design.md §8, "The located request").
//!
//! `SourceEditor::locate` unravels a request for an object of the output to
//! a top-level binding, the target, and returns the request that arrives there.
//! It edits no source. It runs the traversal of an edit with
//! `Walker::locating` set, which changes the traversal as follows:
//!
//! | Where | An edit | `locate` |
//! | --- | --- | --- |
//! | the current value fits the request | stops | continues |
//! | the request is open (`Walker::open_request`) | stops, because every value fits | stops |
//! | the target | continues into its definition | records the request and stops |
//! | a literal, or a value that an edit replaces as a whole | writes a value | stops |
//! | a snag, or an expression with no unravel | pins an input and starts again, or fails | stops there, and continues with the other parts of the output |
//! | requests of two nodes of a callback for one part of its argument | go through one exact value | go through `combine` |
//!
//! A companion that the engine generates for a callback makes the same
//! changes (`body::Compiler`).
use super::*;

/// What a traversal of `SourceEditor::locate` finds.
pub(super) struct Locating {
    target: GlobalName,
    /// The requests that arrived at the target, with their types.
    arrived: Vec<(TypedValue, Ty)>,
    /// The types that the target has where a request arrived. A polymorphic
    /// target can have several.
    types: Vec<Ty>,
    stopped: Vec<String>,
}
/// The located request for the target of `SourceEditor::locate`.
pub struct Located {
    /// The request as source text that names every type and constructor by its
    /// module, as a `Request` of an edit does. An application applies a
    /// whipping function to the expression to get the request of an edit.
    pub request: Request,
    /// The number of requests that arrived at the target. The located request
    /// is open where it is 0.
    pub arrived: usize,
    /// The reasons, each one once, for the parts of the output whose unravel
    /// stopped at a snag or at an expression with no unravel, and for each expression that reads
    /// the target and that the request does not go through: one that a callback
    /// captures, or one that an edit replaces as a whole.
    ///
    /// A snag inside a callback is not in the list: the companion of the
    /// callback leaves that part of its argument open. The list can name an
    /// expression of a callback that the callback does not evaluate, such as
    /// a branch that it does not take.
    pub stopped: Vec<String>,
    pub usage: crate::unravel::EditUsage,
}

impl crate::operation::ValueType {
    /// The type as source text that names every type by its module, as the
    /// `type_name` of a `Request` does.
    pub fn source(&self) -> String {
        Ty::from_value(self).source()
    }
}
impl SourceEditor {
    /// The value of `expression`, an expression over the modules of `snapshot`
    /// by their full names, as a `Request` is. An application reads the
    /// current value of a becket with it: the value for which the annotated
    /// expression fits the request of the whipping function.
    pub fn evaluate(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        expression: &str,
        type_name: &str,
        limits: EditLimits,
    ) -> Result<Data, EditError> {
        if context.snapshot != snapshot.id() {
            return Err(EditError::StaleRevision);
        }
        let mut w = self.walker(snapshot, context, &limits, &Default::default());
        let ty = w.written_request_type(type_name)?;
        w.probes.declarations.clear();
        Ok(w.probes.evaluate(expression, Some(&ty))?.0)
    }

    /// Unravel `object`, a request for a top-level binding of the entry
    /// module, to `target`, another one, and return the request that arrives
    /// there as a request of the type `request_type`.
    ///
    /// The request of `object` names the object that the user selected: it
    /// is `exactly` the current value of the object, and open for the rest of
    /// the output.
    ///
    /// Where several requests arrive, `combine` makes one of them. Where none
    /// arrives, the located request is `anything`. The function returns an
    /// error that gives the reason where two requests have no combined
    /// request, and where a request does not convert to `request_type`.
    pub fn locate(
        &self,
        snapshot: &ProjectSnapshot,
        context: &PreparedContext,
        object: OutputRequest<'_>,
        target: &str,
        request_type: &str,
        limits: EditLimits,
    ) -> Result<Located, EditError> {
        if context.snapshot != snapshot.id() {
            return Err(EditError::StaleRevision);
        }
        if snapshot.sources()[snapshot.entry_path()].len() > limits.source_bytes {
            return Err(EditError::SourceTooLarge);
        }
        let walks = std::rc::Rc::new(source_walks::Walks::default());
        let mut w = self.walker(snapshot, context, &limits, &walks);
        w.prepare_rules(self)?;
        let wanted = w.written_request_type(request_type)?;
        let (site, request, ty) = w.prepare_output(object, None)?;
        let target = GlobalName {
            module: snapshot.graph.entry().program.canonical.name.clone(),
            name: target.into(),
        };
        let locating = Locating {
            target,
            arrived: vec![],
            types: vec![],
            stopped: vec![],
        };
        let whole = locating.target.name == object.output;
        w.locating = Some(locating);
        if whole {
            w.arrive(site.ty.as_ref(), request, ty)?;
        } else {
            w.walk(site, request, ty)?;
        }
        walks.check()?;
        let found = w.locating.take().expect("set above");
        let arrived = found.arrived.len();
        let value = w.target_type(&found, &wanted)?;
        let located = w.combine_arrived(found.arrived, &value, &found.target.name)?;
        let (request, _) = w.convert_located(located, &value, &wanted)?;
        // Evaluate the whole request: `combine` of a companion can end in an
        // error in any part of it.
        let expression = w.probes.decode_live(&request)?.source()?;
        Ok(Located {
            request: Request {
                expression,
                type_name: wanted.source(),
            },
            arrived,
            stopped: found.stopped,
            usage: w.probes.usage,
        })
    }
}
impl Walker<'_> {
    fn written_request_type(&mut self, written: &str) -> Result<Ty, EditError> {
        self.probes.declarations.clear();
        let checked = self
            .probes
            .check(&format!("located :: {written}\nlocated = undefined\n"))?;
        let key = knot_checker::solve::SchemeKey::TopLevel("located".into());
        let scheme = checked
            .schemes
            .get(&key)
            .ok_or_else(|| EditError::Internal("type of a located request".into()))?;
        Ty::read(&mut checked.substitution.clone(), scheme.ty)
    }
    /// One request that asks for what each request of `arrived` asks for,
    /// and its type. `value` is the type of the binding `target`.
    ///
    /// | Requests | Result |
    /// | --- | --- |
    /// | none | `anything` |
    /// | all of one type | `combine` at that type |
    /// | of different types | `combine` of the `Sensitivity` request that each converts to |
    fn combine_arrived(
        &mut self,
        mut arrived: Vec<(TypedValue, Ty)>,
        value: &Ty,
        target: &str,
    ) -> Result<(TypedValue, Ty), EditError> {
        let sensitivity = constructor_rules::sensitivity_of(value);
        if arrived.is_empty() {
            self.probes.declarations.clear();
            let open = format!("Prelude.anything @{}", value.source());
            return self.probes.evaluate_lazy(&open, Some(&sensitivity));
        }
        if arrived.iter().any(|(_, ty)| *ty != arrived[0].1) {
            arrived = arrived
                .into_iter()
                .map(|located| self.convert_located(located, value, &sensitivity))
                .collect::<Result<_, _>>()?;
        }
        let mut requests = arrived.into_iter();
        let (mut request, ty) = requests.next().expect("not empty");
        let combine = format!("Prelude.combine @{} @{}", ty.source(), value.source());
        let answer = Ty::Named("Maybe".into(), vec![ty.clone()]);
        for (next, _) in requests {
            let both = self.probes.call_typed(&combine, &[request, next], &answer)?;
            request = match self.probes.maybe_payload(&both, &ty)? {
                Some(both) => both,
                None => {
                    return unsupported(&format!(
                        "two requests of the type {} arrive at {target}, and `combine` returns Nothing for them",
                        ty.display()
                    ))
                }
            };
        }
        Ok((request, ty))
    }
    /// The request `located` for a value of the type `value`, converted to the
    /// type `wanted` through one declared conversion where it has another type.
    fn convert_located(
        &mut self,
        (request, ty): (TypedValue, Ty),
        value: &Ty,
        wanted: &Ty,
    ) -> Result<(TypedValue, Ty), EditError> {
        if ty == *wanted {
            return Ok((request, ty));
        }
        let sensitivity = constructor_rules::sensitivity_of(value);
        if ty == *value {
            // A value is a request for exactly itself.
            let exactly = format!("Prelude.exactly @{}", value.source());
            let request = self.probes.call_typed(&exactly, &[request], &sensitivity)?;
            return self.convert_located((request, sensitivity), value, wanted);
        }
        // The type of a conversion can leave the type of the value open.
        let method = if *wanted == sensitivity {
            match projection_updates::located_sensitivity(
                &mut self.probes,
                "request",
                &ty,
                value,
                None,
            )? {
                Some(converted) => format!("\\request -> {converted}"),
                None => {
                    return unsupported(&format!(
                        "a request of the type {} has no conversion to {}",
                        ty.display(),
                        wanted.display()
                    ))
                }
            }
        } else if ty == sensitivity {
            format!("Prelude.fromSensitivity @{} @{}", wanted.source(), value.source())
        } else {
            return unsupported(&format!(
                "a request of the type {} does not convert to {}: a conversion starts or ends at {}",
                ty.display(),
                wanted.display(),
                sensitivity.display()
            ));
        };
        let answer = Ty::Named("Maybe".into(), vec![wanted.clone()]);
        let converted = match self.probes.call_typed(&method, &[request], &answer) {
            Err(EditError::Check(_)) => {
                return unsupported(&format!(
                    "a request of the type {} has no conversion to {}",
                    ty.display(),
                    wanted.display()
                ))
            }
            converted => converted?,
        };
        match self.probes.maybe_payload(&converted, wanted)? {
            Some(request) => Ok((request, wanted.clone())),
            None => unsupported(&format!(
                "the conversion of the located request from {} to {} returns Nothing",
                ty.display(),
                wanted.display()
            )),
        }
    }
    /// The open request of the request type `ty`, as source text that is a
    /// pattern and an expression. `None` for a type whose open request the
    /// engine does not know, such as a request type that a program declares.
    ///
    /// `value` is the type of the value that the request is for, where the
    /// caller knows it. A request of the type of the value is a request for
    /// exactly one value: `Nothing` for a `Maybe Int` is not open.
    pub(super) fn open_request(&self, ty: &Ty, value: Option<&Ty>) -> Option<String> {
        if value == Some(ty) {
            return None;
        }
        match ty {
            Ty::Named(name, args) => match (name.as_str(), args.as_slice()) {
                (knot_canonical::derived::FAMILY, [value]) => {
                    (self.sensitivity_requests().open)(value)
                }
                ("Maybe", [_]) => Some("Prelude.Nothing".into()),
                ("ListConstriction", [_]) => Some("Prelude.AnyRemainder".into()),
                ("MaybeRequest", [_]) => Some("Prelude.NoRequest".into()),
                _ => None,
            },
            Ty::Tuple(parts) => {
                let values = match value {
                    Some(Ty::Tuple(values)) if values.len() == parts.len() => Some(values),
                    _ => None,
                };
                let open = parts
                    .iter()
                    .enumerate()
                    .map(|(i, part)| self.open_request(part, values.map(|values| &values[i])));
                Some(group(&open.collect::<Option<Vec<_>>>()?))
            }
            _ => None,
        }
    }
    /// True if the request `r` of the type `t`, for a value of the type
    /// `value`, is the open request (`Walker::open_request`).
    pub(super) fn is_open(
        &mut self,
        r: &TypedValue,
        t: &Ty,
        value: Option<&Ty>,
    ) -> Result<bool, EditError> {
        let Some(open) = self.open_request(t, value) else {
            return Ok(false);
        };
        let answer = self.probes.call_typed(
            &format!("\\request -> case request of\n  {open} -> True\n  _ -> False"),
            std::slice::from_ref(r),
            &Ty::Named("Bool".into(), vec![]),
        )?;
        Ok(self.probes.constructor_live(&answer)?.0.name == "True")
    }
    /// True if `name` is the target of this traversal.
    pub(super) fn is_target(&self, name: &GlobalName) -> bool {
        self.locating.as_ref().is_some_and(|l| l.target == *name)
    }
    /// Record a request that arrives at the target. `value` is the type of
    /// the target there.
    pub(super) fn arrive(
        &mut self,
        value: Option<&Ty>,
        request: TypedValue,
        ty: Ty,
    ) -> Result<(), EditError> {
        let Some(request) = self.flat_request(request, ty)? else {
            return Ok(());
        };
        if let Some(locating) = &mut self.locating {
            locating.arrived.push(request);
            if let Some(value) = value.filter(|value| !locating.types.contains(value)) {
                locating.types.push(value.clone());
            }
        }
        Ok(())
    }
    /// The type of the target: the one that it has where the requests
    /// arrived, or its declared type where none did.
    fn target_type(&mut self, found: &Locating, wanted: &Ty) -> Result<Ty, EditError> {
        match found.types.as_slice() {
            [value] => return Ok(value.clone()),
            [first, second, ..] => {
                return unsupported(&format!(
                    "requests arrive at {} at the types {} and {}, and a located request has one type",
                    found.target.name,
                    first.display(),
                    second.display()
                ))
            }
            [] => {}
        }
        // The declared type of a polymorphic target is not concrete.
        if let Ty::Named(name, args) = wanted {
            if let (knot_canonical::derived::FAMILY, [value]) = (name.as_str(), args.as_slice()) {
                return Ok(value.clone());
            }
        }
        let site = self.output_site(&found.target.name)?;
        Ok(site.ty.expect("an output has a type"))
    }
    /// The same request without a `MaybeRequest` around it, and with one
    /// `MaybeRequest` around each request for an element of a list where it
    /// has several. Each unravel that rearranges a list, such as `🧶reverse`,
    /// adds one, and `ToSensitivity` takes one. Returns `None` for
    /// `NoRequest`.
    pub(super) fn flat_request(
        &mut self,
        mut request: TypedValue,
        mut ty: Ty,
    ) -> Result<Option<(TypedValue, Ty)>, EditError> {
        loop {
            if let Some(inner) = maybe_requests::payload(&ty).cloned() {
                if self.probes.constructor_live(&request)?.0.name == "NoRequest" {
                    return Ok(None);
                }
                request = self.held_request(request, &inner)?;
                ty = inner;
                continue;
            }
            let twice = match &ty {
                Ty::Named(name, args) if name == "ListConstriction" => args
                    .first()
                    .and_then(maybe_requests::payload)
                    .filter(|once| maybe_requests::payload(once).is_some()),
                _ => None,
            };
            let Some(once) = twice else {
                return Ok(Some((request, ty)));
            };
            let flat = Ty::Named("ListConstriction".into(), vec![once.clone()]);
            request = self.probes.call_typed(
                "\\request ->\n  let one slot = case slot of\n        NoRequest -> NoRequest\n        JustRequest held -> held\n      flat rest = case rest of\n        AnyRemainder -> AnyRemainder\n        ExactEnd -> ExactEnd\n        Prepend slot more -> Prepend (one slot) (flat more)\n  in flat request",
                &[request],
                &flat,
            )?;
            ty = flat;
        }
    }
    /// Record that the request stops at `site`, if the value of `site` reads
    /// the target. `how` completes the sentence "an expression that reads ...".
    pub(super) fn stop_reading(&mut self, site: &Site, how: &str) -> Result<(), EditError> {
        let Some(target) = self.locating.as_ref().map(|l| l.target.clone()) else {
            return Ok(());
        };
        if site.projections.is_empty()
            && matches!(
                site.expr.node,
                CExpr::IntLit(_)
                    | CExpr::FloatLit(_)
                    | CExpr::StringLit(_)
                    | CExpr::Unit
                    | CExpr::Ctor(_)
            )
        {
            return Ok(());
        }
        let ty = match &site.ty {
            Some(ty) => ty.clone(),
            None => Ty::from_value(self.source_value(site)?.value_type()),
        };
        let (source, helpers) = self.render_site_typed(site, "twineLocateType")?;
        let read = self
            .probes
            .dependency_globals(&source, &ty, &helpers, &mut 0)?;
        self.probes.declarations.clear();
        if read.contains(&knot_core::Global::Value(target.clone())) {
            self.stop_part(unsupported(&format!(
                "an expression that reads {} {how}",
                target.name
            )))?;
        }
        Ok(())
    }
    /// The result of the unravel of one part of the output. In a traversal of
    /// `SourceEditor::locate`, record a snag or an expression with no unravel
    /// and return `Ok`, so that the traversal continues with the other parts.
    pub(super) fn stop_part(&mut self, result: Result<(), EditError>) -> Result<(), EditError> {
        match (&mut self.locating, result) {
            (
                Some(locating),
                Err(cause @ (EditError::RuleFailed | EditError::Unsupported(_))),
            ) => {
                let reason = match cause {
                    EditError::Unsupported(reason) => reason,
                    _ => "an unravel snagged".into(),
                };
                if !locating.stopped.contains(&reason) {
                    locating.stopped.push(reason);
                }
                Ok(())
            }
            (_, result) => result,
        }
    }
}
