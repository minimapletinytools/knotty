//! `Decl`/`Module` -> `CDecl`/`CModule`: the entry point that ties every other
//! `resolve::*` module together.
//!
//! Top-level names are collected in a first pass over *every* declaration
//! before any declaration's body is resolved, in `collect_top_level` — this is
//! what lets top-level bindings (and ADT constructors) be mutually recursive
//! and referenced regardless of source order, matching a whole module's `let`-
//! like semantics (spec §1's laziness makes this sound the same way it makes
//! recursive `let` bindings sound).
//!
//! Duplicate top-level names are *not* re-checked here — that's already a
//! post-parse check in `knot_syntax::validate`,
//! so both entry points below assume their input already passed it (which
//! `knot_syntax::parse` already runs automatically; a caller using
//! `parse_decls` directly, as `knot-syntax`'s own corpus harness does, should
//! run `knot_syntax::validate::validate_module` itself first).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use knot_syntax::ast::decl::{
    Decl, ExposedItem, Exports, FnDef, ImportNames, InstanceDecl, InterfaceDecl, Module,
};
use knot_syntax::ast::ty::Type;
use knot_syntax::span::{Span, Spanned};

use crate::ast::{
    CAnnotation, CDataInstance, CDecl, CFnDef, CInstanceDecl, CInterfaceDecl, CModule,
};
use crate::env::{Env, ModuleRegistry};
use crate::error::{CanonError, CanonErrorKind};
use crate::prelude;
use crate::resolve::alias::expand_aliases;
use crate::resolve::expr::resolve_expr;
use crate::resolve::pattern::resolve_pattern_group;
use crate::resolve::ty;

/// Full module, with a real import list to check qualifiers against — see
/// `env.rs`'s module docs on strict vs. permissive qualifier resolution.
pub fn resolve_module(
    module: &Module,
    registry: Option<&dyn ModuleRegistry>,
) -> (CModule, Vec<CanonError>) {
    let mut env = Env::for_module(&module.imports, registry);
    env.set_module(&module.name);
    let (cmodule, mut errors) = resolve_module_in(module, env, registry, Derive::Analyse);
    check_reserved_qualifiers(module, &mut errors);
    (cmodule, errors)
}

/// A library module (`prelude::LIBRARY`). The Prelude's own top-level names
/// resolve to `Ref::Builtin`, the same references every other module (and
/// the checker's built-in syntax, like `if` needing a `Bool`) uses for them.
pub fn resolve_library_module(module: &Module, is_prelude: bool) -> (CModule, Vec<CanonError>) {
    let mut env = Env::for_module(&module.imports, None);
    env.set_own_names_builtin(is_prelude);
    env.set_module(&module.name);
    // The built-in environment holds the Prelude's requests.
    let derive = if is_prelude {
        Derive::Prelude
    } else {
        Derive::Analyse
    };
    resolve_module_in(module, env, None, derive)
}

/// Which data types of a module have an instance of the derived data family
/// (`crate::derived`).
enum Derive {
    /// Each data type of the module that can have one.
    Analyse,
    /// The ones the built-in environment holds for the Prelude.
    Prelude,
}

/// Reports a module name, an imported module or an import alias that the
/// qualifier of the derived data family reserves.
fn check_reserved_qualifiers(module: &Module, errors: &mut Vec<CanonError>) {
    let reserved = |name: &[String], span: Span, errors: &mut Vec<CanonError>| {
        if crate::derived::is_reserved_module(name) {
            errors.push(CanonError::new(
                CanonErrorKind::ReservedQualifier(name.join(".")),
                span,
            ));
        }
    };
    // No list names the constructors of an instance of the family: a module
    // exports them with the type they are requests for, and an import brings
    // them in with that type.
    let listed = |items: &[ExposedItem], list: &str, span: Span, errors: &mut Vec<CanonError>| {
        let names_family = items.iter().any(|item| match item {
            ExposedItem::TypeWithVariants(name) | ExposedItem::TypeWithItems(name, _) => {
                name == crate::derived::FAMILY
            }
            ExposedItem::Value(_) | ExposedItem::TypeOnly(_) => false,
        });
        if names_family {
            errors.push(CanonError::new(
                CanonErrorKind::Custom(format!(
                    "{list} list cannot name the constructors of a {family} instance: a                      module exports them with the type they are requests for, and they are                      in scope under the qualifier `{family}` where that type is imported",
                    family = crate::derived::FAMILY
                )),
                span,
            ));
        }
    };
    reserved(&module.name, Span::new(0, 0), errors);
    if let Exports::Some(items) = &module.exports {
        listed(items, "an export", Span::new(0, 0), errors);
    }
    for import in &module.imports {
        reserved(&import.module, import.span, errors);
        if let Some(alias) = &import.alias {
            let alias: Vec<String> = alias.split('.').map(str::to_string).collect();
            reserved(&alias, import.span, errors);
        }
        match &import.names {
            ImportNames::Only(items) => listed(items, "an import", import.span, errors),
            ImportNames::Hiding(items) => listed(items, "a `hiding`", import.span, errors),
            ImportNames::All => {}
        }
    }
}

