//! Data families (spec §5.8): `data family F a` declares a type constructor
//! with no constructors of its own, and each `data instance F (T a) = ...`
//! declares the constructors of `F` at one head.
//!
//! The type `F (T a)` stays the application of `F` to `T a` everywhere: the
//! unifier treats `F` as any other type constructor. A data instance only
//! adds constructors whose result type is that application. A table that is
//! keyed by a type's head (records, class instances) reads the family's
//! arguments as well when the head is a family, with `head_matches`.
//!
//! This module checks every data instance of a module: the head names a data
//! family, has one argument per parameter, has a supported shape, and
//! overlaps no other instance in scope.

use std::collections::HashMap;

use knot_canonical::ast::{CDataInstance, CDecl, CType, Ref};
use knot_canonical::prelude::{builtin_type_ref, prelude, Prelude};
use knot_syntax::ast::decl::Import;
use knot_syntax::span::{Span, Spanned};

use crate::error::{TypeError, TypeErrorKind};
use crate::print::ref_name;
use crate::ty::Structure;
use crate::var::{Substitution, TypeVarId};

/// A data instance in scope: its family, its head, and the module that
/// declares it (`None` for the module being checked).
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyInstance {
    pub family: Ref,
    pub head: Vec<CType>,
    pub module: Option<Vec<String>>,
}

impl FamilyInstance {
    /// The instance as source text, with its module if another one declares
    /// it: `F (Maybe a) (in Shapes)`.
    fn describe(&self) -> String {
        let head = show_type(&CType::Named(self.family.clone(), self.head.clone()), false);
        match &self.module {
            Some(module) => format!("{head} (in {})", module.join(".")),
            None => head,
        }
    }
}

/// The name of the only library module that declares data instances.
const PRELUDE: &str = "Prelude";

/// The data families and data instances a module can see.
#[derive(Debug, Clone, Default)]
pub struct FamilyScope {
    /// The number of parameters of each data family.
    pub families: HashMap<Ref, usize>,
    /// Every data instance that the Prelude or an imported module declares.
    pub instances: Vec<FamilyInstance>,
}

impl FamilyScope {
    /// The data families and data instances of the bundled library.
    pub fn builtin() -> Self {
        Self::of_library(prelude())
    }

    /// The data families and data instances that `library` declares.
    pub fn of_library(library: &Prelude) -> Self {
        let families = library
            .types
            .iter()
            .filter(|t| t.family)
            .map(|t| {
                let r = if t.module.is_empty() {
                    Ref::Builtin(t.name.clone())
                } else {
                    Ref::Imported {
                        module: t.module.clone(),
                        name: t.name.clone(),
                    }
                };
                (r, t.params.len())
            })
            .collect();
        let instances = library
            .family_instances
            .iter()
            .map(|(family, head)| FamilyInstance {
                family: builtin_type_ref(family),
                head: head.iter().map(crate::prelude::canonical_type).collect(),
                module: Some(vec![PRELUDE.to_string()]),
            })
            .collect();
        Self {
            families,
            instances,
        }
    }

    /// The scope without the Prelude's own data instances, for checking the
    /// Prelude itself.
    pub fn without_prelude_instances(mut self) -> Self {
        self.instances
            .retain(|i| i.module.as_deref() != Some(&[PRELUDE.to_string()]));
        self
    }

    /// Adds the families `decls` declares. `own` makes the reference for a
    /// name declared there.
    pub fn declare(&mut self, decls: &[Spanned<CDecl>], own: impl Fn(&str) -> Ref) {
        for d in decls {
            if let CDecl::DataFamily(name, params) = &d.node {
                self.families.insert(own(name), params.len());
            }
        }
    }
}

/// `ty` as source text. `atom` parenthesizes an application.
pub fn show_type(ty: &CType, atom: bool) -> String {
    let wrap = |text: String, compound: bool| {
        if atom && compound {
            format!("({text})")
        } else {
            text
        }
    };
    let apply = |head: String, args: &[CType]| {
        let mut text = head;
        for a in args {
            text.push(' ');
            text.push_str(&show_type(a, true));
        }
        wrap(text, !args.is_empty())
    };
    match ty {
        CType::Var(v) => v.clone(),
        CType::Unit => "()".to_string(),
        CType::Named(r, args) => apply(ref_name(r), args),
        CType::VarApp(v, args) => apply(v.clone(), args),
        CType::Tuple(elems) => {
            let parts: Vec<_> = elems.iter().map(|e| show_type(e, false)).collect();
            format!("({})", parts.join(", "))
        }
        CType::Fn(a, b) => wrap(
            format!("{} -> {}", show_type(a, true), show_type(b, false)),
            true,
        ),
    }
}

