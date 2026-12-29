//! Summaries of source expressions that stand in for their rendered text in
//! the keys of `SourceValues`.
use super::*;
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
};

/// What `ExprKeys` knows about an expression that renders to one line of
/// text and names no local variable.
#[derive(Clone, Copy)]
pub(super) struct Summary {
    /// A hash of everything `syntax::render_typed` reads from the expression.
    /// Two expressions with equal digests render to the same text in the same
    /// module.
    pub digest: u128,
    /// The length in bytes of the rendered text, without the module prefix of
    /// the names counted in `top_level`.
    len: usize,
    /// The number of references to top-level names of the expression's own
    /// module that are rendered with the module's name in front.
    top_level: usize,
    /// The number of levels of nesting, 1 for a leaf.
    height: usize,
}
impl Summary {
    /// Return true if `syntax::render_typed` accepts the expression in
    /// `module`: the text it gives is at most `MAX_LEN` bytes long.
    pub fn fits(&self, module: &[String]) -> bool {
        let prefix = if module.is_empty() {
            0
        } else {
            module.iter().map(String::len).sum::<usize>() + module.len()
        };
        self.len + self.top_level * prefix <= MAX_LEN
    }
}

/// The largest rendered text and the deepest nesting that get a `Summary`.
/// Both are below the limits of `syntax::render_typed`, so an expression that
/// the renderer refuses never gets one.
const MAX_LEN: usize = 512 * 1024;
const MAX_HEIGHT: usize = 100;
/// The number of expressions a `Remembered` holds before it drops them all.
pub(super) const MAX_REMEMBERED: usize = 1 << 16;

