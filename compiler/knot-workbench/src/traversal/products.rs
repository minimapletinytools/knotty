//! Product request policies are checked Knot functions. Source shape determines
//! only field identities; it does not determine a custom request's meaning.
use super::*;

/// Ordinary per-field unravel rule for a concrete tuple or record type.
/// A rule for one field takes its plain value. A rule for several fields takes
/// a tuple of plain values or of `Feed`s, in declaration order for a record.
/// Results use the same grouping.
#[derive(Clone, Debug)]
pub struct ProductRule {
    pub value_type: String,
    pub expression: String,
}
#[derive(Clone)]
pub(super) struct RegisteredProduct {
    expression: String,
    value: Ty,
}
impl Walker<'_> {
    pub(super) fn register_products(&mut self, rules: &[ProductRule]) -> Result<(), EditError> {
        for rule in rules {
            self.probes.declarations.clear();
            let source = format!(
                "product :: {}\nproduct = undefined\nrule0 =\n{}",
                rule.value_type,
                indent(&rule.expression)
            );
            let checked = self.probes.check(&source)?;
            let ty = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel("product".into()))
                .unwrap()
                .ty;
            let value = Ty::read(&mut checked.substitution.clone(), ty)?;
            let fields = match &value {
                Ty::Tuple(fields) => fields.clone(),
                record => self.probes.records().field_types(record).ok_or_else(|| {
                    EditError::Unsupported("product rule requires a tuple or record type".into())
                })?,
            };
            if fields.is_empty() {
                return unsupported("empty products have no editable fields");
            }
            let scheme = checked
                .schemes
                .get(&knot_checker::solve::SchemeKey::TopLevel("rule0".into()))
                .unwrap();
            if !scheme.vars.is_empty() || !scheme.constraints.is_empty() {
                return unsupported("product rules must specialize concretely");
            }
            let Ty::Function(_, rest) = Ty::read(&mut checked.substitution.clone(), scheme.ty)?
            else {
                return unsupported("product rule needs field feeds");
            };
            let Ty::Function(request, _) = *rest else {
                return unsupported("product rule needs an output request");
            };
            let input = if fields.len() == 1 {
                fields[0].clone()
            } else {
                Ty::Tuple(fields.clone())
            };
            let source = format!("{source}frame :: ({}, {})\nframe = undefined\nrequest :: {}\nrequest = undefined\n", value.source(), input.source(), request.source());
            let checked = self.probes.check(&source)?;
            call_frame::CallPlan::new(checked, fields.len())?
                .try_select(1)?
                .ok_or(EditError::RuleFailed)?;
            self.products.push(RegisteredProduct {
                expression: rule.expression.clone(),
                value,
            });
        }
        Ok(())
    }
    /// The rules registered for `value`, in registration order.
    pub(super) fn registered_products(&self, value: &Ty) -> Vec<String> {
        self.products
            .iter()
            .filter(|p| &p.value == value)
            .map(|p| p.expression.clone())
            .collect()
    }
}

impl Walker<'_> {
    /// Select the rule for a tuple construction: a registered product rule,
    /// the rule of `select_split_rule`, or, for a tuple of requests, the rule
    /// that sends each request to the element at its place. Returns the field
    /// sites, the rule and the type of its input requests.
    pub(super) fn default_product_rule(
        &mut self,
        site: &Site,
        request: &Ty,
    ) -> Result<(Vec<Site>, String, Ty), EditError> {
        let value = site
            .ty
            .as_ref()
            .ok_or_else(|| EditError::Internal("product type".into()))?;
        let (CExpr::Tuple(expressions), Ty::Tuple(types)) = (&site.expr.node, value) else {
            return unsupported("product source and checked shape disagree");
        };
        let mut children = expressions
            .iter()
            .zip(types)
            .enumerate()
            .map(|(i, (e, t))| Site {
                ty: Some(t.clone()),
                whole: site.whole.element(i),
                ..site.child(e)
            })
            .collect::<Vec<_>>();
        let rules = self.registered_products(value);
        if !rules.is_empty() {
            if let Some((rule, input)) = self.select_field_rule(site, &children, request, &rules)? {
                return Ok((children, rule, input));
            }
        }
        if let Some((rule, input)) = self.select_split_rule(site, None, &mut children, request)? {
            return Ok((children, rule, input));
        }
        if !matches!(request, Ty::Tuple(parts) if parts.len() == types.len()) {
            return unsupported("product request needs a matching shape or an explicit rule");
        }
        let names = (0..children.len())
            .map(|i| format!("field{i}"))
            .collect::<Vec<_>>();
        let pattern = group(&names);
        let expression = format!("\\_ request -> case request of\n  {pattern} -> Unravel {pattern}");
        let (expression, input) = self
            .select_field_rule(site, &children, request, &[expression])?
            .ok_or_else(|| {
                EditError::Check(
                    "generated product rule requires compatible field validators".into(),
                )
            })?;
        Ok((children, expression, input))
    }
}
