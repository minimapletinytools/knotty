//! Seeds the scheme environment and instance table from the library
//! modules (`knot_canonical::prelude`: `Prelude.knot`, `Map.knot`). Every builtin value,
//! constructor, interface method, and operator gets its scheme from its
//! declared signature; every builtin instance comes from an `instance`
//! line. Nothing is restated here by hand.

use std::collections::HashMap;
use std::sync::Arc;

use knot_canonical::prelude::{builtin_type_ref, prelude};
use knot_syntax::ast::ty::{Constraint, Type, TypeSignature};

use crate::interface::instance::InstanceTable;
use crate::sig::{build, VarBinding};
use crate::solve::{SchemeEnv, SchemeKey};
use crate::ty::Scheme;
use crate::var::{Substitution, TypeVarId};

/// The state that every check starts from: the Prelude's arena, schemes and
/// instances. The bundled prelude is fixed for this binary, so construct them
/// once. A check clones the arena and extends the schemes
/// (`SchemeEnv::over`) and the instances (`InstanceTable::over`): scheme IDs
/// refer to slots in that arena. Hosts, imported modules and user
/// declarations are added only to the clone and the extensions.
pub(crate) fn initial_state() -> &'static (Substitution, SchemeEnv, Arc<InstanceTable>) {
    static INITIAL: std::sync::OnceLock<(Substitution, SchemeEnv, Arc<InstanceTable>)> =
        std::sync::OnceLock::new();
    INITIAL.get_or_init(|| {
        let mut sub = Substitution::new();
        let (env, table) = seed(&mut sub);
        (sub, env, Arc::new(table))
    })
}

/// The units of the derived data family for the data types of the library
/// module `module`, for a module of the library other than the Prelude that
/// declares a data type. The first call for a module checks it.
pub(crate) fn library_units(
    module: &[String],
) -> Option<&'static std::sync::Arc<crate::request::Units>> {
    type Units = Option<std::sync::Arc<crate::request::Units>>;
    static UNITS: std::sync::OnceLock<std::collections::HashMap<&'static str, std::sync::OnceLock<Units>>> =
        std::sync::OnceLock::new();
    if !knot_canonical::prelude::library_requests(module)?.declares_type() {
        return None;
    }
    let modules = UNITS.get_or_init(|| {
        let library = knot_canonical::prelude::LIBRARY.iter();
        library.map(|(name, _)| (*name, std::sync::OnceLock::new())).collect()
    });
    let name = module.first()?;
    let units = modules.get(name.as_str())?.get_or_init(|| {
        let program = crate::check::check_library_program(name)
            .unwrap_or_else(|report| panic!("{name}.knot: {:?}", report.errors));
        program.units
    });
    units.as_ref()
}

/// The units of the derived data family for the data types of the Prelude
/// (`crate::request::Units`), for a module that demands one: every module
/// imports the Prelude, and none has its checked program.
pub(crate) fn units() -> &'static std::sync::Arc<crate::request::Units> {
    static UNITS: std::sync::OnceLock<std::sync::Arc<crate::request::Units>> =
        std::sync::OnceLock::new();
    UNITS.get_or_init(|| {
        let hosts = crate::host::HostDeclarations::default();
        let kinds = crate::kind::check_kinds_with_imports(&[], &hosts, &Default::default()).1;
        std::sync::Arc::new(crate::request::Units::new(
            &["Prelude".to_string()],
            // Lowering gives a unit the revision that the Prelude has in the
            // program it lowers into.
            crate::program::ModuleRevisionId::fresh(),
            // No check of the Prelude's own program is at hand to say where
            // its nodes end. `every_instance_of_the_prelude_checks` in
            // `knot-core/tests/lowering.rs` holds these units to nodes that
            // the Prelude's program does not have.
            0,
            true,
            knot_canonical::prelude::prelude().requests.clone(),
            Arc::new(kinds),
            initial_state().2.clone(),
        ))
    })
}

