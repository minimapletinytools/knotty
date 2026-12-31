use super::*;
use knot_syntax::ast::pattern::PatternLiteral;
use std::{cell::RefCell, collections::BTreeSet};

/// A call that was unravelled into, with the request it was given: into a
/// function body, or into the arguments of a `#splice` function.
pub(super) struct Caller {
    /// The call is a use of a `#splice` definition: a snag inside is
    /// answered by replacing the call.
    pub splice: bool,
    pub site: Site,
    pub request: TypedValue,
    pub ty: Ty,
}
/// A name that a pattern gives a part of a value, and the offset where that
/// pattern starts. In `case p of (a, r) -> case r of (a, b) -> a + b`, the
/// offset tells the two names `a` apart.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PartName {
    pub name: String,
    pub pattern: u32,
}
/// The key of an input of an unravel: the place where the input is written,
/// and the name that a pattern gives it if it is a part of the value there. In
/// `case (a, b) of (x, y) -> x + y`, both inputs of `+` are written `(a, b)`,
/// and their names tell them apart.
///
/// The key has no position in the value. In
/// `go l = case l of { [] -> 0; x : xs -> x + go xs }`, `x` has one key for
/// all elements of a list literal, so one snag of `x` pins `x` for all of them.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Input {
    pub module: Vec<String>,
    pub start: u32,
    pub end: u32,
    /// `None` for an input that is the whole value, and for a part that no
    /// pattern names.
    pub part: Option<PartName>,
}
#[derive(Clone)]
pub(super) struct Site {
    /// The innermost bodied call this expression was reached through.
    pub via: Option<Arc<Caller>>,
    /// The rule argument this expression was reached under: what is pinned
    /// when unravelling below it snags. With it, how many calls had been
    /// unravelled into when it was marked, which tells whether it or `via`
    /// is the nearer one. See `Walker::snag`.
    pub input: Option<Arc<(Input, usize)>>,
    /// Synthesized aggregate shell with original child spans, never a patch target.
    pub synthetic: bool,
    /// Candidate AST spans belong to the checked new revision. Original lexical
    /// captures still use their own sites and original-to-candidate mappings.
    pub candidate_source: bool,
    pub recipe: Option<Arc<recipes::Recipe>>,
    pub projections: Vec<projections::Projection>,
    pub module: Vec<String>,
    pub expr: Arc<Spanned<CExpr>>,
    pub scope: usize,
    pub locked: bool,
    /// The entire captured value is fixed, independently of its internal syntax.
    pub fixed: bool,
    /// Whether the request that the walker sends to this expression names one
    /// whole value. The code that sends a request to a site sets it.
    pub whole: Whole,
    pub ty: Option<Ty>,
}
impl Site {
    /// How many calls this expression was reached through.
    pub fn depth(&self) -> usize {
        let mut depth = 0;
        let mut via = self.via.as_ref();
        while let Some(caller) = via {
            depth += 1;
            via = caller.site.via.as_ref();
        }
        depth
    }
    pub fn child(&self, expr: &Spanned<CExpr>) -> Self {
        Self {
            synthetic: false,
            input: self.input.clone(),
            via: self.via.clone(),
            candidate_source: self.candidate_source,
            recipe: None,
            projections: vec![],
            expr: Arc::new(expr.clone()),
            ty: None,
            fixed: false,
            whole: self.whole,
            module: self.module.clone(),
            scope: self.scope,
            locked: self.locked,
        }
    }
    /// The site of `f` for the site of `f @Int`. It keeps the span and the type
    /// of the whole, so a replacement takes the place of the type arguments
    /// too: `Just 1` for `Nothing @Int`.
    pub fn without_type_arguments(self) -> Self {
        let CExpr::TypeApp(head, _) = &self.expr.node else {
            return self;
        };
        let expr = Arc::new(Spanned::new(self.expr.span, head.node.clone()));
        Self { expr, ..self }
    }
}
/// A type argument as source text for a query module, `@(Maybe Types.Node)`.
/// A type variable of the enclosing signature or instance has no name there,
/// so it becomes the wildcard `_`, which the checker infers.
fn type_argument(ty: &CType, module: &[String]) -> Result<String, EditError> {
    let mut names = Vec::new();
    ty.collect_vars(&mut names);
    let wildcard = Ty::Named("_".into(), vec![]);
    let vars = names.iter().map(|name| (name.as_str(), &wildcard)).collect();
    records::instantiate(ty, &vars, module)
        .map(|ty| format!("@{}", ty.source()))
        .ok_or_else(|| EditError::Internal("type argument".into()))
}
pub(super) fn reference(r: &Ref, module: &[String]) -> GlobalName {
    match r {
        Ref::Imported { module, name } => GlobalName {
            module: module.clone(),
            name: name.clone(),
        },
        Ref::Builtin(name) => GlobalName {
            module: vec!["Prelude".into()],
            name: name.clone(),
        },
        Ref::TopLevel(name) => GlobalName {
            module: module.to_vec(),
            name: name.clone(),
        },
        Ref::Local(name) | Ref::Unresolved(name) => GlobalName {
            module: vec![],
            name: name.clone(),
        },
    }
}
pub(super) type Scopes = Vec<BTreeMap<String, Site>>;
pub(super) fn render_current(
    site: &Site,
    scopes: &Scopes,
    patches: &BTreeMap<(u32, u32), Spanned<CExpr>>,
    entry: &[String],
) -> Result<String, EditError> {
    render_captured(site, scopes, Some((patches, entry)), None)
}
// Checked capture types must survive source reconstruction. In particular,
// a Bool-valued comparison must not default an Int capture to Float.
pub(super) struct Typing {
    prefix: String,
    identities: RefCell<BTreeMap<String, String>>,
}
impl Typing {
    pub fn wrap(&self, ty: &Ty, value: String) -> String {
        let mut identities = self.identities.borrow_mut();
        let next = format!("{}{}", self.prefix, identities.len());
        let name = identities.entry(ty.source()).or_insert(next);
        format!("({name} {value})")
    }
}
pub(super) fn render_typed(
    site: &Site,
    scopes: &Scopes,
    prefix: &str,
) -> Result<(String, String), EditError> {
    typed(site, scopes, None, prefix)
}
pub(super) fn render_patched_typed(
    site: &Site,
    scopes: &Scopes,
    patches: &BTreeMap<(u32, u32), Spanned<CExpr>>,
    entry: &[String],
    prefix: &str,
) -> Result<(String, String), EditError> {
    typed(site, scopes, Some((patches, entry)), prefix)
}
fn typed(
    site: &Site,
    scopes: &Scopes,
    patches: Replacements<'_>,
    prefix: &str,
) -> Result<(String, String), EditError> {
    let plain = render_captured(site, scopes, patches, None)?;
    let mut prefix = prefix.to_string();
    while plain.contains(&prefix) {
        prefix.push('x');
    }
    let typing = Typing {
        prefix,
        identities: RefCell::new(BTreeMap::new()),
    };
    let expression = render_captured(site, scopes, patches, Some(&typing))?;
    let declarations = typing
        .identities
        .into_inner()
        .into_iter()
        .map(|(ty, name)| format!("{name} :: {ty} -> {ty}\n{name} value = value\n"))
        .collect();
    Ok((expression, declarations))
}
type Replacements<'a> = Option<(&'a BTreeMap<(u32, u32), Spanned<CExpr>>, &'a [String])>;
mod captures;
use captures::{render_captured, Captures};

