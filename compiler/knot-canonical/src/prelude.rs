//! The built-in environment, read from the library modules in `lib/`:
//! `Prelude.knot` (in scope everywhere, unqualified), and `Map.knot` and
//! `String.knot` (used qualified, `Map.lookup` and `String.length`, as Haskell
//! uses `Data.Map` and `Data.Text`). They are ordinary
//! Knot source, parsed with `knot_syntax::parse_library`, and are the
//! specification of every builtin type, constructor, interface (methods,
//! superclasses, defaults), instance, value, and fixity.
//!
//! This crate only needs the *names* (to resolve references); `knot-checker`
//! reads the same signatures for their types, and type-checks the modules'
//! bodies (`knot_checker::check::check_library`).
//!
//! The files are compiled into the binary and parsed once, lazily. A
//! malformed library is a bug in this crate and panics (covered by this
//! module's tests).

use std::sync::OnceLock;

use knot_syntax::ast::decl::{Decl, ExposedItem, Exports, Fixity, Module};
use knot_syntax::ast::ty::{Constraint, Type, TypeSignature};

use crate::ast::{CType, Ref};
use crate::derived;
use crate::env::ModuleInterface;

/// Each library module's name and source.
pub const LIBRARY: &[(&str, &str)] = &[
    ("Prelude", include_str!("../lib/Prelude.knot")),
    ("Map", include_str!("../lib/Map.knot")),
    ("String", include_str!("../lib/String.knot")),
];

#[derive(Debug, Clone)]
pub struct BuiltinType {
    /// Empty for a Prelude type; `["Map"]` for `Map.Map`.
    pub module: Vec<String>,
    pub name: String,
    pub params: Vec<String>,
    /// True for a data family, whose constructors come from data instances.
    pub family: bool,
}

#[derive(Debug, Clone)]
pub struct BuiltinCtor {
    pub name: String,
    /// The constructor's type, or the data family of its data instance.
    pub type_name: String,
    /// The index, in the Prelude, of the declaration that makes the
    /// constructor. Two constructors are alternatives of one another exactly
    /// when they share it.
    pub decl: usize,
    pub arity: usize,
    pub sig: TypeSignature,
    /// Field names of a record's constructor, in declaration order.
    pub fields: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct BuiltinInterface {
    pub name: String,
    /// The interface's own type variables (`a` in `Eq a`, `s t` in `Constriction s t`).
    pub vars: Vec<String>,
    pub superclasses: Vec<String>,
    pub methods: Vec<(String, TypeSignature)>,
    /// The methods that have a default body, so an instance may omit them.
    pub defaults: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BuiltinInstance {
    pub interface: String,
    pub context: Vec<Constraint>,
    /// A type whose head is a builtin type's name, qualified (`Map.Map`)
    /// for a type from a qualified module — see `builtin_type_ref`.
    pub targets: Vec<Type>,
}

#[derive(Debug, Clone)]
pub struct BuiltinValue {
    /// Empty for an unqualified prelude value; `["Map"]` for `Map.lookup`.
    pub module: Vec<String>,
    pub name: String,
    pub sig: TypeSignature,
}

#[derive(Debug, Clone)]
pub struct Prelude {
    pub types: Vec<BuiltinType>,
    pub ctors: Vec<BuiltinCtor>,
    /// The family and the head of each data instance. Their constructors are
    /// in `ctors`.
    pub family_instances: Vec<(String, Vec<Type>)>,
    pub interfaces: Vec<BuiltinInterface>,
    pub instances: Vec<BuiltinInstance>,
    pub values: Vec<BuiltinValue>,
    /// Operator (or backticked function) name -> its declared fixity.
    pub fixities: Vec<(String, Fixity)>,
    /// The data types of the Prelude that have an instance of the derived
    /// data family which the compiler generates (`crate::derived`), and the
    /// reason for each one that has none. The instances that the Prelude's
    /// source declares for built-in types are in `ctors`, `family_instances`
    /// and `instances`.
    pub requests: std::sync::Arc<derived::Requests>,
}

impl Default for Prelude {
    fn default() -> Self {
        Prelude {
            types: Vec::new(),
            ctors: Vec::new(),
            family_instances: Vec::new(),
            interfaces: Vec::new(),
            instances: Vec::new(),
            values: Vec::new(),
            fixities: Vec::new(),
            requests: derived::Requests::none(),
        }
    }
}

impl Prelude {
    /// The library that `modules` make, each a name and its parsed source.
    /// The error names the module that the library cannot hold.
    pub fn from_modules<'a>(
        modules: impl IntoIterator<Item = (&'a str, &'a Module)>,
    ) -> Result<Self, String> {
        let mut prelude = Prelude::default();
        for (name, module) in modules {
            add_module(&mut prelude, name, module).map_err(|e| format!("{name}.knot: {e}"))?;
        }
        Ok(prelude)
    }

    pub fn interface(&self, name: &str) -> Option<&BuiltinInterface> {
        self.interfaces.iter().find(|i| i.name == name)
    }

    /// The interface that declares `method`, if it is a method at all.
    pub fn method_owner(&self, method: &str) -> Option<&BuiltinInterface> {
        self.interfaces
            .iter()
            .find(|i| i.methods.iter().any(|(m, _)| m == method))
    }
}

pub fn prelude() -> &'static Prelude {
    static PRELUDE: OnceLock<Prelude> = OnceLock::new();
    PRELUDE.get_or_init(|| {
        // The bundled library is part of the compiler: a library that does
        // not load is a defect of this build, which no source position in a
        // user's program describes.
        Prelude::from_modules(library_modules().iter().map(|(name, module)| (*name, module)))
            .unwrap_or_else(|e| panic!("the bundled library does not load: {e}"))
    })
}