fn resolve_module_in(
    module: &Module,
    mut env: Env,
    registry: Option<&dyn ModuleRegistry>,
    derive: Derive,
) -> (CModule, Vec<CanonError>) {
    let mut errors = Vec::new();
    collect_top_level(&mut env, &module.decls);
    check_duplicate_constructors(&module.decls, &mut errors);
    let requests = match derive {
        Derive::Analyse => derive_instances(&mut env, &module.decls, |decls, errors| {
            crate::resolve::alias::expand_module_aliases(decls, &module.imports, registry, errors)
        }),
        Derive::Prelude => {
            let requests = prelude::prelude().requests.clone();
            env.set_requests(requests.clone());
            requests
        }
    };
    let mut decls: Vec<Spanned<CDecl>> = module
        .decls
        .iter()
        .filter_map(|d| resolve_decl(&mut env, d, &mut errors))
        .collect();
    crate::resolve::alias::expand_module_aliases(
        &mut decls,
        &module.imports,
        registry,
        &mut errors,
    );
    if matches!(derive, Derive::Analyse) {
        check_reserved_instances(&decls, &mut errors);
    }
    (
        CModule {
            name: module.name.clone(),
            exports: module.exports.clone(),
            imports: module.imports.clone(),
            decls,
            requests,
        },
        errors,
    )
}

/// A bare declaration list with no module header/imports (`parse_decls`'s
/// world) — qualified references are trusted at face value; see `env.rs`.
/// The module's name is `Main`.
/// The second result holds the data types of the list that have an instance
/// of the derived data family.
pub fn resolve_decls_with_requests(
    decls: &[Spanned<Decl>],
) -> (Vec<Spanned<CDecl>>, Arc<crate::derived::Requests>, Vec<CanonError>) {
    let mut env = Env::for_decls();
    let mut errors = Vec::new();
    collect_top_level(&mut env, decls);
    check_duplicate_constructors(decls, &mut errors);
    let requests = derive_instances(&mut env, decls, |decls, errors| expand_aliases(decls, errors));
    let mut cdecls: Vec<Spanned<CDecl>> = decls
        .iter()
        .filter_map(|d| resolve_decl(&mut env, d, &mut errors))
        .collect();
    expand_aliases(&mut cdecls, &mut errors);
    check_reserved_instances(&cdecls, &mut errors);
    (cdecls, requests, errors)
}

#[cfg(test)]
pub fn resolve_decls(decls: &[Spanned<Decl>]) -> (Vec<Spanned<CDecl>>, Vec<CanonError>) {
    let (cdecls, _, errors) = resolve_decls_with_requests(decls);
    (cdecls, errors)
}

/// Reports each instance of `decls` that only the compiler declares
/// (`derived::owns_instance`), whether or not it overlaps a generated one.
fn check_reserved_instances(decls: &[Spanned<CDecl>], errors: &mut Vec<CanonError>) {
    for decl in decls {
        let CDecl::Instance(instance) = &decl.node else { continue };
        if crate::derived::owns_instance(&instance.interface, &instance.targets) {
            errors.push(CanonError::new(
                CanonErrorKind::ReservedInstance(crate::derived::reserved_instance(
                    &instance.interface,
                )),
                decl.span,
            ));
        }
    }
}

/// Finds the data types that `decls` declares and that have an instance of
/// the derived data family (`crate::derived`), and gives them to `env`, so
/// that the bodies of `decls` can name the constructors of their instances.
///
/// The field types decide which types have an instance, so this resolves the
/// `data` and `type` declarations ahead of the rest and expands their aliases
/// with `expand`. It reports nothing: the pass over every declaration reports
/// each error of these declarations.
fn derive_instances(
    env: &mut Env,
    decls: &[Spanned<Decl>],
    expand: impl FnOnce(&mut Vec<Spanned<CDecl>>, &mut Vec<CanonError>),
) -> Arc<crate::derived::Requests> {
    use crate::derived::Requests;
    let mut ignored = Vec::new();
    let mut types: Vec<Spanned<CDecl>> = decls
        .iter()
        .filter(|d| matches!(d.node, Decl::TypeDecl(..) | Decl::TypeAlias(..)))
        .filter_map(|d| resolve_decl(env, d, &mut ignored))
        .collect();
    if !types.iter().any(|d| matches!(d.node, CDecl::TypeDecl(..))) {
        return Requests::none();
    }
    let keyed = if prelude::is_library(env.module()) {
        view_as_entries(&mut types, decls)
    } else {
        Default::default()
    };
    expand(&mut types, &mut ignored);
    let requests = requests_of(types, &defaulted(decls), &keyed, env.module(), env.registry());
    env.set_requests(requests.clone());
    requests
}