fn render_inner(
    s: &Site,
    scopes: &Scopes,
    bound: &BTreeSet<String>,
    depth: usize,
    patches: Replacements<'_>,
    typing: Option<&Typing>,
    captures: &RefCell<Captures>,
) -> Result<String, EditError> {
    if depth > 128 {
        return out_of_budget("cyclic or deeply nested source expression");
    }
    if let Some((values, _)) = patches.filter(|_| s.synthetic) {
        if let Some(recipe) = s.recipe.as_ref().filter(|recipe| {
            values.contains_key(&(recipe.root.expr.span.start, recipe.root.expr.span.end))
        }) {
            let root = render_inner(
                &recipe.root,
                scopes,
                bound,
                depth + 1,
                patches,
                typing,
                captures,
            )?;
            let projected = recipe.project(root, typing)?;
            return projections::render(projected, &s.projections, typing);
        }
    }
    if let Some((values, entry)) = patches {
        if s.module == entry && !s.synthetic && !s.candidate_source {
            if let Some(expression) = values.get(&(s.expr.span.start, s.expr.span.end)) {
                let mut candidate = s.clone();
                candidate.expr = Arc::new(expression.clone());
                candidate.candidate_source = true;
                return render_inner(
                    &candidate,
                    scopes,
                    bound,
                    depth + 1,
                    patches,
                    typing,
                    captures,
                );
            }
        }
    }
    let child = |e: &Spanned<CExpr>| {
        render_inner(
            &s.child(e),
            scopes,
            bound,
            depth + 1,
            patches,
            typing,
            captures,
        )
    };
    let named = |r: &Ref| -> Result<String, EditError> {
        if let Ref::Local(n) = r {
            if bound.contains(n) {
                return Ok(n.clone());
            }
            let capture = scopes[s.scope]
                .get(n)
                .ok_or_else(|| EditError::Unsupported(format!("unbound source capture {n}")))?;
            let value = captures.borrow_mut().reference(s.scope, n, capture)?;
            return Ok(match (typing, &capture.ty) {
                (Some(typing), Some(ty)) => typing.wrap(ty, value),
                _ => value,
            });
        }
        Ok(global_source(&reference(r, &s.module)))
    };
    let rendered = match &s.expr.node {
        CExpr::Var(r) | CExpr::Ctor(r) => named(r)?,
        CExpr::IntLit(n) => format!("({n})"),
        CExpr::FloatLit(n) => format!("({}e{})", n.significand(), n.exponent()),
        CExpr::StringLit(t) => quoted(t),
        CExpr::Unit => "()".into(),
        CExpr::TypeApp(f, types) => format!(
            "({} {})",
            child(f)?,
            types
                .iter()
                .map(|ty| type_argument(&ty.node, &s.module))
                .collect::<Result<Vec<_>, _>>()?
                .join(" ")
        ),
        CExpr::App(f, a) => format!("({} {})", child(f)?, child(a)?),
        CExpr::BinOp(r, a, b) => format!("({} {} {})", named(r)?, child(a)?, child(b)?),
        CExpr::Section(SectionSide::Left, r, a) => format!("({} {})", named(r)?, child(a)?),
        CExpr::Section(SectionSide::Right, r, a) => {
            format!("(Prelude.flip {} {})", named(r)?, child(a)?)
        }
        CExpr::Negate(a) => format!("(Prelude.negate {})", child(a)?),
        CExpr::Annotated(_, e) => child(e)?,
        CExpr::Tuple(es) => format!(
            "({})",
            es.iter()
                .map(child)
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
        CExpr::List(es) => format!(
            "[{}]",
            es.iter()
                .map(child)
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
        CExpr::Record(constructor, fs) => {
            let fields = fs
                .iter()
                .map(|(n, e)| Ok((n.as_str(), child(e)?)))
                .collect::<Result<Vec<_>, EditError>>()?;
            format!("({})", records::construction(&named(constructor)?, &fields))
        }
        CExpr::RecordUpdate(b, fs) => format!(
            "(({}) {{ {} }})",
            child(b)?,
            fs.iter()
                .map(|(n, e)| Ok(format!("{n} = {}", child(e)?)))
                .collect::<Result<Vec<_>, EditError>>()?
                .join(", ")
        ),
        CExpr::FieldAccess(b, n) => format!("({}).{n}", child(b)?),
        CExpr::If(c, t, f) => format!("(if {} then {} else {})", child(c)?, child(t)?, child(f)?),
        CExpr::Lambda(ps, b) => {
            let mut locals = bound.clone();
            for p in ps {
                bind_names(&p.node, &mut locals);
            }
            format!(
                "(\\{} ->\n{})",
                ps.iter()
                    .map(|p| pattern(&p.node, &s.module))
                    .collect::<Vec<_>>()
                    .join(" "),
                indent(&render_inner(
                    &s.child(b),
                    scopes,
                    &locals,
                    depth + 1,
                    patches,
                    typing,
                    captures
                )?)
            )
        }
        CExpr::Let(bs, b) => {
            let mut locals = bound.clone();
            for (p, _) in bs {
                bind_names(&p.node, &mut locals);
            }
            let bindings = bs
                .iter()
                .map(|(p, e)| {
                    Ok(format!(
                        "{} =\n{}",
                        pattern(&p.node, &s.module),
                        indent(&render_inner(
                            &s.child(e),
                            scopes,
                            &locals,
                            depth + 1,
                            patches,
                            typing,
                            captures
                        )?)
                    ))
                })
                .collect::<Result<Vec<_>, EditError>>()?
                .join("\n");
            format!(
                "(let\n{}in\n{})",
                indent(&bindings),
                indent(&render_inner(
                    &s.child(b),
                    scopes,
                    &locals,
                    depth + 1,
                    patches,
                    typing,
                    captures
                )?)
            )
        }
        CExpr::Case(e, bs) => {
            let arms = bs
                .iter()
                .map(|(p, b)| {
                    let mut locals = bound.clone();
                    bind_names(&p.node, &mut locals);
                    Ok(format!(
                        "{} ->\n{}",
                        pattern(&p.node, &s.module),
                        indent(&render_inner(
                            &s.child(b),
                            scopes,
                            &locals,
                            depth + 1,
                            patches,
                            typing,
                            captures
                        )?)
                    ))
                })
                .collect::<Result<Vec<_>, EditError>>()?
                .join("\n");
            format!("(case {} of\n{})", child(e)?, indent(&arms))
        }
        _ => return unsupported("source traversal does not support do/holes"),
    };
    let rendered = projections::render(rendered, &s.projections, typing)?;
    if rendered.len() > 1024 * 1024 {
        return Err(EditError::SourceTooLarge);
    }
    Ok(rendered)
}
pub(super) fn bind_names(p: &CPattern, names: &mut BTreeSet<String>) {
    match p {
        CPattern::Var(n) => {
            names.insert(n.clone());
        }
        CPattern::As(p, n) => {
            names.insert(n.clone());
            bind_names(&p.node, names);
        }
        CPattern::Tuple(ps) | CPattern::Ctor(_, ps) => {
            for p in ps {
                bind_names(&p.node, names);
            }
        }
        CPattern::Cons(a, b) => {
            bind_names(&a.node, names);
            bind_names(&b.node, names);
        }
        CPattern::Record(_, ns) => names.extend(ns.iter().cloned()),
        _ => {}
    }
}
pub(super) fn pattern(p: &CPattern, module: &[String]) -> String {
    match p {
        CPattern::Var(n) => n.clone(),
        CPattern::Wildcard(_) => "_".into(),
        CPattern::Literal(PatternLiteral::Int(n)) => n.to_string(),
        CPattern::Literal(PatternLiteral::Str(s)) => quoted(s),
        CPattern::Ctor(r, ps) => format!(
            "({}{})",
            global_source(&reference(r, module)),
            ps.iter()
                .map(|p| format!(" {}", pattern(&p.node, module)))
                .collect::<String>()
        ),
        CPattern::Tuple(ps) => format!(
            "({})",
            ps.iter()
                .map(|p| pattern(&p.node, module))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CPattern::Cons(a, b) => format!(
            "({} : {})",
            pattern(&a.node, module),
            pattern(&b.node, module)
        ),
        CPattern::Nil => "[]".into(),
        CPattern::Unit => "()".into(),
        CPattern::Record(r, ns) => format!(
            "({} {{ {} }})",
            global_source(&reference(r, module)),
            ns.join(", ")
        ),
        CPattern::As(p, n) => format!("{n}@({})", pattern(&p.node, module)),
    }
}