/// Every library module, parsed.
pub fn library_modules() -> &'static [(&'static str, Module)] {
    static MODULES: OnceLock<Vec<(&'static str, Module)>> = OnceLock::new();
    MODULES.get_or_init(|| {
        LIBRARY
            .iter()
            .map(|(name, source)| {
                let mut module = knot_syntax::parse_library(source)
                    .unwrap_or_else(|e| panic!("{name}.knot: {}", e.render(source)));
                qualify_family_constructors(&mut module);
                (*name, module)
            })
            .collect()
    })
}

/// Renames each constructor that a library module's source declares for the
/// derived data family to its name under the family's qualifier: `Int`
/// becomes `Sensitivity.Int` (`crate::derived`). A constructor of the instance
/// for a tuple takes the tuple's size as well: `Any` of the instance for
/// `(a, b)` becomes `Sensitivity.Tuple2.Any`. `Opaque` of the instances for
/// functions and for `IO` becomes `Sensitivity.Function.Opaque` and
/// `Sensitivity.IO.Opaque`. No unqualified name then reaches the constructor.
pub fn qualify_family_constructors(module: &mut Module) {
    for decl in &mut module.decls {
        if let Decl::DataInstance(instance) = &mut decl.node {
            if instance.family == derived::FAMILY {
                for (ctor, _) in &mut instance.variants {
                    *ctor = match instance.args.as_slice() {
                        [Type::Tuple(parts)] => derived::tuple_name(parts.len(), ctor),
                        [Type::Fn(..)] => derived::builtin_name(&format!("Function.{ctor}")),
                        [Type::Named(name, _)] if name == "IO" => {
                            derived::builtin_name(&format!("IO.{ctor}"))
                        }
                        _ => derived::builtin_name(ctor),
                    };
                }
            }
        }
    }
}

/// The canonical form of a type that the Prelude's source writes: every type
/// name there is a Prelude type.
fn prelude_type(ty: &Type) -> CType {
    match ty {
        Type::Named(name, args) if name == "Unit" && args.is_empty() => CType::Unit,
        Type::Named(name, args) => CType::Named(
            Ref::Builtin(name.clone()),
            args.iter().map(prelude_type).collect(),
        ),
        Type::Var(v) => CType::Var(v.clone()),
        Type::VarApp(v, args) => CType::VarApp(v.clone(), args.iter().map(prelude_type).collect()),
        Type::Fn(a, b) => CType::Fn(Box::new(prelude_type(a)), Box::new(prelude_type(b))),
        Type::Tuple(elems) => CType::Tuple(elems.iter().map(prelude_type).collect()),
        Type::Unit => CType::Unit,
    }
}

/// Finds the data types of the Prelude `module` that have an instance of the
/// derived data family which the compiler generates, and sets
/// `prelude.requests`. A Prelude that does not declare the family has none.
fn derive_instances(prelude: &mut Prelude, module: &Module) {
    let declares_family = module
        .decls
        .iter()
        .any(|d| matches!(&d.node, Decl::DataFamily(name, _) if name == derived::FAMILY));
    if !declares_family {
        return;
    }
    // The heads of the instances that the source declares.
    let written: Vec<Type> = prelude
        .family_instances
        .iter()
        .filter(|(family, _)| family == derived::FAMILY)
        .filter_map(|(_, head)| head.first().cloned())
        .collect();
    let canonical: Vec<(usize, Vec<(String, Vec<CType>)>)> = module
        .decls
        .iter()
        .enumerate()
        .filter_map(|(index, d)| match &d.node {
            Decl::TypeDecl(_, _, variants, _, _) => Some((
                index,
                variants
                    .iter()
                    .map(|(ctor, fields)| (ctor.clone(), fields.iter().map(prelude_type).collect()))
                    .collect(),
            )),
            _ => None,
        })
        .collect();
    let types: Vec<derived::DataType> = canonical
        .iter()
        .map(|(index, variants)| {
            let decl = &module.decls[*index];
            let Decl::TypeDecl(name, params, _, _, fields) = &decl.node else {
                unreachable!("collected from type declarations")
            };
            derived::DataType {
                name,
                params,
                variants,
                fields: fields.as_deref(),
                span: decl.span,
            }
        })
        .collect();
    let scope = derived::Scope {
        own: &|name| Ref::Builtin(name.to_string()),
        foreign: &|r| {
            let Ref::Builtin(name) = r else {
                return Err(format!("`{r:?}` is not a Prelude type"));
            };
            if written.iter().any(|head| matches!(head, Type::Named(n, _) if n == name)) {
                Ok(())
            } else {
                Err(format!("`{name}` has no {} instance", derived::FAMILY))
            }
        },
        tuple: &|arity| {
            written.iter().any(|head| match head {
                Type::Tuple(elems) => elems.len() == arity,
                Type::Unit => arity == 0,
                Type::Named(n, args) => arity == 0 && n == "Unit" && args.is_empty(),
                _ => false,
            })
        },
        // The source declares the instance of every type that this
        // analysis does not generate one for.
        sensitive: &|_| Vec::new(),
    };
    let (eligible, underived) = derived::analyse(&types, &scope);
    let sensitive = derived::sensitive_params(&types, &eligible, &scope);
    let defaults = crate::resolve::decl::defaulted(&module.decls);
    let types = types
        .iter()
        .zip(eligible.into_iter().zip(sensitive))
        .filter(|(_, (eligible, _))| *eligible)
        .map(|(ty, (_, sensitive))| {
            derived::RequestType::new(
                ty.name.to_string(),
                ty.params.to_vec(),
                ty.variants.to_vec(),
                ty.fields.map(<[String]>::to_vec),
                ty.span,
                defaults.contains(ty.name),
                sensitive,
                false,
            )
        })
        .collect();
    let module_name = ["Prelude".to_string()];
    prelude.requests =
        std::sync::Arc::new(derived::Requests::new(&module_name, true, types, underived));
}

/// True if `module` is a module of the library.
pub fn is_library(module: &[String]) -> bool {
    matches!(module, [name] if LIBRARY.iter().any(|(library, _)| library == name))
}

/// The data types of the library module `module` that have an instance of the
/// derived data family, for a module of the library other than the Prelude.
/// `None` for the Prelude, whose types are `Ref::Builtin`
/// (`Prelude::requests`), and for a module outside the library.
pub fn library_requests(module: &[String]) -> Option<&'static std::sync::Arc<derived::Requests>> {
    static REQUESTS: OnceLock<Vec<(&'static str, std::sync::Arc<derived::Requests>)>> =
        OnceLock::new();
    let [name] = module else { return None };
    if name == "Prelude" || !LIBRARY.iter().any(|(library, _)| library == name) {
        return None;
    }
    let requests = REQUESTS.get_or_init(|| {
        let modules = LIBRARY.iter().filter(|(library, _)| *library != "Prelude");
        modules
            .map(|(library, _)| {
                let module = crate::canonicalize_library(library)
                    .unwrap_or_else(|errors| panic!("{library}.knot: {errors:?}"));
                (*library, module.requests)
            })
            .collect()
    });
    requests.iter().find(|(library, _)| library == name).map(|(_, requests)| requests)
}

/// How a builtin type's name (as `BuiltinInstance::target` and signatures
/// spell it) becomes a reference: `Map.Map` is imported from `Map`,
/// anything unqualified is a Prelude builtin.
pub fn builtin_type_ref(name: &str) -> Ref {
    match name.rsplit_once('.') {
        Some((module, name)) => Ref::Imported {
            module: module.split('.').map(str::to_string).collect(),
            name: name.to_string(),
        },
        None => Ref::Builtin(name.to_string()),
    }
}

fn exposes(exports: &Exports, name: &str, with_ctors: bool) -> bool {
    match exports {
        Exports::All => true,
        Exports::Some(items) => items.iter().any(|item| match item {
            ExposedItem::Value(n) | ExposedItem::TypeOnly(n) => n == name && !with_ctors,
            ExposedItem::TypeWithVariants(n) => n == name,
            ExposedItem::TypeWithItems(n, items) => n == name && (!with_ctors || !items.is_empty()),
        }),
    }
}

/// Renames the module's own types to their qualified spelling (`Map` ->
/// `Map.Map`) inside a qualified module's signatures.
fn qualify(ty: &Type, module: &str, own: &[String]) -> Type {
    let q = |t: &Type| qualify(t, module, own);
    match ty {
        Type::Named(name, args) => {
            let name = if own.contains(name) {
                format!("{module}.{name}")
            } else {
                name.clone()
            };
            Type::Named(name, args.iter().map(q).collect())
        }
        Type::VarApp(v, args) => Type::VarApp(v.clone(), args.iter().map(q).collect()),
        Type::Fn(a, b) => Type::Fn(Box::new(q(a)), Box::new(q(b))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(q).collect()),
        Type::Var(_) | Type::Unit => ty.clone(),
    }
}

fn add_module(prelude: &mut Prelude, name: &str, module: &Module) -> Result<(), String> {
    let home: Vec<String> = if name == "Prelude" {
        Vec::new()
    } else {
        vec![name.to_string()]
    };
    let own_types: Vec<String> = module
        .decls
        .iter()
        .filter_map(|d| match &d.node {
            Decl::TypeDecl(n, ..) | Decl::TypeAlias(n, ..) | Decl::DataFamily(n, _) => {
                Some(n.clone())
            }
            _ => None,
        })
        .collect();
    let fix = |ty: &Type| {
        if home.is_empty() {
            ty.clone()
        } else {
            qualify(ty, name, &own_types)
        }
    };
    let fix_sig = |sig: &TypeSignature| TypeSignature {
        forall: sig.forall.clone(),
        constraints: sig.constraints.clone(),
        ty: fix(&sig.ty),
    };
    let exposed = |n: &str, with_ctors: bool| exposes(&module.exports, n, with_ctors);

    for (index, decl) in module.decls.iter().enumerate() {
        match &decl.node {
            Decl::DataFamily(family, params) => {
                if exposed(family, false) || exposed(family, true) {
                    prelude.types.push(BuiltinType {
                        module: home.clone(),
                        name: family.clone(),
                        params: params.clone(),
                        family: true,
                    });
                }
            }
            Decl::DataInstance(instance) => {
                // Only the Prelude's constructors are builtin names, so only
                // the Prelude can hold a data instance.
                if !home.is_empty() {
                    return Err(format!(
                        "data instance `{}`: a bundled library module other than the \
                         Prelude cannot declare a data instance; declare it in the Prelude",
                        instance.family
                    ));
                }
                let result = Type::Named(instance.family.clone(), instance.args.clone());
                prelude
                    .family_instances
                    .push((instance.family.clone(), instance.args.clone()));
                for (ctor, fields) in &instance.variants {
                    let ty = fields.iter().rev().fold(result.clone(), |acc, f| {
                        Type::Fn(Box::new(f.clone()), Box::new(acc))
                    });
                    prelude.ctors.push(BuiltinCtor {
                        name: ctor.clone(),
                        type_name: instance.family.clone(),
                        decl: index,
                        arity: fields.len(),
                        sig: TypeSignature {
                            forall: None,
                            constraints: Vec::new(),
                            ty,
                        },
                        fields: instance.fields.clone(),
                    });
                }
            }
            Decl::TypeDecl(type_name, params, variants, deriving, record) => {
                let result = fix(&Type::Named(
                    type_name.clone(),
                    params.iter().map(|p| Type::Var(p.clone())).collect(),
                ));
                if exposed(type_name, false) || exposed(type_name, true) {
                    prelude.types.push(BuiltinType {
                        module: home.clone(),
                        name: type_name.clone(),
                        params: params.clone(),
                        family: false,
                    });
                }
                if home.is_empty() && exposed(type_name, true) {
                    for (ctor, fields) in variants {
                        let ty = fields.iter().rev().fold(result.clone(), |acc, f| {
                            Type::Fn(Box::new(f.clone()), Box::new(acc))
                        });
                        prelude.ctors.push(BuiltinCtor {
                            name: ctor.clone(),
                            type_name: type_name.clone(),
                            decl: index,
                            arity: fields.len(),
                            sig: TypeSignature {
                                forall: None,
                                constraints: Vec::new(),
                                ty,
                            },
                            fields: record.clone(),
                        });
                    }
                }
                // A derived instance needs the interface on every parameter,
                // which is exactly right for the library's own ADTs.
                for interface in deriving {
                    prelude.instances.push(BuiltinInstance {
                        interface: interface.clone(),
                        context: params
                            .iter()
                            .map(|p| Constraint::on_vars(interface, std::slice::from_ref(p)))
                            .collect(),
                        targets: vec![result.clone()],
                    });
                }
            }
            Decl::TypeAlias(alias, ..) => {
                return Err(format!(
                    "type alias `{alias}` isn't supported in a library module"
                ))
            }
            Decl::Interface(i) => {
                if !home.is_empty() {
                    return Err(format!(
                        "class `{}` must be declared in the Prelude",
                        i.name
                    ));
                }
                prelude.interfaces.push(BuiltinInterface {
                    name: i.name.clone(),
                    vars: i.vars.clone(),
                    superclasses: i.superclasses.iter().map(|c| c.interface.clone()).collect(),
                    methods: i
                        .methods
                        .iter()
                        .map(|(m, sig)| (m.clone(), sig.node.clone()))
                        .collect(),
                    defaults: i.defaults.iter().map(|f| f.name.clone()).collect(),
                });
            }
            Decl::Instance(inst) => prelude.instances.push(BuiltinInstance {
                interface: inst.interface.clone(),
                context: inst.constraints.clone(),
                targets: inst.targets.iter().map(fix).collect(),
            }),
            Decl::Fn(f) => {
                let sig = f
                    .signature
                    .as_ref()
                    .ok_or_else(|| format!("`{}` needs a type signature", f.name))?;
                if exposed(&f.name, false) {
                    prelude.values.push(BuiltinValue {
                        module: home.clone(),
                        name: f.name.clone(),
                        sig: fix_sig(&sig.node),
                    });
                }
            }
            Decl::Primitive(value, sig) => {
                if exposed(value, false) {
                    prelude.values.push(BuiltinValue {
                        module: home.clone(),
                        name: value.clone(),
                        sig: fix_sig(&sig.node),
                    });
                }
            }
            Decl::Fixity(f) => {
                for op in &f.operators {
                    prelude.fixities.push((op.node.clone(), f.fixity));
                }
            }
        }
    }
    if home.is_empty() {
        derive_instances(prelude, module);
    }
    Ok(())
}

/// What a library module exports, or `None` if `module` isn't one. The table
/// is built once, from the library that `prelude` built.
pub fn library_exports(module: &[String]) -> Option<&'static ModuleInterface> {
    static EXPORTS: OnceLock<Vec<ModuleInterface>> = OnceLock::new();
    let index = LIBRARY.iter().position(|(name, _)| module == [*name])?;
    let exports = EXPORTS.get_or_init(|| {
        let p = prelude();
        LIBRARY
            .iter()
            .map(|(name, _)| {
                let is_prelude = *name == "Prelude";
                let home: &[&str] = if is_prelude { &[] } else { &[*name] };
                let mut exports = ModuleInterface {
                    values: p
                        .values
                        .iter()
                        .filter(|v| v.module == home)
                        .map(|v| v.name.clone())
                        .collect(),
                    types: p
                        .types
                        .iter()
                        .filter(|t| t.module == home)
                        .map(|t| t.name.clone())
                        .collect(),
                    ..ModuleInterface::default()
                };
                // A family has no constructors of its own, and `F(..)` still
                // names it.
                for family in p.types.iter().filter(|t| t.module == home && t.family) {
                    exports.constructors.entry(family.name.clone()).or_default();
                }
                if is_prelude {
                    for interface in &p.interfaces {
                        let methods = interface.methods.iter().map(|(m, _)| m.clone());
                        exports.values.extend(methods);
                    }
                    for ctor in &p.ctors {
                        exports
                            .constructors
                            .entry(ctor.type_name.clone())
                            .or_default()
                            .push(ctor.name.clone());
                        // The record instances of one data family share its
                        // name, so their fields add up.
                        if let Some(fields) = &ctor.fields {
                            let known = exports.fields.entry(ctor.type_name.clone()).or_default();
                            for field in fields {
                                if !known.contains(field) {
                                    known.push(field.clone());
                                }
                            }
                        }
                    }
                }
                exports
            })
            .collect()
    });
    Some(&exports[index])
}