/// Replace the constructors of each type `T k v` of `types` that `decls` give
/// an `instance Keyed T` by the one constructor `Entries (List (k, v))`, and
/// return the names of these types. The instance of the derived data family for
/// such a type is then a request for the list.
fn view_as_entries(
    types: &mut [Spanned<CDecl>],
    decls: &[Spanned<Decl>],
) -> std::collections::HashSet<String> {
    use crate::ast::{CType, Ref};
    use crate::derived::{ENTRIES, KEYED};
    let is_keyed = |name: &str| {
        decls.iter().any(|d| match &d.node {
            Decl::Instance(i) if i.interface == KEYED => {
                matches!(i.targets.as_slice(), [Type::Named(n, args)] if n == name && args.is_empty())
            }
            _ => false,
        })
    };
    let mut keyed = std::collections::HashSet::new();
    for ty in types {
        let CDecl::TypeDecl(name, params, variants, _, fields) = &mut ty.node else {
            continue;
        };
        if params.len() == 2 && is_keyed(name) {
            let entry = CType::Tuple(params.iter().cloned().map(CType::Var).collect());
            let list = CType::Named(Ref::Builtin("List".to_string()), vec![entry]);
            *variants = vec![(ENTRIES.to_string(), vec![list])];
            *fields = None;
            keyed.insert(name.clone());
        }
    }
    keyed
}

