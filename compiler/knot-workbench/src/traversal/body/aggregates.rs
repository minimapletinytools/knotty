//! Reuse the source walker's checked field policies in generated Knot helpers.
use super::*;

impl Compiler<'_, '_> {
    pub(super) fn state(&self, forward: &str) -> String {
        records::feed(
            &format!("{forward} {}", self.current_value()),
            &self.input_pin(forward),
        )
    }
    pub(super) fn constructed(
        &mut self,
        site: &Site,
        constructor: &GlobalName,
        mut children: Vec<Site>,
        request: &Ty,
        forward: &str,
    ) -> Result<String, EditError> {
        for child in &mut children {
            child.whole = Whole::No;
        }
        if let Some((rule, input)) =
            self.walker
                .select_constructor_rule(site, constructor, &children, request)?
        {
            self.walker.pin_typed_policy_expression(
                &rule,
                &candidates::rule_type(
                    children.iter().map(|child| child.ty.clone().unwrap()),
                    request,
                    input.clone(),
                ),
            )?;
            return self.unravel_apply(&rule, children, input, forward, None);
        }
        if let Some((rule, input)) =
            self.walker
                .select_registered_record_rule(site, &children, request)?
        {
            return self.unravel_apply(&rule, children, input, forward, None);
        }
        if let Some((rule, input)) =
            self.walker
                .select_split_rule(site, Some(constructor), &mut children, request)?
        {
            return self.unravel_apply(&rule, children, input, forward, None);
        }
        if let Some((rule, input)) =
            self.walker.select_record_rule(site, &children, request)?
        {
            return self.unravel_apply(&rule, children, input, forward, None);
        }
        let value = site.ty.as_ref().unwrap();
        if children.iter().any(|child| child.ty.is_none()) {
            return unsupported("generated constructor needs concrete fields");
        }
        // A `Sensitivity` request for a list holds a `ListConstriction`,
        // which the rule for `:` takes: the declared conversion reads it.
        let held = match value {
            Ty::Named(name, elements)
                if name == "List"
                    && elements.len() == 1
                    && request == &constructor_rules::sensitivity_of(value) =>
            {
                Some(Ty::Named(
                    "ListConstriction".into(),
                    vec![constructor_rules::sensitivity_of(&elements[0])],
                ))
            }
            _ => None,
        };
        if let Some((rule, input)) = self.walker.select_list_rule(
            site,
            constructor,
            &children,
            held.as_ref().unwrap_or(request),
        )? {
            let converter = held.map(|held| {
                let conversion = knot_checker::annotation::unravel::Conversion::FromSensitivity;
                self.converter(conversion, request, &held, forward)
            });
            return self.unravel_apply(&rule, children, input, forward, converter);
        }
        unsupported("generated constructor needs a registered unravel rule")
    }
    pub(super) fn maybe_request(&mut self, site: Site, request: &Ty) -> Result<Node, EditError> {
        if let Some(inner) = maybe_requests::payload(request) {
            let child = self.emit(site, inner)?;
            let name = format!("{}Demand", child.unravel);
            self.declarations.push_str(&format!("{name} :: {} -> {} -> {} -> {}\n{name} input current request = case request of\n  NoRequest -> {}\n  JustRequest constraint -> {} input current constraint\n", Ty::feed(&self.input).source(), self.carried().source(), request.source(), optional(self.returned()).source(), self.keep("True"), child.unravel));
            return Ok(Node {
                unravel: name,
                ..child
            });
        }
        self.emit(site, request)
    }
}