pub fn seed(sub: &mut Substitution) -> (SchemeEnv, InstanceTable) {
    let mut env = SchemeEnv::new();
    let mut table = InstanceTable::new();
    let p = prelude();

    for ctor in &p.ctors {
        let scheme = scheme_from(sub, &ctor.sig, &[]);
        env.insert(SchemeKey::Builtin(ctor.name.clone()), scheme);
    }
    for iface in &p.interfaces {
        let class_constraint = Constraint::on_vars(&iface.name, &iface.vars);
        for (method, sig) in &iface.methods {
            let scheme = scheme_from(sub, sig, std::slice::from_ref(&class_constraint));
            env.insert(SchemeKey::Builtin(method.clone()), scheme);
        }
    }
    for value in &p.values {
        let scheme = scheme_from(sub, &value.sig, &[]);
        let key = if value.module.is_empty() {
            SchemeKey::Builtin(value.name.clone())
        } else {
            SchemeKey::Imported(value.module.clone(), value.name.clone())
        };
        env.insert(key, scheme);
    }
    for family in crate::family::FamilyScope::builtin().families.into_keys() {
        table.declare_family(family);
    }
    for inst in &p.instances {
        let targets = inst.targets.iter().map(canonical_type).collect::<Vec<_>>();
        let context = inst
            .context
            .iter()
            .map(|c| knot_canonical::ast::CConstraint {
                interface: c.interface.clone(),
                args: c.args.iter().map(canonical_type).collect(),
            })
            .collect::<Vec<_>>();
        let on_family = matches!(
            targets.as_slice(),
            [knot_canonical::ast::CType::Named(head, _)] if table.is_family(head)
        );
        // An instance on a tuple or on `()` is a pattern, as a binary
        // instance is.
        let nominal = matches!(targets.as_slice(), [knot_canonical::ast::CType::Named(..)]);
        if nominal && !on_family && context.iter().all(|c| c.args.len() == 1) {
            let knot_canonical::ast::CType::Named(head, _) = &targets[0] else {
                unreachable!("a nominal target");
            };
            table.insert_builtin(
                &inst.interface,
                head.clone(),
                crate::interface::instance::instance_requires(&targets[0], &context),
            );
        } else {
            let head = crate::interface::instance::dictionary_head(&inst.interface, &targets);
            let name = match head {
                knot_canonical::ast::Ref::TopLevel(n) => n,
                _ => unreachable!(),
            };
            table.insert_relation(
                &inst.interface,
                knot_canonical::ast::Ref::Builtin(name),
                targets,
                context,
                crate::interface::instance::InstanceKind::BuiltIn,
            );
        }
    }
    (env, table)
}

/// A fully generalized scheme for one prelude signature: every type
/// variable quantified, `extra` constraints added to the signature's own.
fn scheme_from(sub: &mut Substitution, sig: &TypeSignature, extra: &[Constraint]) -> Scheme {
    let mut vars: HashMap<String, VarBinding> = HashMap::new();
    let mut order: Vec<TypeVarId> = Vec::new();
    // Type arguments give the variables of a method's class first.
    let mut names: Vec<String> = Vec::new();
    for c in extra {
        c.args.iter().for_each(|arg| arg.collect_vars(&mut names));
    }
    for name in sig.quantified_vars() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    for name in names {
        let v = sub.fresh_unbound();
        order.push(v);
        vars.insert(name, VarBinding::Ty(v));
    }
    let ty = build(sub, &sig.ty, &mut vars, &mut |_, name| {
        unreachable!("`quantified_vars` leaves out `{name}`")
    });
    let constraints = sig
        .constraints
        .iter()
        .chain(extra)
        .filter_map(|c| {
            crate::sig::constraint_args(sub, &vars, &c.args).map(|v| (v, c.interface.clone()))
        })
        .collect();
    Scheme {
        vars: order,
        specified: true,
        constraints,
        ty,
    }
}

