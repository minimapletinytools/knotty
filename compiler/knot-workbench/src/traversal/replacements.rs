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

/// The largest number of literals that `bind_literal_replacements` evaluates
/// in one query.
const LITERALS_PER_QUERY: usize = 32;

/// A literal of `Walker::replacements`: the key it has there, its span in the
/// candidate, its text in a query and the type the candidate's checker gave
/// it.
type TypedLiteral = ((u32, u32), knot_syntax::Span, String, Ty);

impl Walker<'_> {
    /// Evaluate the literals of `chunk` in one query, a tuple with one
    /// component for each, and return the value of each literal.
    ///
    /// Returns `None` when `chunk` has one literal, and when the query does
    /// not check or is larger than a query may be: the caller then evaluates
    /// each literal in a query of its own.
    fn literal_values(
        &mut self,
        chunk: &[TypedLiteral],
    ) -> Result<Option<Vec<Option<TypedValue>>>, EditError> {
        if chunk.len() < 2 {
            return Ok(None);
        }
        let texts = chunk.iter().map(|(_, _, text, _)| text.as_str());
        let tuple = format!("({})", texts.collect::<Vec<_>>().join(", "));
        let ty = Ty::Tuple(chunk.iter().map(|(_, _, _, ty)| ty.clone()).collect());
        let product = match self.probes.evaluate_lazy(&tuple, Some(&ty)) {
            Ok((product, _)) => product,
            Err(EditError::Check(_) | EditError::Parse(_) | EditError::SourceTooLarge) => {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        (0..chunk.len())
            .map(|field| self.probes.project_live(&product, Field::Index(field)).map(Some))
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// Evaluate each literal in `self.replacements` once and put a reference
    /// to its value in its place. One query evaluates up to
    /// `LITERALS_PER_QUERY` literals, so a candidate that writes many
    /// literals checks and links one query for them and not one for each.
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
                let number = |node: &CExpr| match node {
                    CExpr::IntLit(n) => Some(n.to_string()),
                    CExpr::FloatLit(n) => Some(format!("{}e{}", n.significand(), n.exponent())),
                    _ => None,
                };
                let text = match &expression.node {
                    CExpr::StringLit(text) => quoted(text),
                    // A negative number: the query negates the literal at
                    // the type of the whole expression, as the candidate
                    // does.
                    CExpr::Negate(inner) => format!("(-{})", number(&inner.node)?),
                    node => format!("({})", number(node)?),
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
        let mut typed = Vec::new();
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
            typed.push((key, span, text, ty));
        }
        for chunk in typed.chunks(LITERALS_PER_QUERY) {
            let values = match self.literal_values(chunk)? {
                Some(values) => values,
                None => {
                    let mut values = Vec::new();
                    for (_, _, text, ty) in chunk {
                        values.push(match self.probes.evaluate_lazy(text, Some(ty)) {
                            Ok((value, _)) => Some(value),
                            Err(EditError::Check(_) | EditError::Parse(_)) => None,
                            Err(error) => return Err(error),
                        });
                    }
                    values
                }
            };
            for ((key, span, _, _), value) in chunk.iter().zip(values) {
                let Some(value) = value else {
                    continue;
                };
                let name = self.probes.reference(&value)?;
                self.replacements
                    .insert(*key, Spanned::new(*span, CExpr::Var(Ref::Unresolved(name))));
            }
        }
        self.probes.declarations = declarations;
        Ok(())
    }
}
