//! Instance materialization and default structural value updates.
use super::*;

impl Walker<'_> {
    pub(super) fn reject_retired_materializers(&self) -> Result<(), EditError> {
        for module in &self.snapshot.graph.modules {
            for decl in &module.program.canonical.decls {
                let retired = match &decl.node {
                    CDecl::Fn(f) => f.annotations.iter().any(|a| a.key == "materialize"),
                    CDecl::Instance(i) => i
                        .methods
                        .iter()
                        .any(|f| f.annotations.iter().any(|a| a.key == "materialize")),
                    _ => false,
                };
                if retired {
                    return unsupported("@materialize source templates were removed; implement Constriction.materialize instead");
                }
            }
        }
        Ok(())
    }
    pub(super) fn choose_candidate(
        &mut self,
        site: &Site,
        request: &TypedValue,
        request_type: &Ty,
    ) -> Result<materialization::Materialized, EditError> {
        let (source, helpers) = self.render_site_typed(site, "twineCandidateType")?;
        let value_type = if let Some(ty) = &site.ty {
            ty.clone()
        } else {
            self.probes.declarations = helpers.clone();
            let checked = self
                .probes
                .check(&format!("current =\n{}", indent(&source)))?;
            let ty = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel("current".into()))
                .unwrap()
                .ty;
            Ty::read(&mut checked.substitution.clone(), ty)?
        };
        let output = Ty::Named("Maybe".into(), vec![value_type.clone()]);
        // The policy is ordinary Knot code. Its checked specialization
        // determines applicability. No conversion is tried.
        let selector = self.candidate_policy(&value_type, request_type)?;
        // Called only at writable, unpinned sites. Captures are rejected
        // before policy execution; final obligations independently retain pins.
        self.probes.declarations = format!(
            "{helpers}current :: {}\ncurrent =\n{}state :: {}\nstate = {}\nrequest :: {}\nrequest = {}\n",
            value_type.source(), indent(&source), Ty::feed(&value_type).source(), records::feed("current", "Nothing"), request_type.source(), self.probes.reference(request)?
        );
        let (proposal, _) = self.probes.evaluate_lazy_call(
            &selector,
            &[
                ("state", Ty::feed(&value_type)),
                ("request", request_type.clone()),
            ],
            &output,
        )?;
        let candidate = self
            .probes
            .maybe_payload(&proposal, &value_type)?
            .ok_or(EditError::RuleFailed)?;
        self.probes
            .materialize_live(&candidate, &self.snapshot.graph.entry().program.canonical)
    }
}

impl Walker<'_> {
    /// The source of the policy that chooses the value of the type `value`
    /// to write for a request of the type `request` over the current value,
    /// which the first argument of the policy feeds.
    ///
    /// The policy is `CANDIDATE_POLICY`, or the function that
    /// `growth_policy` returns where it returns one: the value has a list
    /// that can grow by the `default` of its element type.
    pub(super) fn candidate_policy(
        &mut self,
        value: &Ty,
        request: &Ty,
    ) -> Result<String, EditError> {
        Ok(match self.growth_policy(value, request)? {
            Some(list) => format!("(\\input request -> {list} request (case input of\n  Prelude.Feed current _ -> current))"),
            None => CANDIDATE_POLICY.into(),
        })
    }
    /// The expression of the type `Maybe value` for the value that the policy
    /// of `candidate_policy` chooses. `wanted` is the expression for the
    /// request, of the type `request`, and `current` the one for the current
    /// value. Each is a name or stands in parentheses.
    pub(super) fn materialize_over(
        &mut self,
        value: &Ty,
        request: &Ty,
        wanted: &str,
        current: &str,
    ) -> Result<String, EditError> {
        Ok(match self.growth_policy(value, request)? {
            Some(list) => format!("{list} {wanted} {current}"),
            None => format!("Prelude.materialize {wanted} (Just {current})"),
        })
    }
}

/// Monomorphic policy contract used by dependency checking as well as execution.
/// A policy chooses a value and answers in `Maybe`; only rules answer in
/// `Unravelled`.
pub(super) fn policy_type(value: &Ty, request: &Ty, output: Ty) -> Ty {
    Ty::Function(
        Box::new(Ty::feed(value)),
        Box::new(Ty::Function(
            Box::new(request.clone()),
            Box::new(Ty::Named("Maybe".into(), vec![output])),
        )),
    )
}
/// The type of a rule as its author wrote it: over plain values, or feeds.
pub(super) fn written_rule_type(
    values: impl IntoIterator<Item = Ty>,
    request: &Ty,
    output: Ty,
    plain: bool,
) -> Ty {
    if !plain {
        return rule_type(values, request, output);
    }
    let mut values = values.into_iter().collect::<Vec<_>>();
    let state = if values.len() == 1 {
        values.pop().unwrap()
    } else {
        Ty::Tuple(values)
    };
    Ty::Function(
        Box::new(state),
        Box::new(Ty::Function(
            Box::new(request.clone()),
            Box::new(Ty::Named("Unravelled".into(), vec![output])),
        )),
    )
}
pub(super) fn rule_type(values: impl IntoIterator<Item = Ty>, request: &Ty, output: Ty) -> Ty {
    let mut states = values
        .into_iter()
        .map(|v| Ty::feed(&v))
        .collect::<Vec<_>>();
    let state = if states.len() == 1 {
        states.pop().unwrap()
    } else {
        Ty::Tuple(states)
    };
    Ty::Function(
        Box::new(state),
        Box::new(Ty::Function(
            Box::new(request.clone()),
            Box::new(Ty::Named("Unravelled".into(), vec![output])),
        )),
    )
}

/// The source of the policy that chooses the value to write over the current
/// one, which its first argument feeds: `materialize` of the request's
/// `Constriction` instance with `Just` of the current value. Every caller
/// writes over an expression of the program, so every caller has a current
/// value to pass. `Walker::candidate_policy` returns another policy for a
/// list that can grow by the `default` of its element type.
const CANDIDATE_POLICY: &str =
    "(\\input request -> Prelude.materialize request (Prelude.Just (case input of\n  Prelude.Feed current _ -> current)))";