/// Why `head` is not a supported data instance head, or `None` if it is one:
/// each argument is a type variable, or one type constructor (a nominal type,
/// a tuple, `->` or `()`) applied to type variables, and no variable occurs
/// twice.
pub(crate) fn unsupported_head(head: &[CType]) -> Option<String> {
    fn variable<'a>(ty: &'a CType, nested: bool, seen: &mut Vec<&'a String>) -> Option<String> {
        match ty {
            CType::Var(v) if seen.contains(&v) => Some(format!(
                "the type variable {v} occurs more than once; each variable of a data \
                 instance head must be distinct"
            )),
            CType::Var(v) => {
                seen.push(v);
                None
            }
            other if nested => Some(format!(
                "the argument {} is nested; a type constructor in a data instance head \
                 takes only type variables",
                show_type(other, true)
            )),
            _ => None,
        }
    }
    let mut seen = Vec::new();
    for arg in head {
        let reason = match arg {
            CType::Var(_) => variable(arg, false, &mut seen),
            CType::Named(_, args) | CType::Tuple(args) => {
                args.iter().find_map(|a| variable(a, true, &mut seen))
            }
            CType::Unit => None,
            CType::Fn(from, to) => {
                [from, to].into_iter().find_map(|a| variable(a, true, &mut seen))
            }
            CType::VarApp(..) => Some(
                "a data instance head needs a type constructor, not a type variable applied \
                 to arguments"
                    .to_string(),
            ),
        };
        if reason.is_some() {
            return reason;
        }
    }
    None
}

/// Whether some type is an instance of both heads. Each head is linear and at
/// most one constructor deep, so two heads overlap exactly when no position
/// holds two different constructors.
fn overlaps(a: &[CType], b: &[CType]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            matches!(x, CType::Var(_))
                || matches!(y, CType::Var(_))
                || written_parts(x, y).is_some()
        })
}

/// Checks every data instance in `decls` against `scope`, which holds the
/// module's own families already. An imported instance never names a family
/// or a type that `decls` declares, so the references compare as they are.
pub fn check(decls: &[Spanned<CDecl>], scope: &FamilyScope) -> Vec<TypeError> {
    let mut errors = Vec::new();
    let mut local: Vec<(FamilyInstance, Span)> = Vec::new();
    for d in decls {
        let CDecl::DataInstance(instance) = &d.node else {
            continue;
        };
        // Name resolution has already reported a family that is not in scope.
        if matches!(instance.family, Ref::Unresolved(_)) {
            continue;
        }
        let family = ref_name(&instance.family);
        let Some(&arity) = scope.families.get(&instance.family) else {
            errors.push(TypeError {
                span: d.span,
                kind: TypeErrorKind::NotADataFamily { name: family },
            });
            continue;
        };
        if instance.args.len() != arity {
            errors.push(TypeError {
                span: d.span,
                kind: TypeErrorKind::DataInstanceArity {
                    family,
                    expected: arity,
                    actual: instance.args.len(),
                },
            });
            continue;
        }
        if let Some(reason) = unsupported_head(&instance.args) {
            errors.push(TypeError {
                span: d.span,
                kind: TypeErrorKind::UnsupportedDataInstanceHead { family, reason },
            });
            continue;
        }
        let this = FamilyInstance {
            family: instance.family.clone(),
            head: instance.args.clone(),
            module: None,
        };
        let earlier = scope
            .instances
            .iter()
            .chain(local.iter().map(|(i, _)| i))
            .find(|other| other.family == this.family && overlaps(&other.head, &this.head));
        if let Some(other) = earlier {
            errors.push(TypeError {
                span: d.span,
                kind: TypeErrorKind::OverlappingDataInstances {
                    family,
                    first: other.describe(),
                    second: this.describe(),
                    import: None,
                },
            });
            continue;
        }
        local.push((this, d.span));
    }
    errors
}

