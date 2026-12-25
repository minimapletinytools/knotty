//! Reuse the source walker's checked field policies in generated Knot helpers.
use super::*;

impl Compiler<'_, '_> {
    pub(super) fn translated(
        &mut self,
        site: &Site,
        forward: &str,
        expression: String,
        request: &Ty,
        output: Ty,
    ) -> Result<String, EditError> {
        self.walker.pin_typed_policy_expression(
            &expression,
            &candidates::policy_type(site.ty.as_ref().unwrap(), request, output.clone()),
        )?;
        let child = self.emit(site.clone(), &output)?;
        Ok(format!("do\n  translated <- ({expression}) {} request\n  (candidate, guard) <- {} input current translated\n  pure (candidate, \\value -> guard value && fits request ({forward} value))", self.state(forward), child.unravel))
    }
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
        children: Vec<Site>,
        request: &Ty,
        forward: &str,
    ) -> Result<String, EditError> {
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
            return self.unravel_apply(&rule, children, input, forward);
        }
        if let Some((rule, input)) =
            self.walker.select_record_rule(site, &children, request)?
        {
            return self.unravel_apply(&rule, children, input, forward);
        }
        let value = site.ty.as_ref().unwrap();
        let types = children
            .iter()
            .map(|c| {
                c.ty.clone().ok_or_else(|| {
                    EditError::Unsupported("generated constructor needs concrete fields".into())
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some((rule, input)) =
            self.walker
                .select_list_rule(site, constructor, &children, request)?
        {
            return self.unravel_apply(&rule, children, input, forward);
        }
        if request != &optional(value.clone()) {
            return unsupported("generated constructor needs a registered unravel rule");
        }
        if children.is_empty() {
            return Ok(format!("if fits request ({forward} current) then Just (current, \\value -> fits request ({forward} value)) else Nothing"));
        }
        let rule = constructor_rules::exact_constructor_rule(constructor, &types);
        let (rule, input) = self
            .walker
            .select_field_rule(site, &children, request, &[rule])?
            .ok_or(EditError::RuleFailed)?;
        self.unravel_apply(&rule, children, input, forward)
    }
    /// Unravel a `ListConstriction` request at a list literal or `head : tail`
    /// in generated callback code. That code keeps a list's shape: it takes a
    /// request that converts to a positional one, and fails for one that
    /// rearranges the list. A call is given the request as it is.
    pub(super) fn list_request(
        &mut self,
        site: Site,
        request: &Ty,
        element: &Ty,
    ) -> Result<Node, EditError> {
        let simple = Ty::Named("SimpleListConstriction".into(), vec![element.clone()]);
        let child = self.emit(site, &simple)?;
        let name = format!("{}Positional", child.unravel);
        let result = Ty::Tuple(vec![
            self.input.clone(),
            Ty::Function(
                Box::new(self.input.clone()),
                Box::new(Ty::Named("Bool".into(), vec![])),
            ),
        ]);
        self.declarations.push_str(&format!("{name} :: {} -> {} -> {} -> {}\n{name} input current request = case Prelude.makeSimpleListConstrictionFromListConstriction ({} {}) request of\n  Nothing -> Nothing\n  Just simple -> {} input current simple\n", Ty::feed(&self.input).source(), self.input.source(), request.source(), optional(result).source(), child.forward, self.current_value(), child.unravel));
        Ok(Node {
            unravel: name,
            ..child
        })
    }
    pub(super) fn field(&mut self, site: Site, request: &Ty) -> Result<Node, EditError> {
        if let Some(inner) = field_requests::payload(request) {
            let child = self.emit(site, inner)?;
            let name = format!("{}Demand", child.unravel);
            let result = Ty::Tuple(vec![
                self.input.clone(),
                Ty::Function(
                    Box::new(self.input.clone()),
                    Box::new(Ty::Named("Bool".into(), vec![])),
                ),
            ]);
            self.declarations.push_str(&format!("{name} :: {} -> {} -> {} -> {}\n{name} input current request = case request of\n  NoRequest -> Just (current, \\_ -> True)\n  RequestField constraint -> {} input current constraint\n", Ty::feed(&self.input).source(), self.input.source(), request.source(), optional(result).source(), child.unravel));
            return Ok(Node {
                unravel: name,
                ..child
            });
        }
        self.emit(site, request)
    }
}