pub fn is_builtin_type(name: &str) -> bool {
    prelude()
        .types
        .iter()
        .any(|t| t.module.is_empty() && t.name == name)
}

/// Whether the Prelude type `name` has an instance of the derived data
/// family (`crate::derived`), declared in the Prelude's source or generated.
pub fn has_derived_instance(name: &str) -> bool {
    derived_heads().any(|head| matches!(head, Type::Named(n, _) if n == name))
        || prelude().requests.get(name).is_some()
}

/// Whether tuples of `arity` elements have an instance of the derived data
/// family. Zero asks about `()`.
pub fn has_derived_tuple_instance(arity: usize) -> bool {
    derived_heads().any(|head| match head {
        Type::Tuple(elems) => elems.len() == arity,
        Type::Unit => arity == 0,
        _ => false,
    })
}

/// The head of each instance of the derived data family that the Prelude's
/// source declares.
fn derived_heads() -> impl Iterator<Item = &'static Type> + Clone {
    prelude()
        .family_instances
        .iter()
        .filter(|(family, _)| family == derived::FAMILY)
        .filter_map(|(_, head)| head.first())
}

pub fn is_builtin_interface(name: &str) -> bool {
    prelude().interface(name).is_some()
}

/// An unqualified builtin value or interface method, operators included —
/// what a bare reference (`map`, `+`) can resolve to.
pub fn is_builtin_value(name: &str) -> bool {
    let p = prelude();
    p.values
        .iter()
        .any(|v| v.module.is_empty() && v.name == name)
        || p.method_owner(name).is_some()
}