/// Prelude patterns only use variables and nominal applications.
pub(crate) fn canonical_type(ty: &Type) -> knot_canonical::ast::CType {
    use knot_canonical::ast::CType;
    match ty {
        Type::Var(v) => CType::Var(v.clone()),
        Type::Named(n, args) => CType::Named(
            builtin_type_ref(n),
            args.iter().map(canonical_type).collect(),
        ),
        Type::Tuple(args) => CType::Tuple(args.iter().map(canonical_type).collect()),
        Type::Fn(from, to) => {
            CType::Fn(Box::new(canonical_type(from)), Box::new(canonical_type(to)))
        }
        Type::Unit => CType::Unit,
        _ => panic!("unsupported prelude instance pattern"),
    }
}

#[cfg(test)]
mod tests {
    use crate::check::check_source;

    fn types_of(src: &str) -> Vec<(String, String)> {
        let report = check_source(src);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        report.types
    }

    fn type_of(src: &str, name: &str) -> String {
        types_of(src)
            .into_iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("no binding {name}"))
            .1
    }

    fn rejects(src: &str, kind_prefix: &str) {
        let report = check_source(src);
        assert!(
            report
                .errors
                .iter()
                .any(|e| format!("{:?}", e.kind).starts_with(kind_prefix)),
            "expected {kind_prefix}, got {:?}",
            report.errors
        );
    }

    #[test]
    fn fresh_prelude_state_isolated_from_prior_check_mutations() {
        use super::*;
        use crate::ty::Structure;
        use knot_canonical::ast::Ref;

        let (prelude_sub, prelude_env, prelude_table) = initial_state();
        let mut first = prelude_sub.clone();
        let mut env = SchemeEnv::over(prelude_env);
        let mut table = InstanceTable::new().over(prelude_table.clone());
        let just = SchemeKey::Builtin("Just".into());
        let original = env.get(&just).unwrap().clone();
        first.bind(
            original.vars[0],
            Structure::App(Ref::Builtin("Int".into()), vec![]),
        );
        first.set_level(7);
        let first_node = first.fresh_node();
        first.fresh_node();
        env.insert(just.clone(), Scheme::monomorphic(original.vars[0]));
        let local = Ref::TopLevel("LocalOnly".into());
        table.insert_builtin("Eq", local.clone(), vec![]);

        let mut second = prelude_sub.clone();
        let env = SchemeEnv::over(prelude_env);
        let table = InstanceTable::new().over(prelude_table.clone());
        assert_eq!(second.level(), 0);
        assert_eq!(second.fresh_node(), first_node);
        assert_eq!(env.get(&just), Some(&original));
        assert!(second.is_unbound(original.vars[0]));
        assert!(!table.has_instance("Eq", &local));
        assert!(table.has_instance("Eq", &Ref::Builtin("Int".into())));
        assert_eq!(
            crate::print::print_scheme(&mut second, &original),
            "a -> Maybe a"
        );
    }

    #[test]
    fn builtin_values_have_their_declared_types() {
        assert_eq!(type_of("f = compare\n", "f"), "Ord a => a -> a -> Ordering");
        assert_eq!(
            type_of("f = fmap\n", "f"),
            "Functor c => (a -> b) -> c a -> c b"
        );
        assert_eq!(type_of("f = map\n", "f"), "(a -> b) -> List a -> List b");
        assert_eq!(
            type_of("f = traverse\n", "f"),
            "(Applicative b, Traversable d) => (a -> b c) -> d a -> b (d c)"
        );
        assert_eq!(type_of("f = Just\n", "f"), "a -> Maybe a");
        assert_eq!(
            type_of("f = Map.lookup\n", "f"),
            "Ord a => a -> Map.Map a b -> Maybe b"
        );
    }

    #[test]
    fn operators_are_typed_through_the_prelude() {
        assert_eq!(type_of("f x y = x + y\n", "f"), "Num a => a -> a -> a");
        assert_eq!(type_of("f x y = x < y\n", "f"), "Ord a => a -> a -> Bool");
        assert_eq!(type_of("f x xs = x : xs\n", "f"), "a -> List a -> List a");
        assert_eq!(type_of("f = (<>)\n", "f"), "Semigroup a => a -> a -> a");
        assert_eq!(type_of("f x = -x\n", "f"), "Num a => a -> a");
        assert_eq!(type_of("f = (- 2)\n", "f"), "Int");
        assert_eq!(type_of("f x = (x -)\n", "f"), "Num a => a -> a -> a");
        assert_eq!(type_of("f = (<> \"!\")\n", "f"), "String -> String");
        assert_eq!(type_of("f = (\"!\" :)\n", "f"), "List String -> List String");
        assert_eq!(type_of("f x = (!! x)\n", "f"), "Int -> List a -> a");
        assert_eq!(type_of("f x = (`elem` [x])\n", "f"), "Eq a => a -> a -> Bool");
        assert_eq!(type_of("f g h = g . h\n", "f"), "(a -> b) -> (c -> a) -> c -> b");
        assert_eq!(type_of("f g x = g $ x\n", "f"), "(a -> b) -> a -> b");
        assert_eq!(type_of("f g x = x |> g\n", "f"), "(a -> b) -> a -> b");
    }

    #[test]
    fn builtin_instances_resolve() {
        assert_eq!(type_of("f = compare LT GT == EQ\n", "f"), "Bool");
        assert_eq!(type_of("f = \"a\" <> \"b\"\n", "f"), "String");
        assert_eq!(type_of("f = [1] <> mempty\n", "f"), "List Int");
        assert_eq!(type_of("f = show (Just [1.5])\n", "f"), "String");
        assert_eq!(type_of("f = map\n", "f"), "(a -> b) -> List a -> List b");
        assert_eq!(
            type_of("f = traverse (\\x -> Just x) [1]\n", "f"),
            "Maybe (List Int)"
        );
        assert_eq!(type_of("f = fromIntegral 3 / 2.0\n", "f"), "Float");
    }

    #[test]
    fn missing_builtin_instances_are_rejected() {
        // `1.5` is `Fractional a`, `mod` needs `Integral a`, and no default
        // fits both: ambiguous, as in Haskell.
        rejects("f = mod 1.5 2.0\n", "AmbiguousConstraint");
        rejects("f = fmap (\\x -> x) 5\n", "NoInstance");
        rejects("f = \"a\" + \"b\"\n", "NoInstance");
    }

    #[test]
    fn do_notation_works_over_two_parameter_types() {
        assert_eq!(
            type_of(
                "f :: Either String Int\nf = do\n  x <- Right 1\n  y <- Right 2\n  pure (x + y)\n",
                "f"
            ),
            "Either String Int"
        );
    }

    /// The scheme of a library value keeps a constraint whose argument is a
    /// type application: a call from another module passes its dictionary.
    #[test]
    fn a_library_signature_keeps_a_context_on_an_applied_type() {
        let library = knot_syntax::parse_library(
            "module Prelude where\n\
             accepts :: Constriction (Sensitivity a) a => Sensitivity a -> a -> Bool\n\
             accepts = fits\n",
        )
        .unwrap();
        let signature = library
            .decls
            .iter()
            .find_map(|d| match &d.node {
                knot_syntax::ast::decl::Decl::Fn(f) => f.signature.as_ref(),
                _ => None,
            })
            .unwrap();
        let mut sub = crate::var::Substitution::new();
        let scheme = super::scheme_from(&mut sub, &signature.node, &[]);
        let [(arguments, interface)] = scheme.constraints.as_slice() else {
            panic!("{:?}", scheme.constraints);
        };
        assert_eq!(interface, "Constriction");
        assert_eq!(crate::print::print_type(&mut sub, *arguments), "(Sensitivity a) a");
    }
}
