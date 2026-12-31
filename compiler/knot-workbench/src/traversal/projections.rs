//! Source projections carry original expressions/spans, never synthetic patch
//! targets. Matching and branch guards run as ordinary checked Knot queries.
use super::*;

pub(super) enum Focus {
    Direct(Site),
    Computed(Site),
    /// An earlier pass pinned a source value that holds the projected part,
    /// so a request for the part is a snag.
    Pinned,
}

#[derive(Clone)]
pub(super) enum ProjectionKind {
    Field(String),
    Tuple {
        arity: usize,
        index: usize,
    },
    Constructor {
        name: GlobalName,
        arity: usize,
        index: usize,
    },
    Match {
        pattern: CPattern,
        module: Vec<String>,
    },
}
#[derive(Clone)]
pub(super) struct Projection {
    pub kind: ProjectionKind,
    pub input: Option<Ty>,
    /// The names that patterns give the part that ends with this projection,
    /// the latest last. In `q@(a, _)`, `q` names the value that `a` is a part
    /// of. Empty for a part that no pattern names.
    pub names: Vec<syntax::PartName>,
}
/// The maximum number of names, definitions and parts that
/// `Walker::projected_pin` follows. It reports an input as pinned at the
/// limit.
const MAX_PIN_STEPS: usize = 1024;
impl Site {
    pub fn projected(&self, kind: ProjectionKind, output: Option<Ty>) -> Self {
        let mut next = self.clone();
        next.projections.push(Projection {
            kind,
            input: self.ty.clone(),
            names: vec![],
        });
        next.ty = output;
        next
    }
    /// The site as a pattern that starts at the offset `pattern` binds it to
    /// `name`.
    fn named(mut self, name: &str, pattern: u32) -> Self {
        if let Some(last) = self.projections.last_mut() {
            let name = syntax::PartName {
                name: name.into(),
                pattern,
            };
            // A recursive function can bind one value to the same name again.
            last.names.retain(|known| *known != name);
            last.names.push(name);
        }
        self
    }
}
/// The same projection expression is used against original and candidate source.
pub(super) fn render(
    mut value: String,
    projections: &[Projection],
    typing: Option<&syntax::Typing>,
) -> Result<String, EditError> {
    for projection in projections {
        if let (Some(typing), Some(ty)) = (typing, &projection.input) {
            value = typing.wrap(ty, value);
        }
        if let ProjectionKind::Field(field) = &projection.kind {
            value = format!("({value}).{field}");
            continue;
        }
        let pattern_text = match &projection.kind {
            ProjectionKind::Match { pattern, module } => syntax::pattern(pattern, module),
            _ => String::new(),
        };
        let mut index = 0;
        let name = loop {
            let name = format!("twineProjection{index}");
            if !value.contains(&name) && !pattern_text.contains(&name) {
                break name;
            }
            index += 1;
        };
        let slots = |arity: usize, selected: usize| {
            (0..arity)
                .map(|i| {
                    if i == selected {
                        name.clone()
                    } else {
                        "_".into()
                    }
                })
                .collect::<Vec<_>>()
        };
        let pattern = match &projection.kind {
            ProjectionKind::Tuple { arity, index } => group(&slots(*arity, *index)),
            ProjectionKind::Constructor {
                name: ctor,
                arity,
                index,
            } => format!(
                "({})",
                constructor_rules::constructor_pattern(ctor, &slots(*arity, *index))
            ),
            ProjectionKind::Match { .. } => format!("{name}@({pattern_text})"),
            ProjectionKind::Field(_) => unreachable!(),
        };
        value = format!("(case {value} of\n  {pattern} -> {name}\n  _ -> error \"source projection pattern failed\")");
    }
    Ok(value)
}