/// Each pair of overlapping data instances among `instances`, which the
/// Prelude and the imported modules declare. The second of a pair is the
/// later one in `instances`.
pub fn imported_overlaps(instances: &[FamilyInstance]) -> Vec<(FamilyInstance, FamilyInstance)> {
    let mut pairs = Vec::new();
    for (i, second) in instances.iter().enumerate() {
        let first = instances[..i]
            .iter()
            .find(|first| first.family == second.family && overlaps(&first.head, &second.head));
        if let Some(first) = first {
            pairs.push((first.clone(), second.clone()));
        }
    }
    pairs
}

/// Reports each pair of `overlaps` in a module with the imports `imports`.
/// The error is at the import that brings the second instance into the
/// module, and names that import. `reaches` says whether an import of the
/// first module also loads the second.
pub fn report_imported(
    overlaps: &[(FamilyInstance, FamilyInstance)],
    imports: &[Import],
    reaches: impl Fn(&[String], &[String]) -> bool,
) -> Vec<TypeError> {
    overlaps
        .iter()
        .map(|(first, second)| {
            let import = second.module.as_ref().and_then(|module| {
                imports
                    .iter()
                    .find(|i| i.module == *module)
                    .or_else(|| imports.iter().find(|i| reaches(&i.module, module)))
            });
            TypeError {
                span: import.map_or(Span::new(0, 0), |i| i.span),
                kind: TypeErrorKind::OverlappingDataInstances {
                    family: ref_name(&second.family),
                    first: first.describe(),
                    second: second.describe(),
                    import: import.map(|i| format!("import {}", i.module.join("."))),
                },
            }
        })
        .collect()
}

/// The data instances `decls` declares, as another module sees them.
pub(crate) fn exported(decls: &[Spanned<CDecl>], module: &[String]) -> Vec<FamilyInstance> {
    use crate::modules::{qualify, qualify_type};
    decls
        .iter()
        .filter_map(|d| match &d.node {
            CDecl::DataInstance(CDataInstance { family, args, .. }) => Some(FamilyInstance {
                family: qualify(family, module),
                head: args.iter().map(|t| qualify_type(t, module)).collect(),
                module: Some(module.to_vec()),
            }),
            _ => None,
        })
        .collect()
}

/// The type that each variable of the data instance head `head` stands for
/// when the family's arguments are `args`, or `None` if `args` do not have the
/// constructors that `head` names. A head variable matches every type.
///
/// `parts` reads one argument against the constructor of one head position:
/// it returns the argument's own arguments if the argument has that
/// constructor. Every matcher of a head goes through this function, each with
/// the `parts` of its representation of types.
pub fn match_head<T: Clone>(
    head: &[CType],
    args: &[T],
    parts: impl Fn(&CType, &T) -> Option<Vec<T>>,
) -> Option<HashMap<String, T>> {
    if head.len() != args.len() {
        return None;
    }
    let mut vars = HashMap::new();
    for (pattern, arg) in head.iter().zip(args) {
        if let CType::Var(v) = pattern {
            vars.insert(v.clone(), arg.clone());
            continue;
        }
        let actual = parts(pattern, arg)?;
        let patterns: Vec<&CType> = match pattern {
            CType::Named(_, patterns) | CType::Tuple(patterns) => patterns.iter().collect(),
            CType::Fn(from, to) => vec![from, to],
            _ => Vec::new(),
        };
        for (p, x) in patterns.into_iter().zip(actual) {
            if let CType::Var(v) = p {
                vars.insert(v.clone(), x);
            }
        }
    }
    Some(vars)
}

/// The `parts` of a written type: see `match_head`.
pub fn written_parts(pattern: &CType, arg: &CType) -> Option<Vec<CType>> {
    match (pattern, arg) {
        (CType::Named(r, ps), CType::Named(s, xs)) if r == s && ps.len() == xs.len() => {
            Some(xs.clone())
        }
        (CType::Tuple(ps), CType::Tuple(xs)) if ps.len() == xs.len() => Some(xs.clone()),
        (CType::Fn(..), CType::Fn(from, to)) => Some(vec![(**from).clone(), (**to).clone()]),
        (CType::Unit, CType::Unit) => Some(Vec::new()),
        _ => None,
    }
}

