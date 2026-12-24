//! Map original edit sites to expressions from the checked candidate revision.
//! Spans locate an explicit source replacement, never a runtime activation.
use super::*;
use knot_canonical::ast::CModule;

pub(super) fn checked(
    patches: &[LiteralPatch],
    locations: &recipes::Locations,
    candidate: &CModule,
) -> Result<BTreeMap<(u32, u32), Spanned<CExpr>>, EditError> {
    let mut wanted = BTreeMap::new();
    let mut shift = 0i64;
    for patch in patches {
        let start = u32::try_from(i64::from(patch.span.start) + shift)
            .map_err(|_| EditError::SourceTooLarge)?;
        let end = start
            .checked_add(
                u32::try_from(patch.replacement.len()).map_err(|_| EditError::SourceTooLarge)?,
            )
            .ok_or(EditError::SourceTooLarge)?;
        let key = (patch.span.start, patch.span.end);
        let spans = locations
            .get(&key)
            .ok_or_else(|| EditError::Internal("missing source patch locations".into()))?;
        for (original, relative) in spans {
            if relative.end > end - start {
                return Err(EditError::Internal(
                    "source patch location outside replacement".into(),
                ));
            }
            wanted
                .entry((start + relative.start, start + relative.end))
                .or_insert_with(Vec::new)
                .push(*original);
        }
        shift += i64::from(end - start) - i64::from(patch.span.end - patch.span.start);
    }
    let mut result = BTreeMap::new();
    for expression in crate::edit_domain::expressions(candidate) {
        if let Some(originals) = wanted.remove(&(expression.span.start, expression.span.end)) {
            for original in originals {
                result.insert(original, expression.clone());
            }
        }
    }
    if !wanted.is_empty() {
        return Err(EditError::Internal(
            "replacement has no complete checked candidate expression".into(),
        ));
    }
    Ok(result)
}

impl Walker<'_> {
    /// Evaluate each literal in `self.replacements` once and put a reference
    /// to its value in its place.
    ///
    /// A query that renders the candidate's source then names the value
    /// where it used to write the literal, so two candidates that differ
    /// only in the literal send the same query text, and the second finds
    /// the query already checked. The value has the type the candidate's
    /// checker gave the literal.
    ///
    /// A literal stays as written when that type is not one concrete type
    /// (the literal is in the body of a polymorphic function), when more
    /// than one expression of `candidate` has the literal's span, or when
    /// the query that evaluates it does not check.
    pub(super) fn bind_literal_replacements(
        &mut self,
        candidate: &ProjectSnapshot,
    ) -> Result<(), EditError> {
        use knot_checker::program::NodeKind;
        let literals = self
            .replacements
            .iter()
            .filter_map(|(key, expression)| {
                let text = match &expression.node {
                    CExpr::IntLit(n) => format!("({n})"),
                    CExpr::FloatLit(n) => format!("({}e{})", n.significand(), n.exponent()),
                    CExpr::StringLit(text) => quoted(text),
                    _ => return None,
                };
                Some((*key, expression.span, text))
            })
            .collect::<Vec<_>>();
        if literals.is_empty() {
            return Ok(());
        }
        let program = &candidate.graph.entry().program;
        let mut substitution = program.substitution.clone();
        let declarations = std::mem::take(&mut self.probes.declarations);
        for (key, span, text) in literals {
            let mut nodes = program
                .nodes
                .values()
                .filter(|node| node.kind == NodeKind::Expression && node.span == span);
            let (Some(node), None) = (nodes.next(), nodes.next()) else {
                continue;
            };
            let Some(Ok(ty)) = node.ty.map(|ty| Ty::read(&mut substitution, ty)) else {
                continue;
            };
            let value = match self.probes.evaluate_lazy(&text, Some(&ty)) {
                Ok((value, _)) => value,
                Err(EditError::Check(_) | EditError::Parse(_)) => continue,
                Err(error) => return Err(error),
            };
            let name = self.probes.reference(&value)?;
            self.replacements
                .insert(key, Spanned::new(span, CExpr::Var(Ref::Unresolved(name))));
        }
        self.probes.declarations = declarations;
        Ok(())
    }
}