/// A builtin operator's declared fixity, if it has one.
pub fn builtin_fixity(name: &str) -> Option<Fixity> {
    prelude()
        .fixities
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, f)| *f)
}

/// A builtin data constructor.
pub fn builtin_constructor(name: &str) -> Option<&'static BuiltinCtor> {
    prelude().ctors.iter().find(|c| c.name == name)
}

/// Every builtin data constructor.
pub fn builtin_constructors() -> impl Iterator<Item = &'static BuiltinCtor> {
    prelude().ctors.iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prelude_parses() {
        let p = prelude();
        assert!(p.types.len() >= 10);
        assert!(p.interface("Traversable").is_some());
        let ctor = |name| builtin_constructor(name).map(|c| (c.arity, c.type_name.as_str()));
        assert_eq!(ctor("Just"), Some((1, "Maybe")));
        assert_eq!(ctor("Left"), Some((1, "Either")));
        assert_eq!(
            builtin_constructor("Feed").and_then(|c| c.fields.clone()),
            Some(vec!["value".to_string(), "pinned".to_string()])
        );
        assert!(is_builtin_value("compare"));
        assert!(is_builtin_value("traverse"));
        assert!(is_builtin_value("filter"));
        assert!(is_builtin_value("=="));
        assert!(is_builtin_value("|>"));
        assert!(!is_builtin_value("+++"));
    }

    #[test]
    fn a_library_module_declares_data_families_and_the_prelude_their_instances() {
        let source = "module Prelude where\n\
                      data Int\n\
                      data Maybe a = Nothing | Just a\n\
                      data family Request a\n\
                      data instance Request Int = Exactly Int | Anything\n\
                      data instance Request (Maybe a) = Inner { inner :: Request a }\n";
        let module = knot_syntax::parse_library(source).unwrap();
        let mut prelude = Prelude::default();
        add_module(&mut prelude, "Prelude", &module).unwrap();
        let family = prelude.types.iter().find(|t| t.name == "Request").unwrap();
        assert!(family.family);
        assert_eq!(family.params, ["a"]);
        assert!(prelude.types.iter().all(|t| t.family == (t.name == "Request")));
        let ctor = |name: &str| prelude.ctors.iter().find(|c| c.name == name).unwrap();
        // Each instance is a group of alternatives of its own.
        assert_eq!(ctor("Exactly").decl, ctor("Anything").decl);
        assert_ne!(ctor("Exactly").decl, ctor("Inner").decl);
        assert_ne!(ctor("Just").decl, ctor("Inner").decl);
        assert_eq!(ctor("Inner").type_name, "Request");
        assert_eq!(ctor("Inner").fields, Some(vec!["inner".to_string()]));
        let int = Type::Named("Int".into(), vec![]);
        assert_eq!(
            ctor("Exactly").sig.ty,
            Type::Fn(
                Box::new(int.clone()),
                Box::new(Type::Named("Request".into(), vec![int]))
            )
        );

        // A sibling of the Prelude declares a family, but its constructors
        // would not be builtin names, so it holds no instance.
        let sibling = "module Requests where\ndata family Request a\n";
        let module = knot_syntax::parse_library(sibling).unwrap();
        let mut prelude = Prelude::default();
        add_module(&mut prelude, "Requests", &module).unwrap();
        assert_eq!(prelude.types[0].module, ["Requests"]);
        assert!(prelude.types[0].family);
        let sibling = "module Requests where\ndata family Request a\n\
                       data instance Request Int = Exactly Int\n";
        let module = knot_syntax::parse_library(sibling).unwrap();
        let error = add_module(&mut Prelude::default(), "Requests", &module).unwrap_err();
        assert!(error.contains("declare it in the Prelude"), "{error}");
    }

    #[test]
    fn every_builtin_operator_has_a_fixity() {
        use knot_syntax::ast::decl::Assoc;
        let p = prelude();
        let operators = p
            .values
            .iter()
            .map(|v| v.name.as_str())
            .chain(
                p.interfaces
                    .iter()
                    .flat_map(|i| i.methods.iter().map(|(m, _)| m.as_str())),
            )
            .filter(|n| {
                !n.starts_with(|c: char| {
                    c.is_ascii_uppercase() || knot_syntax::lex::ident::is_value_ident_start(c)
                })
            });
        for op in operators {
            assert!(builtin_fixity(op).is_some(), "{op} has no fixity");
        }
        let div = builtin_fixity("div").unwrap();
        assert_eq!((div.assoc, div.precedence), (Assoc::Left, 7));
        assert_eq!(builtin_fixity("==").unwrap().assoc, Assoc::None);
    }

    #[test]
    fn interfaces_record_their_variable_superclasses_and_defaults() {
        let integral = prelude().interface("Integral").unwrap();
        assert_eq!(integral.vars, ["a"]);
        assert_eq!(integral.superclasses, vec!["Real", "Enum"]);
        let ord = prelude().interface("Ord").unwrap();
        assert!(ord.defaults.contains(&"max".to_string()));
        assert!(!ord.defaults.contains(&"compare".to_string()));
        assert_eq!(prelude().interface("Traversable").unwrap().vars, ["t"]);
    }

    #[test]
    fn map_is_a_qualified_module() {
        let lookup = prelude()
            .values
            .iter()
            .find(|v| v.name == "lookup" && v.module == ["Map"])
            .unwrap();
        assert!(prelude()
            .values
            .iter()
            .any(|v| v.name == "lookup" && v.module.is_empty()));
        assert!(!is_builtin_value("insertWith"));
        // `Map` the type is `Map.Map`, and its constructor stays private.
        assert!(!is_builtin_type("Map"));
        assert!(builtin_constructor("MkMap").is_none());
        let Type::Fn(_, rest) = &lookup.sig.ty else {
            panic!("lookup is a function")
        };
        let Type::Fn(map_ty, _) = rest.as_ref() else {
            panic!("lookup takes two arguments")
        };
        assert!(matches!(map_ty.as_ref(), Type::Named(n, _) if n == "Map.Map"));
    }

    #[test]
    fn deriving_in_the_prelude_makes_instances() {
        let derived = prelude()
            .instances
            .iter()
            .find(|i| {
                i.interface == "Ord" && matches!(&i.targets[0], Type::Named(n, _) if n == "Maybe")
            })
            .expect("Ord (Maybe a)");
        assert_eq!(derived.context.len(), 1);
    }

    #[test]
    fn library_exports_follow_each_export_list() {
        let exports = |name: &str| library_exports(&[name.to_string()]);
        let map = exports("Map").unwrap();
        assert!(map.values.contains("lookup") && map.types.contains("Map"));
        assert!(!map.values.contains("rotateL") && map.constructors.is_empty());
        let prelude = exports("Prelude").unwrap();
        assert!(prelude.values.contains("fmap") && prelude.values.contains("."));
        assert!(prelude.constructors["Either"].contains(&"Left".to_string()));
        assert!(exports("Geometry").is_none());
    }
}