/// The names of the data types that `decls`, the declarations of one module,
/// give a `Default` instance with no context: the type of an
/// `instance Default (T a ..)` whose arguments are type variables, and a
/// type with no parameters that derives `Default`. An instance with a
/// context does not count, and neither does one for a type that `decls` does
/// not declare.
pub fn defaulted(decls: &[Spanned<Decl>]) -> std::collections::HashSet<String> {
    let declared = |name: &str| {
        decls
            .iter()
            .any(|d| matches!(&d.node, Decl::TypeDecl(n, ..) if n == name))
    };
    decls
        .iter()
        .filter_map(|d| match &d.node {
            Decl::TypeDecl(name, params, _, deriving, _)
                if params.is_empty() && deriving.iter().any(|c| c == crate::derived::DEFAULT) =>
            {
                Some(name.clone())
            }
            Decl::Instance(instance)
                if instance.interface == crate::derived::DEFAULT
                    && instance.constraints.is_empty() =>
            {
                match instance.targets.as_slice() {
                    [Type::Named(name, args)]
                        if declared(name) && args.iter().all(|a| matches!(a, Type::Var(_))) =>
                    {
                        Some(name.clone())
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

/// The data types among `types`, resolved declarations of the module `module`
/// with their aliases expanded, that have an instance of the derived data
/// family. `defaults` names the ones that the module gives a `Default`
/// instance with no context (`defaulted`), and `keyed` the ones whose
/// constructor is `Entries` (`view_as_entries`). `registry` says which types of
/// other modules have one.
pub fn requests_of(
    mut types: Vec<Spanned<CDecl>>,
    defaults: &std::collections::HashSet<String>,
    keyed: &std::collections::HashSet<String>,
    module: &[String],
    registry: Option<&dyn ModuleRegistry>,
) -> Arc<crate::derived::Requests> {
    use crate::ast::Ref;
    use crate::derived::{self, DataType, RequestType, Requests, Scope};
    types.retain(|d| matches!(d.node, CDecl::TypeDecl(..)));
    if types.is_empty() {
        return Requests::none();
    }
    let sources: Vec<DataType> = types
        .iter()
        .filter_map(|d| match &d.node {
            CDecl::TypeDecl(name, params, variants, _, fields) => Some(DataType {
                name,
                params,
                variants,
                fields: fields.as_deref(),
                span: d.span,
            }),
            _ => None,
        })
        .collect();
    let no_instance = |name: String, reason: Option<String>| {
        let because = reason.map(|r| format!(": {r}")).unwrap_or_default();
        format!("`{name}` has no {} instance{because}", derived::FAMILY)
    };
    let (eligible, underived, sensitive) = {
        let sensitive = |r: &Ref| match r {
            Ref::Builtin(name) => prelude::prelude()
                .requests
                .get(name)
                .map(RequestType::sensitive_positions)
                .unwrap_or_default(),
            Ref::Imported { module, name } => crate::env::requests_of(registry, module)
                .and_then(|requests| requests.get(name).map(RequestType::sensitive_positions))
                .unwrap_or_default(),
            Ref::TopLevel(_) | Ref::Local(_) | Ref::Unresolved(_) => Vec::new(),
        };
        let foreign = |r: &Ref| match r {
            Ref::Builtin(name) => {
                if prelude::has_derived_instance(name) {
                    Ok(())
                } else {
                    let reason = prelude::prelude().requests.reason(name).map(str::to_string);
                    Err(no_instance(name.clone(), reason))
                }
            }
            Ref::Imported { module, name } => {
                // Whether a type has an instance does not depend on what its
                // module exports: a type reached through an exported alias
                // has one too. What a module exports decides only which
                // constructors of the instance another module can name.
                let requests = crate::env::requests_of(registry, module);
                if requests.as_ref().is_some_and(|r| r.get(name).is_some()) {
                    Ok(())
                } else {
                    let reason = requests.and_then(|r| r.reason(name).map(str::to_string));
                    Err(no_instance(format!("{}.{name}", module.join(".")), reason))
                }
            }
            Ref::TopLevel(name) | Ref::Local(name) | Ref::Unresolved(name) => {
                Err(no_instance(name.clone(), None))
            }
        };
        let scope = Scope {
            own: &|name| Ref::TopLevel(name.to_string()),
            foreign: &foreign,
            tuple: &prelude::has_derived_tuple_instance,
            sensitive: &sensitive,
        };
        let (eligible, underived) = derived::analyse(&sources, &scope);
        let sensitive = derived::sensitive_params(&sources, &eligible, &scope);
        (eligible, underived, sensitive)
    };
    drop(sources);
    let types = types
        .into_iter()
        .zip(eligible.into_iter().zip(sensitive))
        .filter(|(_, (eligible, _))| *eligible)
        .map(|(decl, (_, sensitive))| match decl.node {
            CDecl::TypeDecl(name, params, variants, _, fields) => {
                let default = defaults.contains(&name);
                let keyed = keyed.contains(&name);
                RequestType::new(
                    name, params, variants, fields, decl.span, default, sensitive, keyed,
                )
            }
            _ => unreachable!("only data declarations are kept"),
        })
        .collect();
    Arc::new(Requests::new(module, false, types, underived))
}

fn collect_top_level(env: &mut Env, decls: &[Spanned<Decl>]) {
    for decl in decls {
        match &decl.node {
            Decl::Fn(fndef) => env.declare_top_level_value(&fndef.name),
            Decl::TypeAlias(name, _, _) => env.declare_top_level_type(name),
            Decl::TypeDecl(name, _, variants, _, fields) => {
                env.declare_top_level_type(name);
                for (ctor_name, arg_types) in variants {
                    env.declare_ctor(ctor_name, arg_types.len(), name, fields.clone());
                }
            }
            Decl::DataFamily(name, _) => env.declare_top_level_type(name),
            // The constructors of a data instance belong to this module, even
            // when another module declares the family.
            Decl::DataInstance(instance) => {
                let family = instance.family.rsplit('.').next().unwrap_or(&instance.family);
                for (ctor_name, arg_types) in &instance.variants {
                    env.declare_ctor(
                        ctor_name,
                        arg_types.len(),
                        family,
                        instance.fields.clone(),
                    );
                }
            }
            // An instance declaration introduces no new top-level name of its
            // own -- its methods (`(==)`, ...) are interface methods dispatched
            // later via dictionary passing, never referenced as a plain `Var`.
            Decl::Instance(_) => {}
            // Validated in `knot_syntax::validate` (each names an operator
            // defined here, at most once); consulted when grouping chains.
            Decl::Fixity(fixity) => {
                for op in &fixity.operators {
                    env.declare_fixity(&op.node, fixity.fixity);
                }
            }
            Decl::Primitive(name, _) => env.declare_top_level_value(name),
            Decl::Interface(i) => {
                for (method, _) in &i.methods {
                    env.declare_top_level_value(method);
                }
            }
        }
    }
}

/// `None` for a fixity declaration, which `collect_top_level` already
/// absorbed into the environment.
fn resolve_decl(
    env: &mut Env,
    decl: &Spanned<Decl>,
    errors: &mut Vec<CanonError>,
) -> Option<Spanned<CDecl>> {
    let span = decl.span;
    let node = match &decl.node {
        Decl::Fn(fndef) => CDecl::Fn(resolve_fndef(env, fndef, true, errors)),
        Decl::TypeAlias(name, params, ty) => {
            let mut used = HashSet::new();
            ty::collect_type_vars(ty, &mut used);
            check_unbound_type_vars(&used, params, name, span, errors);
            let cty = ty::resolve_type(env, ty, span, errors);
            CDecl::TypeAlias(name.clone(), params.clone(), cty)
        }
        Decl::TypeDecl(name, params, variants, deriving, fields) => {
            check_duplicate_fields(fields.as_deref(), span, errors);
            let mut used = HashSet::new();
            for (_, arg_types) in variants {
                for t in arg_types {
                    ty::collect_type_vars(t, &mut used);
                }
            }
            check_unbound_type_vars(&used, params, name, span, errors);
            let cvariants = variants
                .iter()
                .map(|(vname, arg_types)| {
                    let ctys = arg_types
                        .iter()
                        .map(|t| ty::resolve_type(env, t, span, errors))
                        .collect();
                    (vname.clone(), ctys)
                })
                .collect();
            // Same validation an instance's own constraint list gets
            // (`ty::resolve_constraint`) -- a typo'd or nonexistent
            // interface name is caught here; whether the *shape* actually
            // supports deriving it is `knot-checker`'s own job.
            for interface in deriving {
                if !prelude::is_builtin_interface(interface) {
                    errors.push(CanonError::new(
                        CanonErrorKind::UnknownInterface(interface.clone()),
                        span,
                    ));
                }
            }
            CDecl::TypeDecl(
                name.clone(),
                params.clone(),
                cvariants,
                deriving.clone(),
                fields.clone(),
            )
        }
        Decl::DataFamily(name, params) => CDecl::DataFamily(name.clone(), params.clone()),
        Decl::DataInstance(instance) => {
            check_duplicate_fields(instance.fields.as_deref(), span, errors);
            let mut bound = HashSet::new();
            for arg in &instance.args {
                ty::collect_type_vars(arg, &mut bound);
            }
            let mut used = HashSet::new();
            for (_, arg_types) in &instance.variants {
                for t in arg_types {
                    ty::collect_type_vars(t, &mut used);
                }
            }
            let bound: Vec<String> = bound.into_iter().collect();
            let decl_name = format!("data instance {}", instance.family);
            check_unbound_type_vars(&used, &bound, &decl_name, span, errors);
            let family = match env.resolve_type(&instance.family) {
                Ok(r) => r,
                Err(kind) => crate::resolve::unresolved_to_ref(
                    kind,
                    &instance.family,
                    crate::resolve::NameKind::Type,
                    span,
                    errors,
                ),
            };
            CDecl::DataInstance(CDataInstance {
                family,
                args: instance
                    .args
                    .iter()
                    .map(|t| ty::resolve_type(env, t, span, errors))
                    .collect(),
                variants: instance
                    .variants
                    .iter()
                    .map(|(vname, arg_types)| {
                        let ctys = arg_types
                            .iter()
                            .map(|t| ty::resolve_type(env, t, span, errors))
                            .collect();
                        (vname.clone(), ctys)
                    })
                    .collect(),
                fields: instance.fields.clone(),
            })
        }
        Decl::Instance(inst) => CDecl::Instance(resolve_instance(env, inst, span, errors)),
        Decl::Fixity(_) => return None,
        Decl::Primitive(name, sig) => CDecl::Primitive(
            name.clone(),
            Spanned::new(
                sig.span,
                ty::resolve_signature(env, &sig.node, sig.span, errors),
            ),
        ),
        Decl::Interface(i) => CDecl::Interface(resolve_interface(env, i, span, errors)),
    };
    Some(Spanned::new(span, node))
}

/// Reports each field name a record declaration lists more than once.
/// Reports each constructor that a module declares more than once, at the
/// later declaration. A `data` declaration and a data instance share the one
/// namespace of constructors.
fn check_duplicate_constructors(decls: &[Spanned<Decl>], errors: &mut Vec<CanonError>) {
    let mut seen: HashMap<&str, String> = HashMap::new();
    for decl in decls {
        let (described, variants) = match &decl.node {
            Decl::TypeDecl(name, _, variants, _, _) => (format!("data {name}"), variants),
            Decl::DataInstance(instance) => {
                let head: Vec<_> = instance.args.iter().map(type_atom_text).collect();
                let described = format!("data instance {} {}", instance.family, head.join(" "));
                (described, &instance.variants)
            }
            _ => continue,
        };
        for (ctor, _) in variants {
            match seen.get(ctor.as_str()) {
                Some(first) => errors.push(CanonError::new(
                    CanonErrorKind::DuplicateConstructor {
                        name: ctor.clone(),
                        first: first.clone(),
                        second: described.clone(),
                    },
                    decl.span,
                )),
                None => {
                    seen.insert(ctor, described.clone());
                }
            }
        }
    }
}

/// A type as an argument in source text: `Int`, `a`, `(Maybe a)`, `(a, b)`.
fn type_atom_text(ty: &Type) -> String {
    fn text(ty: &Type, atom: bool) -> String {
        let wrap = |s: String| if atom { format!("({s})") } else { s };
        match ty {
            Type::Var(v) => v.clone(),
            Type::Unit => "()".to_string(),
            Type::Named(n, args) | Type::VarApp(n, args) if args.is_empty() => n.clone(),
            Type::Named(n, args) | Type::VarApp(n, args) => {
                let args: Vec<_> = args.iter().map(|a| text(a, true)).collect();
                wrap(format!("{n} {}", args.join(" ")))
            }
            Type::Tuple(ts) => {
                let ts: Vec<_> = ts.iter().map(|t| text(t, false)).collect();
                format!("({})", ts.join(", "))
            }
            Type::Fn(a, b) => wrap(format!("{} -> {}", text(a, true), text(b, false))),
        }
    }
    text(ty, true)
}

fn check_duplicate_fields(fields: Option<&[String]>, span: Span, errors: &mut Vec<CanonError>) {
    let mut seen = HashSet::new();
    for field in fields.into_iter().flatten() {
        if !seen.insert(field) {
            errors.push(CanonError::new(
                CanonErrorKind::DuplicateField(field.clone()),
                span,
            ));
        }
    }
}

fn check_unbound_type_vars(
    used: &HashSet<String>,
    params: &[String],
    decl_name: &str,
    span: Span,
    errors: &mut Vec<CanonError>,
) {
    let declared: HashSet<&String> = params.iter().collect();
    let mut unbound: Vec<&String> = used.iter().filter(|v| !declared.contains(v)).collect();
    unbound.sort();
    for var in unbound {
        errors.push(CanonError::new(
            CanonErrorKind::UnboundTypeVariable {
                name: var.clone(),
                decl: decl_name.to_string(),
            },
            span,
        ));
    }
}

/// Annotations are resolved *before* the function's own parameter scope opens:
/// they're metadata about the binding, evaluated at graph-construction time
/// (spec §13) in the enclosing scope, not inside the function body's scope —
/// an unravel function given as an annotation value manages its own scope via
/// the ordinary `Lambda` case instead.
///
/// `scoped` is true for a definition whose `forall` brings its variables into
/// scope in the body. It is false for a method in an instance: the checker
/// does not read the signature there.
fn resolve_fndef(
    env: &mut Env,
    fndef: &FnDef,
    scoped: bool,
    errors: &mut Vec<CanonError>,
) -> CFnDef {
    let signature = fndef.signature.as_ref().map(|sig| {
        Spanned::new(
            sig.span,
            ty::resolve_signature(env, &sig.node, sig.span, errors),
        )
    });
    let annotations = fndef
        .annotations
        .iter()
        .map(|a| CAnnotation {
            key: a.key.clone(),
            value: resolve_expr(env, &a.value, errors),
        })
        .collect();
    let binders = fndef
        .signature
        .as_ref()
        .filter(|_| scoped)
        .and_then(|sig| sig.node.forall.clone())
        .unwrap_or_default();
    let (params, body) = env.with_type_vars(binders, |env| {
        env.push_scope();
        let params = resolve_pattern_group(env, &fndef.params, errors);
        let body = resolve_expr(env, &fndef.body, errors);
        env.pop_scope();
        (params, body)
    });
    CFnDef {
        name: fndef.name.clone(),
        signature,
        params,
        body,
        annotations,
    }
}

fn resolve_interface(
    env: &mut Env,
    i: &InterfaceDecl,
    span: Span,
    errors: &mut Vec<CanonError>,
) -> CInterfaceDecl {
    let (methods, defaults) = env.with_type_vars(i.vars.iter().cloned(), |env| {
        let methods = i
            .methods
            .iter()
            .map(|(m, sig)| {
                let csig = ty::resolve_signature(env, &sig.node, sig.span, errors);
                (m.clone(), Spanned::new(sig.span, csig))
            })
            .collect();
        let defaults = i
            .defaults
            .iter()
            .map(|f| resolve_fndef(env, f, false, errors))
            .collect();
        (methods, defaults)
    });
    CInterfaceDecl {
        name: i.name.clone(),
        vars: i.vars.clone(),
        superclasses: i
            .superclasses
            .iter()
            .map(|c| ty::resolve_constraint(c, span, errors))
            .collect(),
        methods,
        defaults,
    }
}

fn resolve_instance(
    env: &mut Env,
    inst: &InstanceDecl,
    span: Span,
    errors: &mut Vec<CanonError>,
) -> CInstanceDecl {
    if !prelude::is_builtin_interface(&inst.interface) {
        errors.push(CanonError::new(
            CanonErrorKind::UnknownInterface(inst.interface.clone()),
            span,
        ));
    }
    let constraints = inst
        .constraints
        .iter()
        .map(|c| ty::resolve_instance_constraint(env, c, span, errors))
        .collect();
    let targets = inst
        .targets
        .iter()
        .map(|t| ty::resolve_type(env, t, span, errors))
        .collect();
    let mut head_vars = Vec::new();
    inst.targets.iter().for_each(|t| t.collect_vars(&mut head_vars));
    let methods = env.with_type_vars(head_vars, |env| {
        inst.methods
            .iter()
            .map(|m| resolve_fndef(env, m, false, errors))
            .collect()
    });
    CInstanceDecl {
        interface: inst.interface.clone(),
        constraints,
        targets,
        methods,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use knot_syntax::ast::decl::Exports;

    fn parse(src: &str) -> Vec<Spanned<Decl>> {
        let mut state = knot_syntax::ParseState::new(src);
        let decls = state.parse_decls().unwrap();
        assert!(state.is_eof());
        decls
    }

    #[test]
    fn self_contained_module_resolves_cleanly() {
        let src = "\
data Shape
  = Circle Float
  | Rectangle Float Float

area :: Shape -> Float
area shape =
  case shape of
    Circle r      -> 3.14159 * r * r
    Rectangle w h -> w * h
";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn top_level_bindings_are_mutually_recursive_regardless_of_order() {
        let src = "\
isOdd n = if n == 0 then False else isEven (n - 1)
isEven n = if n == 0 then True else isOdd (n - 1)
";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn ctor_usable_before_its_type_decl_in_source_order() {
        let src = "\
originShape = Circle 1.0

data Shape = Circle Float
";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn unbound_type_variable_in_adt_is_an_error() {
        let src = "data Option a\n  = Some b\n  | None\n";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            errors[0].kind,
            CanonErrorKind::UnboundTypeVariable { .. }
        ));
    }

    #[test]
    fn a_deriving_clauses_interface_names_pass_through_to_the_cdecl() {
        let src = "data Shape\n  = Circle Float\n  deriving (Eq, Show)\n";
        let decls = parse(src);
        let (cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
        let CDecl::TypeDecl(_, _, _, deriving, _) = &cdecls[0].node else {
            panic!("expected TypeDecl")
        };
        assert_eq!(deriving, &vec!["Eq".to_string(), "Show".to_string()]);
    }

    #[test]
    fn an_unknown_interface_in_a_deriving_clause_is_an_error() {
        let src = "data Shape\n  = Circle Float\n  deriving Frobnicable\n";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.iter().any(
            |e| matches!(&e.kind, CanonErrorKind::UnknownInterface(name) if name == "Frobnicable")
        ));
    }

    #[test]
    fn unbound_type_variable_in_alias_is_an_error() {
        let src = "type Box a = (a, b)\n";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            errors[0].kind,
            CanonErrorKind::UnboundTypeVariable { .. }
        ));
    }

    #[test]
    fn instance_declaration_resolves_and_checks_interface_name() {
        let src = "\
data Shape = Circle Float

instance Eq Shape where
  (==) a b =
    case (a, b) of
      (Circle r1, Circle r2) -> r1 == r2
";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn instance_with_unknown_interface_is_an_error() {
        let src = "\
data Shape = Circle Float

instance Frobnicable Shape where
  frob a = a
";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors
            .iter()
            .any(|e| matches!(e.kind, CanonErrorKind::UnknownInterface(_))));
    }

    #[test]
    fn constrained_signature_with_unknown_interface_is_an_error() {
        let src = "myMax :: Frobnicable a => a -> a -> a\nmyMax x y = x\n";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors
            .iter()
            .any(|e| matches!(e.kind, CanonErrorKind::UnknownInterface(_))));
    }

    #[test]
    fn annotation_value_can_reference_a_sibling_top_level_binding() {
        let src = "\
#{ unravel = myCustomUnraveler }
myFunc :: Int -> Int
myFunc x = x + 1

myCustomUnraveler = 0
";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn qualified_reference_is_trusted_at_face_value_with_no_import_list() {
        // parse_decls (bare snippets) has no import list at all, matching the
        // existing syntax corpus's non-`modules/` fixtures -- Map.fromList must
        // still resolve even though nothing "imported" Map here.
        let src = "scores = Map.fromList [(\"a\", 1)]\n";
        let decls = parse(src);
        let (_cdecls, errors) = resolve_decls(&decls);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn full_module_checks_qualifier_against_real_imports() {
        let src = "\
module Example where

import qualified List

double xs = List.map (\\x -> x * 2) xs
";
        let module = knot_syntax::parse(src).unwrap();
        let (_cmodule, errors) = resolve_module(&module, None);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn full_module_rejects_an_unknown_qualifier() {
        let src = "\
module Example where

import qualified List

double xs = Sting.reverse xs
";
        let module = knot_syntax::parse(src).unwrap();
        let (_cmodule, errors) = resolve_module(&module, None);
        assert!(errors
            .iter()
            .any(|e| matches!(e.kind, CanonErrorKind::UnknownQualifier(_))));
    }

    #[test]
    fn full_module_resolves_unqualified_imported_name() {
        let src = "\
module Example where

import String (strip, length)

tidy s = strip s
";
        let module = knot_syntax::parse(src).unwrap();
        let (cmodule, errors) = resolve_module(&module, None);
        assert!(errors.is_empty(), "{errors:?}");
        let CDecl::Fn(f) = &cmodule.decls[0].node else {
            panic!("expected tidy")
        };
        let crate::ast::CExpr::App(head, _) = &f.body.node else {
            panic!("expected an application, got {:?}", f.body.node)
        };
        assert_eq!(
            head.node,
            crate::ast::CExpr::Var(crate::ast::Ref::Imported {
                module: vec!["String".to_string()],
                name: "strip".to_string()
            })
        );
    }

    #[test]
    fn a_name_from_an_import_and_the_prelude_is_ambiguous_where_it_is_used() {
        let errors = |imports: &str| {
            let src = format!("module Example where\n{imports}\n\nsize s = length s\n");
            let module = knot_syntax::parse(&src).unwrap();
            let errors = resolve_module(&module, None).1;
            errors.into_iter().map(|e| e.kind).collect::<Vec<_>>()
        };
        assert_eq!(
            errors("import String (length)"),
            [CanonErrorKind::AmbiguousImport {
                name: "length".to_string(),
                modules: vec![vec!["String".to_string()], vec!["Prelude".to_string()]],
            }]
        );
        assert_eq!(errors("import String hiding (length)"), []);
        assert_eq!(errors("import qualified String"), []);
        assert_eq!(errors("import Prelude hiding (length)\nimport String"), []);
    }

    #[test]
    fn map_is_imported_like_haskells_data_map() {
        use crate::ast::{CType, Ref};
        let src = "\
module Example where

import Map (Map)
import qualified Map

ages :: Map String Int
ages = Map.empty
";
        let module = knot_syntax::parse(src).unwrap();
        let (cmodule, errors) = resolve_module(&module, None);
        assert!(errors.is_empty(), "{errors:?}");
        let CDecl::Fn(f) = &cmodule.decls[0].node else {
            panic!("expected ages")
        };
        let CType::Named(r, _) = &f.signature.as_ref().unwrap().node.ty else {
            panic!("expected a named type")
        };
        assert_eq!(
            r,
            &Ref::Imported {
                module: vec!["Map".to_string()],
                name: "Map".to_string()
            }
        );
        // Without the import, `Map.empty` has no qualifier to resolve against.
        let module = knot_syntax::parse("module Example where\n\nx = Map.empty\n").unwrap();
        assert!(!resolve_module(&module, None).1.is_empty());
    }

    #[test]
    fn an_import_of_an_unknown_module_provides_otherwise_unbound_names() {
        let src = "\
module Example where

import Geometry
import Drawing (circle)

picture s = circle (scale (length s))
";
        let module = knot_syntax::parse(src).unwrap();
        let (_cmodule, errors) = resolve_module(&module, None);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn module_name_and_exports_survive_unchanged() {
        let src = "module Geometry where\n\ndata Point = Point { x :: Float, y :: Float }\n";
        let module = knot_syntax::parse(src).unwrap();
        let (cmodule, errors) = resolve_module(&module, None);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cmodule.name, vec!["Geometry".to_string()]);
        assert_eq!(cmodule.exports, Exports::All);
    }
}
