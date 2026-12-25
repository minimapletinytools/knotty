//! `ListConstriction` requests: the list request that says where each element
//! of the new list came from (unravel-design.md §7, "List requests").
//!
//! Unravels written in Knot convert between this request and the positional
//! `SimpleListConstriction`; the engine hands the request to them as it is.
//! The engine reads the type here and nowhere else:
//!
//! - `rearranges` checks an arrangement's indices and says whether `fits` may
//!   skip the request, and `holds_arrangement` says the same for a request
//!   with an arrangement inside it
//! - `open_list_request` converts a request that reaches a list literal or
//!   `head : tail`
//! - `arrange_list` rebuilds a list literal
//!
//! Generated callback code converts at a list literal the same way
//! (`body::aggregates`).
use super::*;
use knot_syntax::Span;
use recipes::Text;

/// Return the element request type `s` of `ListConstriction s`.
pub(super) fn element(ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::Named(name, args) if name == "ListConstriction" && args.len() == 1 => Some(&args[0]),
        _ => None,
    }
}
fn simple(element: &Ty) -> Ty {
    Ty::Named("SimpleListConstriction".into(), vec![element.clone()])
}

/// True if a request of type `ty` can hold a `ListConstriction`. `inside` is
/// false for the request's own type, which only counts through its arguments.
/// A type defined elsewhere may hold one in a field, so it counts.
fn may_hold_arrangement(ty: &Ty, inside: bool) -> bool {
    match ty {
        Ty::Named(name, args) => match name.as_str() {
            "ListConstriction" => inside || args.iter().any(|a| may_hold_arrangement(a, true)),
            "Maybe" | "List" | "SimpleListConstriction" | "FieldConstriction" => {
                args.iter().any(|a| may_hold_arrangement(a, true))
            }
            "Int" | "Integer" | "Float" | "String" | "Bool" | "Char" | "Unit" => false,
            _ => true,
        },
        Ty::Tuple(items) => items.iter().any(|a| may_hold_arrangement(a, true)),
        _ => false,
    }
}
/// One element of a rebuilt list literal.
#[derive(Clone, PartialEq)]
pub(super) enum Slot {
    /// The expression at this index of the literal, kept as written.
    Old(usize),
    /// The source of an element that the literal did not have.
    New(String),
}
/// A list literal and the elements it will have, in order.
#[derive(Clone)]
pub(super) struct Pending {
    site: Arc<Site>,
    slots: Vec<Slot>,
}

/// A general request that has reached list syntax.
pub(super) enum Opened {
    /// The positional request it is equal to, with that request's type.
    Simple(TypedValue, Ty),
    /// It moves, deletes or inserts an element.
    Rearranges(TypedValue, Ty),
    /// The enclosing call is replaced as a whole: nothing to do here.
    Replaced,
}