/// A memo of `Summary` by the address of an expression, holding at most
/// `limit` expressions.
pub(super) struct Remembered {
    /// Each entry holds its expression, so no other expression can take the
    /// address while the entry exists.
    entries: HashMap<usize, (Arc<Spanned<CExpr>>, Option<Summary>)>,
    limit: usize,
}
impl Default for Remembered {
    fn default() -> Self {
        Self::with_limit(MAX_REMEMBERED)
    }
}
impl Remembered {
    pub fn with_limit(limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            limit,
        }
    }
    /// Return what `insert` stored for `expr`: `None` if nothing is stored,
    /// `Some(None)` if `expr` has no summary.
    pub fn get(&self, expr: &Arc<Spanned<CExpr>>) -> Option<Option<Summary>> {
        let (_, summary) = self.entries.get(&(Arc::as_ptr(expr) as usize))?;
        Some(*summary)
    }
    /// Store `summary` for `expr`. Drop every entry first when `limit` are
    /// stored: the expressions of candidates that no request reads again
    /// would otherwise stay alive as long as the memo.
    pub fn insert(&mut self, expr: &Arc<Spanned<CExpr>>, summary: Option<Summary>) {
        if self.entries.len() >= self.limit {
            self.entries.clear();
        }
        if self.limit > 0 {
            self.entries
                .insert(Arc::as_ptr(expr) as usize, (expr.clone(), summary));
        }
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// A memo of `Summary` for child expressions. A `PreparedContext` holds one
/// for all of its requests: the children of the snapshot's expressions keep
/// their addresses from request to request.
#[derive(Default)]
pub(super) struct ExprKeys {
    children: Remembered,
}

struct Digest(std::hash::DefaultHasher, std::hash::DefaultHasher);
impl Digest {
    fn new(tag: u8) -> Self {
        let mut second = std::hash::DefaultHasher::new();
        second.write_u8(0xa5);
        let mut digest = Self(std::hash::DefaultHasher::new(), second);
        digest.add(&tag);
        digest
    }
    fn add<T: Hash + ?Sized>(&mut self, value: &T) {
        value.hash(&mut self.0);
        value.hash(&mut self.1);
    }
    fn finish(&self) -> u128 {
        ((self.0.finish() as u128) << 64) | self.1.finish() as u128
    }
}

impl ExprKeys {
    /// Summarize `expr`, or return `None` if `value_key` must render it:
    /// it names a local variable, binds one, updates a record, nests deeper
    /// than `MAX_HEIGHT` or renders to more than `MAX_LEN` bytes.
    pub fn summary(&mut self, expr: &Spanned<CExpr>) -> Option<Summary> {
        self.node(expr, 0)
    }
    fn child(&mut self, expr: &Arc<Spanned<CExpr>>, depth: usize) -> Option<Summary> {
        if let Some(summary) = self.children.get(expr) {
            return summary;
        }
        let summary = self.node(expr, depth);
        self.children.insert(expr, summary);
        summary
    }
    fn node(&mut self, expr: &Spanned<CExpr>, depth: usize) -> Option<Summary> {
        if depth > MAX_HEIGHT {
            return None;
        }
        // `len` below repeats the format strings of `syntax::render_inner`.
        let mut parts;
        let len;
        match &expr.node {
            CExpr::IntLit(n) => {
                let text = n.to_string();
                parts = Parts::new(1);
                parts.digest.add(&text);
                len = text.len() + 2;
            }
            CExpr::FloatLit(n) => {
                let text = format!("{}e{}", n.significand(), n.exponent());
                parts = Parts::new(2);
                parts.digest.add(&text);
                len = text.len() + 2;
            }
            CExpr::StringLit(text) => {
                parts = Parts::new(3);
                parts.digest.add(text);
                len = quoted(text).len();
            }
            CExpr::Unit => {
                parts = Parts::new(4);
                len = 2;
            }
            CExpr::Var(r) | CExpr::Ctor(r) => {
                parts = Parts::new(5);
                len = parts.named(r)?;
            }
            CExpr::App(f, a) => {
                parts = Parts::new(6);
                len = 3 + parts.add(self.child(f, depth + 1))? + parts.add(self.child(a, depth + 1))?;
            }
            CExpr::BinOp(r, a, b) => {
                parts = Parts::new(7);
                len = 4
                    + parts.named(r)?
                    + parts.add(self.child(a, depth + 1))?
                    + parts.add(self.child(b, depth + 1))?;
            }
            CExpr::Negate(a) => {
                parts = Parts::new(8);
                len = "(Prelude.negate )".len() + parts.add(self.child(a, depth + 1))?;
            }
            CExpr::Section(side, r, a) => {
                let (tag, text) = match side {
                    SectionSide::Left => (18, "( )"),
                    SectionSide::Right => (19, "(Prelude.flip  )"),
                };
                parts = Parts::new(tag);
                len = text.len() + parts.named(r)? + parts.add(self.child(a, depth + 1))?;
            }
            // Rendered as the expression it annotates.
            CExpr::Annotated(_, e) => {
                parts = Parts::new(9);
                len = parts.add(self.child(e, depth + 1))?;
            }
            CExpr::Tuple(es) | CExpr::List(es) => {
                parts = Parts::new(if matches!(expr.node, CExpr::Tuple(_)) { 10 } else { 11 });
                parts.digest.add(&es.len());
                let mut total = 2 + 2 * es.len().saturating_sub(1);
                for e in es {
                    total += parts.add(self.node(e, depth + 1))?;
                }
                len = total;
            }
            CExpr::Record(constructor, fields) => {
                parts = Parts::new(12);
                parts.digest.add(&fields.len());
                let mut total =
                    7 + parts.named(constructor)? + 2 * fields.len().saturating_sub(1);
                for (name, e) in fields {
                    parts.digest.add(name);
                    total += name.len() + 3 + parts.add(self.node(e, depth + 1))?;
                }
                len = total;
            }
            CExpr::RecordUpdate(base, fields) => {
                parts = Parts::new(15);
                parts.digest.add(&fields.len());
                let mut total = 9
                    + parts.add(self.child(base, depth + 1))?
                    + 2 * fields.len().saturating_sub(1);
                for (name, e) in fields {
                    parts.digest.add(name);
                    total += name.len() + 3 + parts.add(self.node(e, depth + 1))?;
                }
                len = total;
            }
            CExpr::FieldAccess(base, name) => {
                parts = Parts::new(13);
                parts.digest.add(name);
                len = 3 + name.len() + parts.add(self.child(base, depth + 1))?;
            }
            CExpr::If(c, t, f) => {
                parts = Parts::new(14);
                len = "(if  then  else )".len()
                    + parts.add(self.child(c, depth + 1))?
                    + parts.add(self.child(t, depth + 1))?
                    + parts.add(self.child(f, depth + 1))?;
            }
            // A lambda, `let` or `case` binds names and renders on several
            // lines.
            _ => return None,
        }
        let height = parts.height + 1;
        if len > MAX_LEN || height > MAX_HEIGHT {
            return None;
        }
        Some(Summary {
            digest: parts.digest.finish(),
            len,
            top_level: parts.top_level,
            height,
        })
    }
}

/// The parts of a `Summary` that a node collects from its children.
struct Parts {
    digest: Digest,
    top_level: usize,
    height: usize,
}
impl Parts {
    fn new(tag: u8) -> Self {
        Self {
            digest: Digest::new(tag),
            top_level: 0,
            height: 0,
        }
    }
    /// Add a child's summary and return the length of the child's text.
    fn add(&mut self, child: Option<Summary>) -> Option<usize> {
        let child = child?;
        self.digest.add(&child.digest);
        self.top_level += child.top_level;
        self.height = self.height.max(child.height);
        Some(child.len)
    }
    /// Add the name `r` and return the length of its rendered text without
    /// the module that `syntax::render_inner` writes in front of a top-level
    /// name. Return `None` if `r` names a local variable or nothing.
    fn named(&mut self, r: &Ref) -> Option<usize> {
        match r {
            Ref::Local(_) | Ref::Unresolved(_) => None,
            Ref::TopLevel(name) => {
                self.digest.add(&(0u8, name));
                if probe::symbolic(name) {
                    Some(name.len() + 2)
                } else {
                    self.top_level += 1;
                    Some(name.len())
                }
            }
            Ref::Builtin(_) | Ref::Imported { .. } => {
                self.digest.add(&(1u8, r));
                Some(global_source(&reference(r, &[])).len())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Return the body of each definition of `source`, a module named `Main`.
    fn bodies(source: &str) -> Vec<Spanned<CExpr>> {
        let raw = knot_syntax::parse(source).unwrap();
        let module = knot_canonical::canonicalize_module(&raw, None).unwrap();
        module
            .decls
            .iter()
            .filter_map(|decl| match &decl.node {
                CDecl::Fn(f) => Some(f.body.clone()),
                _ => None,
            })
            .collect()
    }
    fn site(expr: &Spanned<CExpr>, module: &[&str]) -> Site {
        Site {
            via: None,
            input: None,
            synthetic: false,
            candidate_source: false,
            recipe: None,
            projections: vec![],
            module: module.iter().map(|part| part.to_string()).collect(),
            expr: Arc::new(expr.clone()),
            scope: 0,
            locked: false,
            fixed: false,
            whole: Whole::No,
            ty: None,
        }
    }
    const CLOSED: &str = "module Main where
a = [f 1 2.5, f (-3) 0.125e3, g \"te\\\"xt\\n\" ()]
b = B { x = (1, \"two\"), y = if a == a then h.x else negate 4 }
c = (f 1 |> g) + 2 * 3
d = Just [Nothing, Just (a, h { x = 2 })]
f x y = x
g x y = y
h = H { x = 1 }
data B = B { x :: (Int, String), y :: Int }
data H = H { x :: Int }
";

    #[test]
    fn a_summary_counts_the_bytes_the_renderer_writes() {
        let scopes = vec![BTreeMap::new()];
        for module in [vec![], vec!["Main"], vec!["Deep", "Module"]] {
            for body in bodies(CLOSED).iter().take(4) {
                let site = site(body, &module);
                let (text, helpers) = syntax::render_typed(&site, &scopes, "twineType").unwrap();
                assert_eq!(helpers, "");
                let summary = ExprKeys::default().summary(body).unwrap();
                let prefix = site.module.iter().map(String::len).sum::<usize>() + module.len();
                assert_eq!(summary.len + summary.top_level * prefix, text.len(), "{text}");
            }
        }
    }

    #[test]
    fn expressions_that_render_differently_have_different_digests() {
        let scopes = vec![BTreeMap::new()];
        let source = "module Main where
a = [f 1 2, f 1 2]
b = [f 1 2, f 1 3]
c = [f 1 2, f 1 2.0]
d = [f 1 2, g 1 2]
e = (f 1 2, f 1 2)
h = [f 1 2, f 1 \"2\"]
i = [f 1 2,   f 1 2]
f x y = x
g x y = y
";
        let bodies = bodies(source);
        let mut keys = ExprKeys::default();
        let mut seen: Vec<(String, u128)> = vec![];
        for body in bodies.iter().take(7) {
            let text = syntax::render_typed(&site(body, &["Main"]), &scopes, "twineType")
                .unwrap()
                .0;
            let digest = keys.summary(body).unwrap().digest;
            for (other, other_digest) in &seen {
                assert_eq!(text == *other, digest == *other_digest, "{text} and {other}");
            }
            seen.push((text, digest));
        }
        // `i` is `a` with other spans: the same text and the same digest.
        assert_eq!(seen[0], seen[6]);
    }

    #[test]
    fn an_expression_the_renderer_treats_specially_has_no_summary() {
        let source = "module Main where
a = \\x -> x
b = let y = 1 in y
c = case 1 of
  _ -> 2
e = [1, (\\x -> x) 2]
f x = [x, 1]
";
        let mut keys = ExprKeys::default();
        for body in bodies(source).iter().take(5) {
            assert!(keys.summary(body).is_none(), "{body:?}");
        }
    }

    #[test]
    fn a_memo_at_its_limit_drops_its_entries_and_gives_the_same_summaries() {
        let body = &bodies(CLOSED)[1];
        let expected = ExprKeys::default().summary(body).unwrap();
        for limit in [0, 1, 3] {
            let mut keys = ExprKeys {
                children: Remembered::with_limit(limit),
            };
            for _ in 0..2 {
                let summary = keys.summary(body).unwrap();
                assert_eq!(summary.digest, expected.digest);
                assert_eq!(summary.len, expected.len);
                assert!(keys.children.len() <= limit);
            }
        }
        let mut remembered = Remembered::with_limit(2);
        let exprs: Vec<_> = bodies(CLOSED).into_iter().map(Arc::new).collect();
        for expr in &exprs {
            assert!(remembered.get(expr).is_none());
            remembered.insert(expr, None);
            assert!(matches!(remembered.get(expr), Some(None)));
            assert!(remembered.len() <= 2);
        }
        // The third insertion dropped the first two.
        assert!(remembered.get(&exprs[0]).is_none());
        assert_eq!(Arc::strong_count(&exprs[0]), 1);
    }

    #[test]
    fn a_summary_is_refused_past_the_nesting_and_length_limits() {
        let mut nested = String::from("1");
        for _ in 0..MAX_HEIGHT {
            nested = format!("[{nested}]");
        }
        let deep = bodies(&format!("module Main where\na = {nested}\n"));
        assert!(ExprKeys::default().summary(&deep[0]).is_none());
        let shallow = bodies("module Main where\na = [[[1]]]\n");
        assert!(ExprKeys::default().summary(&shallow[0]).is_some());

        let long = format!("\"{}\"", "x".repeat(MAX_LEN));
        let long = bodies(&format!("module Main where\na = {long}\n"));
        assert!(ExprKeys::default().summary(&long[0]).is_none());
        // A top-level name counts with its module's name in front.
        let names = vec!["f"; MAX_LEN / 8].join(", ");
        let names = bodies(&format!("module Main where\na = [{names}]\nf = 1\n"));
        let summary = ExprKeys::default().summary(&names[0]).unwrap();
        assert!(summary.fits(&[]));
        assert!(!summary.fits(&["A".repeat(8)]));
    }
}