impl Walker<'_> {
    pub(super) fn visit_site(&mut self) -> Result<(), EditError> {
        self.visits += 1;
        self.walks.check()?;
        if self.visits > self.probes.limits.traversal.source_sites {
            return out_of_budget("source traversal exceeded its site budget");
        }
        Ok(())
    }
    fn retain_match(
        &mut self,
        value: &Site,
        pattern: &CPattern,
        module: &[String],
    ) -> Result<(), EditError> {
        let predicate = format!(
            "case current of\n  {} -> True\n  _ -> False",
            syntax::pattern(pattern, module)
        );
        self.probes.declarations = self.current_declaration(value)?;
        if !self.probes.boolean(&predicate)? {
            return unsupported("source pattern no longer matches");
        }
        self.guards.push((value.clone(), predicate));
        Ok(())
    }
    pub(super) fn bind_pattern(
        &mut self,
        pattern: &Spanned<CPattern>,
        value: Site,
        scope: usize,
        module: &[String],
        lazy: bool,
    ) -> Result<(), EditError> {
        if let CPattern::Var(name) = &pattern.node {
            self.scopes[scope].insert(name.clone(), value);
            return Ok(());
        }
        let value = if lazy {
            value.projected(
                ProjectionKind::Match {
                    pattern: pattern.node.clone(),
                    module: module.to_vec(),
                },
                value.ty.clone(),
            )
        } else {
            self.retain_match(&value, &pattern.node, module)?;
            value
        };
        self.bind_parts(pattern, value, scope, module);
        Ok(())
    }
    fn bind_parts(&mut self, pattern: &Spanned<CPattern>, value: Site, scope: usize, module: &[String]) {
        let place = pattern.span.start;
        match &pattern.node {
            CPattern::Var(name) => {
                self.scopes[scope].insert(name.clone(), value.named(name, place));
            }
            CPattern::As(p, name) => {
                let value = value.named(name, place);
                self.scopes[scope].insert(name.clone(), value.clone());
                self.bind_parts(p, value, scope, module);
            }
            CPattern::Tuple(parts) => {
                for (index, p) in parts.iter().enumerate() {
                    let ty = match &value.ty {
                        Some(Ty::Tuple(ts)) => ts.get(index).cloned(),
                        _ => None,
                    };
                    self.bind_parts(
                        p,
                        value.projected(
                            ProjectionKind::Tuple {
                                arity: parts.len(),
                                index,
                            },
                            ty,
                        ),
                        scope,
                        module,
                    );
                }
            }
            CPattern::Record(_, fields) => {
                for name in fields {
                    let ty = value
                        .ty
                        .as_ref()
                        .and_then(|ty| self.probes.records().field_type(ty, name));
                    self.scopes[scope].insert(
                        name.clone(),
                        value
                            .projected(ProjectionKind::Field(name.clone()), ty)
                            .named(name, place),
                    );
                }
            }
            CPattern::Ctor(ctor, parts) => {
                for (index, p) in parts.iter().enumerate() {
                    self.bind_parts(
                        p,
                        value.projected(
                            ProjectionKind::Constructor {
                                name: reference(ctor, module),
                                arity: parts.len(),
                                index,
                            },
                            None,
                        ),
                        scope,
                        module,
                    );
                }
            }
            CPattern::Cons(head, tail) => {
                for (index, p) in [head, tail].into_iter().enumerate() {
                    self.bind_parts(
                        p,
                        value.projected(
                            ProjectionKind::Constructor {
                                name: GlobalName {
                                    module: vec!["Prelude".into()],
                                    name: ":".into(),
                                },
                                arity: 2,
                                index,
                            },
                            None,
                        ),
                        scope,
                        module,
                    );
                }
            }
            _ => {}
        }
    }
    pub(super) fn let_site(
        &mut self,
        parent: &Site,
        bindings: &[(Spanned<CPattern>, Spanned<CExpr>)],
        body: &Spanned<CExpr>,
    ) -> Result<Site, EditError> {
        let scope = self.scopes.len();
        self.scopes.push(self.scopes[parent.scope].clone());
        for (pattern, value) in bindings {
            self.bind_pattern(
                pattern,
                Site {
                    scope,
                    ..parent.child(value)
                },
                scope,
                &parent.module,
                true,
            )?;
        }
        Ok(Site {
            scope,
            ty: parent.ty.clone(),
            ..parent.child(body)
        })
    }
    pub(super) fn case_site(
        &mut self,
        parent: &Site,
        value: &Spanned<CExpr>,
        arms: &[(Spanned<CPattern>, Spanned<CExpr>)],
    ) -> Result<Site, EditError> {
        let value = self.resolve_local(parent.child(value))?;
        let arms_source = arms
            .iter()
            .enumerate()
            .map(|(i, (p, _))| format!("  {} -> {i}", syntax::pattern(&p.node, &parent.module)))
            .collect::<Vec<_>>()
            .join("\n");
        let choice = format!("(case current of\n{arms_source})");
        self.probes.declarations = self.current_declaration(&value)?;
        let (selected, _) = self
            .probes
            .evaluate(&choice, Some(&Ty::Named("Int".into(), vec![])))?;
        let Data::Literal(knot_core::Literal::Int(index)) = selected else {
            return Err(EditError::Internal("case branch index".into()));
        };
        let (pattern, body) = arms
            .get(index as usize)
            .ok_or_else(|| EditError::Internal("case branch out of bounds".into()))?;
        // Retain the whole ordered match: merely keeping the chosen pattern
        // true would miss an edit that starts matching an earlier alternative.
        self.guards
            .push((value.clone(), format!("{choice} == {index}")));
        let scope = self.scopes.len();
        self.scopes.push(self.scopes[parent.scope].clone());
        self.bind_parts(pattern, value, scope, &parent.module);
        Ok(Site {
            scope,
            ty: parent.ty.clone(),
            ..parent.child(body)
        })
    }
    pub(super) fn focus_projection(&mut self, site: Site) -> Result<Focus, EditError> {
        self.focus_projection_mode(site, false)
    }
    pub(super) fn focus_callable(&mut self, site: Site) -> Result<Site, EditError> {
        match self.focus_projection_mode(site, true)? {
            Focus::Direct(site) => Ok(site),
            Focus::Computed(_) => unsupported("computed callable needs a source companion"),
            // Only a focus that is not read-only looks at pins.
            Focus::Pinned => Err(EditError::Internal("pinned callable".into())),
        }
    }
    fn focus_projection_mode(
        &mut self,
        mut site: Site,
        read_only: bool,
    ) -> Result<Focus, EditError> {
        let first = site.projections.remove(0);
        let rest = std::mem::take(&mut site.projections);
        let output = site.ty.take();
        site.ty = first.input;
        let mut focused = self.focus_step(site, &first.kind, read_only)?;
        let found = match &mut focused {
            Focus::Direct(s) | Focus::Computed(s) => s,
            Focus::Pinned => return Ok(focused),
        };
        found.projections.extend(rest);
        found.ty = output;
        Ok(focused)
    }
    fn focus_step(
        &mut self,
        mut site: Site,
        projection: &ProjectionKind,
        read_only: bool,
    ) -> Result<Focus, EditError> {
        if let ProjectionKind::Match { pattern, module } = projection {
            self.retain_match(&site, pattern, module)?;
            return Ok(Focus::Direct(site));
        }
        loop {
            self.visit_site()?;
            site = self.resolve_local(site)?;
            if site.fixed && !read_only {
                return unsupported("captured callback value is pinned");
            }
            if !read_only && self.solver_pinned(&site) {
                return Ok(Focus::Pinned);
            }
            if !site.projections.is_empty() {
                match self.focus_projection_mode(site, read_only)? {
                    Focus::Direct(found) => site = found,
                    Focus::Pinned => return Ok(Focus::Pinned),
                    Focus::Computed(found) => {
                        return Ok(Focus::Computed(found.projected(projection.clone(), None)))
                    }
                }
                continue;
            }
            if let Some(mut next) = direct(self.probes.records(), &site, projection) {
                if read_only {
                    next.fixed |= site.fixed;
                }
                return Ok(Focus::Direct(next));
            }
            site = match &site.expr.node {
                CExpr::TypeApp(..) => site.without_type_arguments(),
                CExpr::Annotated(_, e) => Site {
                    ty: site.ty.clone(),
                    ..site.child(e)
                },
                CExpr::Var(r) => {
                    let name = reference(r, &site.module);
                    // The request for the part goes on as a request for the
                    // whole target.
                    if self.is_target(&name) {
                        return Ok(Focus::Computed(site.projected(projection.clone(), None)));
                    }
                    let entry = &self.snapshot.graph.entry().program.canonical.name;
                    let Some(f) = self.definition(&name) else {
                        // A library name with no source to read.
                        if !read_only && name.module != *entry {
                            return Ok(Focus::Computed(site.projected(projection.clone(), None)));
                        }
                        return Err(EditError::Unsupported("opaque projected source".into()));
                    };
                    if !f.params.is_empty()
                        || f.annotations.iter().any(|a| a.key == "unravel")
                        || (!read_only && !self.own(&name, &f))
                    {
                        return Ok(Focus::Computed(site.projected(projection.clone(), None)));
                    }
                    Site {
                        module: name.module,
                        expr: Arc::new(type_arguments::specialized_body(&f, site.ty.as_ref())),
                        scope: 0,
                        ..site
                    }
                }
                CExpr::If(c, yes, no) => {
                    let taken = self.condition(&site.child(c))?;
                    Site {
                        ty: site.ty.clone(),
                        ..site.child(if taken { yes } else { no })
                    }
                }
                CExpr::FieldAccess(base, name) => site
                    .child(base)
                    .projected(ProjectionKind::Field(name.clone()), site.ty.clone()),
                CExpr::Let(bindings, body) => self.let_site(&site, bindings, body)?,
                CExpr::Case(value, arms) => self.case_site(&site, value, arms)?,
                _ => return Ok(Focus::Computed(site.projected(projection.clone(), None))),
            };
        }
    }
    pub(super) fn projected_pin(
        &self,
        site: &Site,
        depth: usize,
        seen: &mut callbacks::PinWalk,
    ) -> bool {
        if site.fixed {
            return true;
        }
        let mut base = site.clone();
        // The parts still to follow, the outermost first.
        let mut parts = std::collections::VecDeque::from(std::mem::take(&mut base.projections));
        // Definitions such as `(a, b) = (b, a)` lead back to themselves.
        let mut steps = MAX_PIN_STEPS;
        'parts: while let Some(projection) = parts.pop_front() {
            if matches!(projection.kind, ProjectionKind::Match { .. }) {
                continue;
            }
            // Pin classification must not evaluate unused arguments. Follow
            // static fields when possible; otherwise use the aggregate's fixed
            // source capability. The checked update still validates siblings.
            loop {
                if steps == 0 || base.fixed || self.solver_pinned(&base) {
                    return true;
                }
                steps -= 1;
                // The name stands for a part of another value: follow that
                // part first.
                if !base.projections.is_empty() {
                    parts.push_front(projection);
                    for outer in std::mem::take(&mut base.projections).into_iter().rev() {
                        parts.push_front(outer);
                    }
                    continue 'parts;
                }
                if let CExpr::Var(Ref::Local(n)) = &base.expr.node {
                    let Some(next) = self.scopes[base.scope].get(n) else {
                        return true;
                    };
                    base = next.clone();
                    continue;
                }
                match &base.expr.node {
                    CExpr::TypeApp(..) => {
                        base = base.without_type_arguments();
                        continue;
                    }
                    CExpr::Annotated(_, expr) => {
                        base = base.child(expr);
                        continue;
                    }
                    CExpr::Var(r) => {
                        let name = reference(r, &base.module);
                        let entry = &self.snapshot.graph.entry().program.canonical.name;
                        let Some(f) = self.definition(&name) else {
                            if name.module != *entry {
                                break;
                            }
                            return true;
                        };
                        if !f.params.is_empty()
                            || f.annotations.iter().any(|a| a.key == "unravel")
                            || !self.own(&name, &f)
                        {
                            break;
                        }
                        base = Site {
                            module: name.module,
                            expr: Arc::new(f.body),
                            scope: 0,
                            ..base
                        };
                        continue;
                    }
                    _ => break,
                }
            }
            let Some(next) = direct(self.probes.records(), &base, &projection.kind) else {
                return self.walk_pins(&base, depth + 1, seen);
            };
            base = next;
        }
        self.walk_pins(&base, depth + 1, seen)
    }
}
/// Structural source metadata only; no constraint values or library policies.
pub(super) fn direct(
    records: &records::RecordIndex,
    site: &Site,
    projection: &ProjectionKind,
) -> Option<Site> {
    match (&site.expr.node, projection) {
        (CExpr::Record(_, fields), ProjectionKind::Field(name)) => fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, e)| site.child(e)),
        // A positional pattern on a record written with braces.
        (
            CExpr::Record(..) | CExpr::RecordUpdate(..),
            ProjectionKind::Constructor { name, index, .. },
        ) => {
            let field = records.of_ctor(name)?.fields.get(*index)?;
            direct(records, site, &ProjectionKind::Field(field.clone()))
        }
        // A field of a record built positionally.
        (CExpr::App(_, _), ProjectionKind::Field(field)) => {
            let (fun, args) = flatten(site);
            let CExpr::Ctor(constructor) = fun.expr.node.without_type_arguments() else {
                return None;
            };
            let shape = records.of_ctor(&reference(constructor, &fun.module))?;
            if args.len() != shape.fields.len() {
                return None;
            }
            args.get(shape.index(field)?).cloned()
        }
        (CExpr::RecordUpdate(base, fields), ProjectionKind::Field(name)) => Some(
            fields
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, e)| site.child(e))
                .unwrap_or_else(|| site.child(base).projected(projection.clone(), None)),
        ),
        (CExpr::Tuple(fields), ProjectionKind::Tuple { arity, index })
            if fields.len() == *arity =>
        {
            fields.get(*index).map(|e| site.child(e))
        }
        (
            CExpr::List(_),
            ProjectionKind::Constructor {
                name,
                arity: 2,
                index,
            },
        ) if name.module == ["Prelude"] && name.name == ":" => site
            .list_fields()
            .and_then(|fields| fields.get(*index).cloned()),
        (
            CExpr::App(_, _) | CExpr::BinOp(_, _, _),
            ProjectionKind::Constructor { name, arity, index },
        ) => {
            let (fun, args) = flatten(site);
            match fun.expr.node.without_type_arguments() {
                CExpr::Ctor(r) | CExpr::Var(r)
                    if reference(r, &fun.module) == *name && args.len() == *arity =>
                {
                    args.get(*index).cloned()
                }
                _ => None,
            }
        }
        _ => None,
    }
}

impl Site {
    /// Syntax-only list desugaring. The tail shell is synthetic; original
    /// element sites remain writable, while replacing the shell needs a recipe.
    pub(super) fn list_fields(&self) -> Option<[Site; 2]> {
        let CExpr::List(elements) = &self.expr.node else {
            return None;
        };
        let (head, rest) = elements.split_first()?;
        let mut head = self.child(head);
        if let Some(Ty::Named(name, types)) = &self.ty {
            if name == "List" {
                head.ty = types.first().cloned();
            }
        }
        let tail = Site {
            synthetic: true,
            expr: Arc::new(Spanned::new(self.expr.span, CExpr::List(rest.to_vec()))),
            recipe: recipes::Recipe::field(
                self,
                GlobalName {
                    module: vec!["Prelude".into()],
                    name: ":".into(),
                },
                vec![head.clone()],
                vec![],
                knot_syntax::Span::new(
                    rest.first()
                        .map_or(self.expr.span.end - 1, |e| e.span.start),
                    self.expr.span.end - 1,
                ),
            ),
            ..self.clone()
        };
        Some([head, tail])
    }
}