impl Walker<'_> {
    /// True if the `ListConstriction element` request `request` moves,
    /// deletes or inserts an element of the list at `site`. `fits` cannot
    /// tell such a request from one already met, because it only sees the
    /// new list.
    ///
    /// Fails with `InvalidArrangement` if the request names an index twice
    /// or names one the list does not have.
    pub(super) fn rearranges(
        &mut self,
        site: &Site,
        request: &TypedValue,
    ) -> Result<bool, EditError> {
        let (constructor, _) = self.probes.constructor_live(request)?;
        if constructor.name == "Positional" || self.through_spliced(site) {
            return Ok(false);
        }
        let values = self.source_value(site)?;
        self.probes.declarations.clear();
        let check = self.probes.call_typed(
            "\\values request -> case Prelude.checkArrangement values request of\n  Prelude.ShapeKept -> (0, 0, 0)\n  Prelude.ShapeChanged -> (1, 0, 0)\n  Prelude.BadIndexTwice index -> (2, index, length values)\n  Prelude.BadIndexOutside index -> (3, index, length values)",
            &[values, request.clone()],
            &Ty::Tuple(vec![Ty::Named("Int".into(), vec![]); 3]),
        )?;
        let Data::Tuple(parts) = self.probes.decode_live(&check)? else {
            return Err(EditError::Internal("arrangement check".into()));
        };
        let number = |part: &Data| match part {
            Data::Literal(knot_core::Literal::Int(n)) => Ok(*n),
            _ => Err(EditError::Internal("arrangement check".into())),
        };
        let (kind, index, length) = (number(&parts[0])?, number(&parts[1])?, number(&parts[2])?);
        match kind {
            0 => Ok(false),
            1 => {
                // The indices of an arrangement name the elements of the list
                // before any edit. A later traversal reads the list with
                // edits in it.
                if self.stepping || self.has_candidate_values() {
                    return unsupported(
                        "a list is rearranged in the first traversal of a request only",
                    );
                }
                Ok(true)
            }
            2 => Err(EditError::InvalidArrangement(format!(
                "index {index} is named twice"
            ))),
            _ => Err(EditError::InvalidArrangement(format!(
                "index {index} is outside the list of {length} elements"
            ))),
        }
    }

    /// True if a list arrangement that can move, delete or insert an element
    /// sits inside `request`, below its own constructor when `request` is
    /// itself a list request. An arrangement that names `From 0`, `From 1`,
    /// ... in order does not count.
    ///
    /// A request that fits is skipped, and `fits` cannot see where a list's
    /// elements came from. A request that holds an arrangement is therefore
    /// walked down to the list, where `rearranges` decides.
    pub(super) fn holds_arrangement(
        &mut self,
        request: &TypedValue,
        ty: &Ty,
    ) -> Result<bool, EditError> {
        if !may_hold_arrangement(ty, false) {
            return Ok(false);
        }
        match self
            .probes
            .holds_rearrangement_live(request, element(ty).is_some())
        {
            // A request that fails when it is read asks for nothing here.
            Err(EditError::Runtime(_)) => Ok(false),
            held => held,
        }
    }

    /// Sort the `ListConstriction element` request that has reached the list
    /// syntax at `site`: a list literal or `head : tail`.
    pub(super) fn open_list_request(
        &mut self,
        site: &Site,
        request: TypedValue,
        ty: Ty,
        element: &Ty,
    ) -> Result<Opened, EditError> {
        let simple = simple(element);
        let (constructor, _) = self.probes.constructor_live(&request)?;
        if constructor.name == "Positional" {
            self.probes.declarations.clear();
            let request = self.probes.call_typed(
                "\\request -> case request of\n  Positional simple -> simple\n  _ -> error \"missing positional request\"",
                &[request],
                &simple,
            )?;
            return Ok(Opened::Simple(request, simple));
        }
        if self.through_spliced(site) {
            return Ok(Opened::Replaced);
        }
        let values = self.source_value(site)?;
        self.probes.declarations.clear();
        let converted = self.probes.call_typed(
            "Prelude.makeSimpleListConstrictionFromListConstriction",
            &[values, request.clone()],
            &Ty::Named("Maybe".into(), vec![simple.clone()]),
        )?;
        Ok(match self.probes.maybe_payload(&converted, &simple)? {
            Some(request) => Opened::Simple(request, simple),
            None => Opened::Rearranges(request, ty),
        })
    }

    /// Rebuild the list literal at `site` as `request` arranges it. `request`
    /// moves, deletes or inserts an element: `open_list_request` has
    /// converted every other request.
    pub(super) fn arrange_list(
        &mut self,
        site: &Site,
        request: TypedValue,
        ty: Ty,
    ) -> Result<(), EditError> {
        let CExpr::List(elements) = &site.expr.node else {
            return Err(EditError::Internal("arrangement outside a list literal".into()));
        };
        let Some(element_request) = element(&ty) else {
            return Err(EditError::Internal("arrangement request type".into()));
        };
        if site.synthetic || site.candidate_source || site.recipe.is_some() {
            return unsupported("an arrangement needs a list literal written in source");
        }
        if site.fixed {
            return unsupported("captured callback value is pinned");
        }
        // The literal cannot change, so neither can which elements it has
        // or their order: a snag.
        if site.locked || !self.editable(site) {
            return self.snag(site);
        }
        self.reject_partial_solver_pin(site)?;
        let key = (site.expr.span.start, site.expr.span.end);
        if self
            .spliced
            .iter()
            .any(|&(a, b)| a <= key.0 && key.1 <= b)
        {
            // The enclosing call is already being replaced as a whole.
            return Ok(());
        }
        let element_type = match &site.ty {
            Some(Ty::Named(name, types)) if name == "List" => types.first().cloned(),
            _ => None,
        };
        let field = Ty::Named("FieldConstriction".into(), vec![element_request.clone()]);
        let slots_type = Ty::Named(
            "List".into(),
            vec![Ty::Named("Placed".into(), vec![field.clone()])],
        );
        let values = self.source_value(site)?;
        self.probes.declarations.clear();
        let planned = self.probes.call_typed(
            "Prelude.makeSlotsFromListConstriction",
            &[values, request],
            &Ty::Named("Maybe".into(), vec![slots_type.clone()]),
        )?;
        let Some(mut rest) = self.probes.maybe_payload(&planned, &slots_type)? else {
            return Err(EditError::Internal("unchecked arrangement".into()));
        };
        let step = Ty::Tuple(vec![
            Ty::Named("Int".into(), vec![]),
            field.clone(),
            slots_type.clone(),
        ]);
        let mut slots = Vec::new();
        let mut kept = Vec::new();
        loop {
            self.visit_site()?;
            self.probes.declarations.clear();
            let next = self.probes.call_typed(
                "\\slots -> case slots of\n  [] -> Nothing\n  placed : rest -> case placed of\n    From index request -> Just (index, request, rest)\n    New request -> Just (0 - 1, request, rest)",
                &[rest],
                &Ty::Named("Maybe".into(), vec![step.clone()]),
            )?;
            let Some(parts) = self.probes.maybe_payload(&next, &step)? else {
                break;
            };
            let index = self.probes.project_live(&parts, Field::Index(0))?;
            let wanted = self.probes.project_live(&parts, Field::Index(1))?;
            rest = self.probes.project_live(&parts, Field::Index(2))?;
            let index = match self.probes.decode_live(&index)? {
                Data::Literal(knot_core::Literal::Int(n)) => n,
                _ => return Err(EditError::Internal("arrangement index".into())),
            };
            if index < 0 {
                let Some(source) = self.new_element(&wanted, element_type.as_ref())? else {
                    // The new element's request does not materialize: a snag.
                    return self.snag(site);
                };
                slots.push(Slot::New(source));
                continue;
            }
            let index = usize::try_from(index)
                .ok()
                .filter(|index| *index < elements.len())
                .ok_or_else(|| EditError::Internal("arrangement index outside literal".into()))?;
            slots.push(Slot::Old(index));
            kept.push((index, wanted));
        }
        if let Some(previous) = self.arrangements.get(&key) {
            if previous.slots != slots {
                return Err(EditError::ConflictingRequests);
            }
        } else {
            if self.recipes.contains_key(&key) || self.patches.contains_key(&key) {
                return Err(EditError::ConflictingRequests);
            }
            self.changed_spans.insert(key);
            self.stepped = true;
            self.arrangements.insert(
                key,
                Pending {
                    site: Arc::new(site.clone()),
                    slots,
                },
            );
            for (request, _) in self.positional.get(&key).cloned().unwrap_or_default() {
                self.reject_change_at_moved_position(site, &request)?;
            }
        }
        // Unravel each kept element's request into its expression. A deleted
        // element is not visited: nothing is asked of it.
        for (index, wanted) in kept {
            let mut child = site.child(&elements[index]);
            child.ty = element_type.clone();
            self.schedule(child, wanted, field.clone())?;
        }
        Ok(())
    }

    /// Remember the positional request `request` that has reached the list
    /// literal at `site`, and compare it with the literal's arrangement if
    /// the literal has one.
    pub(super) fn note_positional(
        &mut self,
        site: &Site,
        request: &TypedValue,
        ty: &Ty,
    ) -> Result<(), EditError> {
        let written = matches!(&site.expr.node, CExpr::List(elements) if !elements.is_empty())
            && !(site.synthetic || site.candidate_source || site.recipe.is_some());
        if !written || !matches!(ty, Ty::Named(name, _) if name == "SimpleListConstriction") {
            return Ok(());
        }
        let key = (site.expr.span.start, site.expr.span.end);
        if self.arrangements.contains_key(&key) {
            self.reject_change_at_moved_position(site, request)?;
        }
        self.positional
            .entry(key)
            .or_default()
            .push((request.clone(), ty.clone()));
        Ok(())
    }

    /// Fail with `ConflictingRequests` if the positional request `request`
    /// asks for a change at a position of the literal at `site` that the
    /// literal's arrangement gives to another element, or to none.
    ///
    /// Both requests describe one list. The positional request names the
    /// position and not the element, so its change cannot follow the element
    /// that moved away, and the element that arrives was not asked.
    fn reject_change_at_moved_position(
        &mut self,
        site: &Site,
        request: &TypedValue,
    ) -> Result<(), EditError> {
        let key = (site.expr.span.start, site.expr.span.end);
        let Some(slots) = self.arrangements.get(&key).map(|pending| pending.slots.clone()) else {
            return Ok(());
        };
        let values = self.source_value(site)?;
        self.probes.declarations.clear();
        let changed = self.probes.call_typed(
            "\\values request ->\n  let walk index remaining wanted = case wanted of\n        Prepend s more -> (case remaining of\n          [] -> []\n          value : rest ->\n            if fits s value then walk (index + 1) rest more\n            else index : walk (index + 1) rest more)\n        _ -> []\n  in walk 0 values request",
            &[values, request.clone()],
            &Ty::Named("List".into(), vec![Ty::Named("Int".into(), vec![])]),
        )?;
        let mut data = self.probes.decode_live(&changed)?;
        loop {
            let Data::Constructor(_, mut cell) = data else {
                return Err(EditError::Internal("changed positions".into()));
            };
            let (Some(rest), Some(Data::Literal(knot_core::Literal::Int(index)))) =
                (cell.pop(), cell.pop())
            else {
                return Ok(());
            };
            let index = usize::try_from(index)
                .map_err(|_| EditError::Internal("changed positions".into()))?;
            if slots.get(index) != Some(&Slot::Old(index)) {
                return Err(EditError::ConflictingRequests);
            }
            data = rest;
        }
    }

    /// Return the source of a new element that fits `wanted`, or `None` when
    /// `wanted` does not materialize.
    fn new_element(
        &mut self,
        wanted: &TypedValue,
        element_type: Option<&Ty>,
    ) -> Result<Option<String>, EditError> {
        let Some(element_type) = element_type else {
            return unsupported("a new list element needs a checked element type");
        };
        self.probes.declarations.clear();
        let made = match self.probes.call_typed(
            "Prelude.materialize",
            std::slice::from_ref(wanted),
            &Ty::Named("Maybe".into(), vec![element_type.clone()]),
        ) {
            // The request type has no `materialize` for the element type.
            Err(EditError::Check(_) | EditError::Unsupported(_)) => return Ok(None),
            made => made?,
        };
        let Some(value) = self.probes.maybe_payload(&made, element_type)? else {
            return Ok(None);
        };
        match self
            .probes
            .materialize_live(&value, &self.snapshot.graph.entry().program.canonical)
        {
            Ok(materialized) => Ok(Some(materialized.edit)),
            Err(EditError::Unsupported(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The arrangements of this traversal that no spliced call contains.
    pub(super) fn pending_arrangements(&self) -> Vec<Pending> {
        self.arrangements
            .iter()
            .filter(|(&(start, end), _)| {
                !self
                    .spliced
                    .iter()
                    .any(|&(a, b)| a <= start && end <= b)
            })
            .map(|(_, pending)| pending.clone())
            .collect()
    }
}

impl Pending {
    pub(super) fn span(&self) -> Span {
        self.site.expr.span
    }

    /// Write the literal with its new elements. A kept element keeps its
    /// source text, with the patches inside it applied. `patches` and
    /// `locations` are those made so far, as in `recipes::fragment`.
    pub(super) fn render(
        &self,
        source: &str,
        patches: &BTreeMap<(u32, u32), LiteralPatch>,
        locations: &recipes::Locations,
        limit: usize,
    ) -> Result<Text, EditError> {
        let CExpr::List(elements) = &self.site.expr.node else {
            return Err(EditError::Internal("arrangement outside a list literal".into()));
        };
        let span = self.span();
        let text = |from: u32, to: u32| {
            source
                .get(from as usize..to as usize)
                .ok_or_else(|| EditError::Internal("list literal outside source".into()))
        };
        let whole = text(span.start, span.end)?;
        if !whole.starts_with('[') || !whole.ends_with(']') || elements.is_empty() {
            return unsupported("this list is not written as a bracketed literal");
        }
        // The text around element i: `before[i]` runs back to the comma or
        // the opening bracket, `after[i]` on to the comma or the closing one.
        let mut before = vec![text(span.start + 1, elements[0].span.start)?];
        let mut after = Vec::new();
        for pair in elements.windows(2) {
            let gap = text(pair[0].span.end, pair[1].span.start)?;
            let Some(comma) = separator(gap) else {
                return unsupported("this list literal's layout cannot be rearranged");
            };
            after.push(&gap[..comma]);
            before.push(&gap[comma + 1..]);
        }
        after.push(text(elements[elements.len() - 1].span.end, span.end - 1)?);
        // A patch in an element that the arrangement deletes: two requests
        // disagree about that element.
        let kept = |index: usize| self.slots.contains(&Slot::Old(index));
        for patch in patches.values() {
            if patch.span.start < span.start || span.end < patch.span.end {
                continue;
            }
            let inside = elements.iter().position(|element| {
                element.span.start <= patch.span.start && patch.span.end <= element.span.end
            });
            if !inside.is_some_and(kept) {
                return Err(EditError::ConflictingRequests);
            }
        }
        let n = elements.len();
        let m = self.slots.len();
        let mut result = Text::new("[", limit)?;
        if m == 0 {
            result.push("]")?;
            return Ok(result);
        }
        let column = source[..span.start as usize]
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .chars()
            .count();
        let blank = |s: &&str| s.trim().is_empty();
        // With only white space between the elements, the layout belongs to
        // the positions. Otherwise (a comment, a parenthesis) the text around
        // an element moves with it.
        let by_position = before.iter().all(blank) && after.iter().all(blank);
        for (position, slot) in self.slots.iter().enumerate() {
            let last = position + 1 == m;
            let (lead, trail) = if by_position {
                let lead = if position == 0 {
                    before[0]
                } else if n >= 2 {
                    before[position.min(n - 1)]
                } else if before[0].contains('\n') {
                    before[0]
                } else {
                    " "
                };
                let trail = if last {
                    after[n - 1]
                } else if n >= 2 {
                    after[position.min(n - 2)]
                } else if after[0].contains('\n') {
                    after[0]
                } else {
                    ""
                };
                (lead, trail)
            } else {
                match slot {
                    Slot::Old(index) => (before[*index], after[*index]),
                    Slot::New(_) => (if position == 0 { "" } else { " " }, ""),
                }
            };
            result.push(lead)?;
            match slot {
                Slot::Old(index) => {
                    result.append(kept_text(elements[*index].span, source, patches, locations, limit)?)?
                }
                Slot::New(value) => {
                    result.push(&value.replace('\n', &format!("\n{}", " ".repeat(column + 2))))?
                }
            }
            result.push(trail)?;
            if !last {
                result.push(",")?;
            }
        }
        result.push("]")?;
        Ok(result)
    }
}

/// Return the byte offset of the comma in `gap`, the text between two
/// elements of a list literal, skipping commas inside comments.
fn separator(gap: &str) -> Option<usize> {
    let bytes = gap.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    while i < bytes.len() {
        let pair = bytes.get(i..i + 2);
        if depth > 0 {
            if pair == Some(b"-}") {
                depth -= 1;
                i += 2;
            } else if pair == Some(b"{-") {
                depth += 1;
                i += 2;
            } else {
                i += 1;
            }
        } else if pair == Some(b"{-") {
            depth += 1;
            i += 2;
        } else if pair == Some(b"--") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b',' {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

/// The source of the expression at `span`, with the patches inside it applied.
fn kept_text(
    span: Span,
    source: &str,
    patches: &BTreeMap<(u32, u32), LiteralPatch>,
    locations: &recipes::Locations,
    limit: usize,
) -> Result<Text, EditError> {
    let mut value = Text::new("", limit)?;
    let mut cursor = span.start;
    for (key, patch) in patches {
        if span.start <= patch.span.start && patch.span.end <= span.end {
            value.push(&source[cursor as usize..patch.span.start as usize])?;
            let mut replacement = Text::new(&patch.replacement, limit)?;
            replacement.locations = locations
                .get(key)
                .ok_or_else(|| EditError::Internal("missing preserved patch locations".into()))?
                .clone();
            value.append(replacement)?;
            cursor = patch.span.end;
        }
    }
    value.push(&source[cursor as usize..span.end as usize])?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::separator;

    #[test]
    fn the_separator_is_the_comma_outside_comments() {
        assert_eq!(separator(", "), Some(0));
        assert_eq!(separator(" -- a, b\n  , "), Some(11));
        assert_eq!(separator(" {- a, {- b, -} c -} ,"), Some(21));
        assert_eq!(separator("  "), None);
    }
}