/// The `parts` of a type in `sub`, read without changing `sub`: see
/// `match_head`. A type that is not known yet has no constructor.
pub fn inferred_parts(
    sub: &Substitution,
) -> impl Fn(&CType, &TypeVarId) -> Option<Vec<TypeVarId>> + '_ {
    |pattern, arg| match (pattern, sub.head_normal_readonly(*arg)?) {
        (CType::Named(r, ps), Structure::App(s, xs)) if *r == s && ps.len() == xs.len() => Some(xs),
        (CType::Tuple(ps), Structure::Tuple(xs)) if ps.len() == xs.len() => Some(xs),
        (CType::Fn(..), Structure::Fn(from, to)) => Some(vec![from, to]),
        (CType::Unit, Structure::Unit) => Some(Vec::new()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, args: Vec<CType>) -> CType {
        CType::Named(Ref::Builtin(name.to_string()), args)
    }

    fn var(name: &str) -> CType {
        CType::Var(name.to_string())
    }

    #[test]
    fn heads_overlap_unless_a_position_holds_two_constructors() {
        let int = named("Int", vec![]);
        let float = named("Float", vec![]);
        let maybe = named("Maybe", vec![var("a")]);
        assert!(overlaps(&[int.clone()], &[int.clone()]));
        assert!(!overlaps(&[int.clone()], &[float.clone()]));
        assert!(overlaps(&[var("a")], &[int.clone()]));
        assert!(overlaps(&[maybe.clone()], &[named("Maybe", vec![var("b")])]));
        assert!(!overlaps(&[maybe], &[int.clone()]));
        assert!(overlaps(&[int.clone(), var("b")], &[var("a"), float.clone()]));
        assert!(!overlaps(&[int.clone(), var("b")], &[float, var("a")]));
        let pair = CType::Tuple(vec![var("a"), var("b")]);
        let triple = CType::Tuple(vec![var("a"), var("b"), var("c")]);
        assert!(overlaps(&[pair.clone()], &[pair.clone()]));
        assert!(!overlaps(&[pair.clone()], &[triple]));
        assert!(!overlaps(&[pair], &[CType::Unit]));
        assert!(overlaps(&[CType::Unit], &[CType::Unit]));
    }

    #[test]
    fn a_head_takes_variables_and_one_constructor_applied_to_variables() {
        let int = named("Int", vec![]);
        assert_eq!(unsupported_head(&[int.clone()]), None);
        assert_eq!(unsupported_head(&[named("Maybe", vec![var("a")])]), None);
        assert_eq!(unsupported_head(&[var("a"), int.clone()]), None);
        assert_eq!(unsupported_head(&[CType::Tuple(vec![var("a"), var("b")])]), None);
        assert_eq!(unsupported_head(&[CType::Unit]), None);
        let nested = unsupported_head(&[named("Maybe", vec![int.clone()])]).unwrap();
        assert!(nested.contains("nested"), "{nested}");
        let repeated = unsupported_head(&[var("a"), var("a")]).unwrap();
        assert!(repeated.contains("more than once"), "{repeated}");
        let repeated = unsupported_head(&[named("Either", vec![var("a"), var("a")])]).unwrap();
        assert!(repeated.contains("more than once"), "{repeated}");
        let function = |from: &CType, to: &CType| {
            CType::Fn(Box::new(from.clone()), Box::new(to.clone()))
        };
        assert_eq!(unsupported_head(&[function(&var("a"), &var("b"))]), None);
        let nested = unsupported_head(&[function(&int, &var("b"))]).unwrap();
        assert!(nested.contains("nested"), "{nested}");
        let repeated = unsupported_head(&[function(&var("a"), &var("a"))]).unwrap();
        assert!(repeated.contains("more than once"), "{repeated}");
    }

    /// A library whose Prelude declares a family and an instance of it. The
    /// bundled Prelude declares neither.
    fn library() -> Prelude {
        let source = "module Prelude where\n\
                      data Int\n\
                      data Float\n\
                      data family PReq a\n\
                      data instance PReq Int = PExactly Int | PAnything\n";
        let module = knot_syntax::parse_library(source).unwrap();
        Prelude::from_modules([("Prelude", &module)]).unwrap()
    }

    fn instance_of(family: Ref, head: CType, ctor: &str) -> Spanned<CDecl> {
        Spanned::new(
            Span::new(7, 9),
            CDecl::DataInstance(CDataInstance {
                family,
                args: vec![head.clone()],
                variants: vec![(ctor.to_string(), vec![head])],
                fields: None,
            }),
        )
    }

    #[test]
    fn an_instance_of_a_generated_module_cannot_overlap_one_of_the_prelude() {
        let scope = FamilyScope::of_library(&library());
        let family = Ref::Builtin("PReq".to_string());
        assert_eq!(scope.families.get(&family), Some(&1));
        let mine = instance_of(family.clone(), named("Int", vec![]), "Mine");
        let errors = check(&[mine], &scope);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].span, Span::new(7, 9));
        assert_eq!(
            errors[0].kind,
            TypeErrorKind::OverlappingDataInstances {
                family: "PReq".to_string(),
                first: "PReq Int (in Prelude)".to_string(),
                second: "PReq Int".to_string(),
                import: None,
            }
        );
        // Another head of the same family is free.
        let other = instance_of(family, named("Float", vec![]), "Mine");
        assert!(check(&[other], &scope).is_empty());
        // The Prelude's own instances do not overlap themselves when the
        // Prelude is the module being checked.
        assert!(scope.without_prelude_instances().instances.is_empty());
    }

    #[test]
    fn an_overlap_between_imports_is_reported_at_the_import_of_the_second() {
        let instance = |module: &str| FamilyInstance {
            family: Ref::Builtin("PReq".to_string()),
            head: vec![named("Int", vec![])],
            module: Some(vec![module.to_string()]),
        };
        let pairs = imported_overlaps(&[instance("Prelude"), instance("B"), instance("C")]);
        let modules: Vec<_> = pairs
            .iter()
            .map(|(a, b)| (a.module.clone().unwrap().join("."), b.module.clone().unwrap().join(".")))
            .collect();
        assert_eq!(modules, [("Prelude".into(), "B".into()), ("Prelude".into(), "C".into())]);
        let import = |module: &str, start| Import {
            module: vec![module.to_string()],
            qualified: false,
            alias: None,
            names: knot_syntax::ast::decl::ImportNames::All,
            generated: false,
            span: Span::new(start, start + 8),
        };
        // `A` imports `C`; the module imports `A` and `B`.
        let imports = [import("A", 20), import("B", 40)];
        let errors = report_imported(&pairs, &imports, |from, to| from == ["A"] && to == ["C"]);
        let reported: Vec<_> = errors
            .iter()
            .map(|e| match &e.kind {
                TypeErrorKind::OverlappingDataInstances { import, .. } => {
                    (e.span.start, import.clone().unwrap())
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(reported, [(40, "import B".to_string()), (20, "import A".to_string())]);
    }

    #[test]
    fn one_matcher_reads_written_and_inferred_types() {
        let head = [named("Maybe", vec![var("a")]), var("b")];
        let int = named("Int", vec![]);
        let written = [named("Maybe", vec![int.clone()]), CType::Unit];
        let bound = match_head(&head, &written, written_parts).unwrap();
        assert_eq!(bound["a"], int);
        assert_eq!(bound["b"], CType::Unit);
        assert!(match_head(&head, &[int.clone(), int.clone()], written_parts).is_none());
        assert!(match_head(&head, &written[..1], written_parts).is_none());
        // A type variable in the place of a constructor does not match it.
        assert!(match_head(&head, &[var("m"), int.clone()], written_parts).is_none());

        let mut sub = Substitution::new();
        let unknown = sub.fresh_unbound();
        let element = sub.fresh_bound(Structure::App(Ref::Builtin("Int".into()), vec![]));
        let maybe = sub.fresh_bound(Structure::App(Ref::Builtin("Maybe".into()), vec![element]));
        let bound = match_head(&head, &[maybe, unknown], inferred_parts(&sub)).unwrap();
        assert_eq!((bound["a"], bound["b"]), (element, unknown));
        assert!(match_head(&head, &[unknown, unknown], inferred_parts(&sub)).is_none());
    }

    #[test]
    fn an_instance_is_described_with_its_head_and_module() {
        let instance = FamilyInstance {
            family: Ref::TopLevel("F".into()),
            head: vec![named("Maybe", vec![var("a")]), CType::Tuple(vec![var("b"), var("c")])],
            module: Some(vec!["Shapes".into(), "Round".into()]),
        };
        assert_eq!(instance.describe(), "F (Maybe a) (b, c) (in Shapes.Round)");
    }
}
