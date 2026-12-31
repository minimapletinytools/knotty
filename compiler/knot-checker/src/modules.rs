//! Owned, in-memory module interfaces. Type variables are private to an
//! interface's arena and are always copied into the consumer's substitution.
use crate::{
    interface::instance::InstanceEntry,
    kind::Kind,
    program::TypedProgram,
    record::Hidden,
    solve::{SchemeEnv, SchemeKey},
    ty::{Scheme, Structure},
    var::{Substitution, TypeVarId},
};
use knot_canonical::{
    ast::{CDecl, CType, Ref},
    env::{CtorInfo, ModuleInterface},
};
use knot_syntax::ast::decl::{Decl, ExposedItem, Exports, Fixity, Module};
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub struct CheckedInterface {
    pub name: Vec<String>,
    pub exports: ModuleInterface,
    pub aliases: HashMap<String, (Vec<String>, CType)>,
    pub fixities: HashMap<String, Fixity>,
    pub constructors: HashMap<String, CtorInfo>,
    /// Every record the module declares, as an importer names them. Each one
    /// marks the fields that the module does not export.
    pub records: Vec<std::sync::Arc<crate::record::RecordInfo>>,
    /// The data types of the module that have an instance of the derived
    /// data family (`knot_canonical::derived`), whether or not the module
    /// exports them, and the reason for each one that has none.
    pub derived: std::sync::Arc<knot_canonical::derived::Requests>,
    /// The units of the generated instances of those types
    /// (`crate::request`). `None` if the module declares no data type. Of a generated
    /// instance, the other tables of an interface hold only its record, in
    /// `records`.
    pub units: Option<std::sync::Arc<crate::request::Units>>,
    /// The name and arity of every constructor of each type that exports one,
    /// including the constructors the module hides.
    pub(crate) variants: Vec<Vec<(String, usize)>>,
    pub(crate) kinds: HashMap<Ref, Kind>,
    /// The data families the module declares, each with its number of
    /// parameters, and the data instances it declares.
    pub(crate) families: crate::family::FamilyScope,
    /// The modules that the module imports.
    pub(crate) imports: Vec<Vec<String>>,
    pub(crate) instances: Vec<(String, Ref, InstanceEntry)>,
    substitution: Substitution,
    schemes: Vec<(String, Scheme)>,
}

/// Validate the export list, including unused entries, before resolving consumers.
pub fn exported_names(raw: &Module) -> Result<ModuleInterface, String> {
    let mut all = ModuleInterface::default();
    for d in &raw.decls {
        match &d.node {
            Decl::Fn(f) => {
                all.values.insert(f.name.clone());
            }
            Decl::Primitive(n, _) => {
                all.values.insert(n.clone());
            }
            Decl::TypeAlias(n, _, _) => {
                all.types.insert(n.clone());
            }
            Decl::TypeDecl(n, _, variants, _, fields) => {
                all.types.insert(n.clone());
                if let Some(fields) = fields {
                    all.fields.insert(n.clone(), fields.clone());
                }
                all.constructors
                    .insert(n.clone(), variants.iter().map(|(n, _)| n.clone()).collect());
            }
            Decl::Interface(i) => {
                all.values.extend(i.methods.iter().map(|(n, _)| n.clone()));
            }
            // A family has no constructors of its own, and `F(..)` still
            // names it, as it does in GHC.
            Decl::DataFamily(n, _) => {
                all.types.insert(n.clone());
                all.constructors.entry(n.clone()).or_default();
            }
            // The constructors and fields of a data instance are listed under
            // the family's name, `F(..)` or `F(Con, field)`, in whichever
            // module declares the instance. Only the family's own module
            // exports the type `F`.
            Decl::DataInstance(instance) => {
                let family = family_name(&instance.family);
                let constructors = all.constructors.entry(family.to_string()).or_default();
                constructors.extend(instance.variants.iter().map(|(n, _)| n.clone()));
                if let Some(fields) = &instance.fields {
                    let known = all.fields.entry(family.to_string()).or_default();
                    for field in fields {
                        if !known.contains(field) {
                            known.push(field.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    select_exports(&all, &raw.exports)
}

/// The unqualified name of a data family, as an export or import list names it.
fn family_name(family: &str) -> &str {
    family.rsplit('.').next().unwrap_or(family)
}

/// Return the names in `all` that the export list `list` names, or an error for
/// a name that isn't among them or is listed twice.
pub fn select_exports(
    all: &ModuleInterface,
    list: &Exports,
) -> Result<ModuleInterface, String> {
    match list {
        Exports::Some(items) => select(all, items, false),
        _ => Ok(all.clone()),
    }
}

/// Return an error if an import or `hiding` list names something that isn't in
/// `exports`, or names it twice. Unlike an export list, it may name a field
/// without its type.
pub fn check_import_list(exports: &ModuleInterface, items: &[ExposedItem]) -> Result<(), String> {
    select(exports, items, true).map(drop)
}

/// Return the names in `all` that `items` names. If `bare_fields` is true, a
/// lowercase name also selects the field of that name of every type.
fn select(
    all: &ModuleInterface,
    items: &[ExposedItem],
    bare_fields: bool,
) -> Result<ModuleInterface, String> {
    let mut result = ModuleInterface::default();
    let mut seen = HashSet::new();
    for item in items {
        let (space, name) = match item {
            ExposedItem::Value(n) => ("value", n),
            ExposedItem::TypeOnly(n)
            | ExposedItem::TypeWithVariants(n)
            | ExposedItem::TypeWithItems(n, _) => ("type", n),
        };
        if !seen.insert((space, name)) {
            return Err(format!("duplicate {space} {name}"));
        }
        match item {
            ExposedItem::Value(n) if bare_fields && field_owner(all, n).is_some() => {
                if all.values.contains(n) {
                    result.values.insert(n.clone());
                }
                for (ty, _) in all.fields.iter().filter(|(_, fields)| fields.contains(n)) {
                    let selected = result.fields.entry(ty.clone()).or_default();
                    if !selected.contains(n) {
                        selected.push(n.clone());
                    }
                }
            }
            ExposedItem::Value(n) if all.values.contains(n) => {
                result.values.insert(n.clone());
            }
            ExposedItem::TypeOnly(n) if all.types.contains(n) => {
                result.types.insert(n.clone());
            }
            ExposedItem::TypeWithVariants(n)
                if all.constructors.contains_key(n) || all.fields.contains_key(n) =>
            {
                // A module that declares data instances of a family from
                // another module has constructors under the family's name, but
                // not the type.
                if all.types.contains(n) {
                    result.types.insert(n.clone());
                }
                if let Some(constructors) = all.constructors.get(n) {
                    result.constructors.insert(n.clone(), constructors.clone());
                }
                if let Some(fields) = all.fields.get(n) {
                    result.fields.insert(n.clone(), fields.clone());
                }
            }
            ExposedItem::TypeWithItems(n, items)
                if all.types.contains(n)
                    || all.constructors.contains_key(n)
                    || all.fields.contains_key(n) =>
            {
                if all.types.contains(n) {
                    result.types.insert(n.clone());
                }
                for (i, item) in items.iter().enumerate() {
                    if items[..i].contains(item) {
                        return Err(format!("duplicate {item} in {n}(...)"));
                    }
                    let has = |table: &HashMap<String, Vec<String>>| {
                        table.get(n).is_some_and(|names| names.contains(item))
                    };
                    let table = if has(&all.constructors) {
                        &mut result.constructors
                    } else if has(&all.fields) {
                        &mut result.fields
                    } else {
                        return Err(format!(
                            "{item} is not an exported constructor or field of type {n}"
                        ));
                    };
                    table.entry(n.clone()).or_default().push(item.clone());
                }
            }
            ExposedItem::Value(field) if field_owner(all, field).is_some() => {
                let owner = field_owner(all, field).expect("checked by the guard");
                return Err(format!(
                    "value {field} is not exported; {field} is a field, so list it with its \
                     type, as {owner}({field})"
                ));
            }
            _ => {
                return Err(format!(
                    "{space} {name} is not exported (or its constructors and fields are hidden)"
                ))
            }
        }
    }
    Ok(result)
}

/// The first type, by name, that has a field `field`.
fn field_owner<'a>(all: &'a ModuleInterface, field: &str) -> Option<&'a String> {
    all.fields
        .iter()
        .filter(|(_, fields)| fields.iter().any(|f| f == field))
        .map(|(ty, _)| ty)
        .min()
}

pub(crate) fn qualify(r: &Ref, module: &[String]) -> Ref {
    match r {
        Ref::TopLevel(name) => Ref::Imported {
            module: module.to_vec(),
            name: name.clone(),
        },
        _ => r.clone(),
    }
}
pub(crate) fn qualify_type(ty: &CType, module: &[String]) -> CType {
    match ty {
        CType::Named(r, args) => CType::Named(
            qualify(r, module),
            args.iter().map(|t| qualify_type(t, module)).collect(),
        ),
        CType::Fn(a, b) => CType::Fn(
            Box::new(qualify_type(a, module)),
            Box::new(qualify_type(b, module)),
        ),
        CType::Tuple(ts) => CType::Tuple(ts.iter().map(|t| qualify_type(t, module)).collect()),
        CType::VarApp(n, ts) => CType::VarApp(
            n.clone(),
            ts.iter().map(|t| qualify_type(t, module)).collect(),
        ),
        _ => ty.clone(),
    }
}

/// The interfaces of the library modules other than the Prelude that declare a
/// data type, with every declaration exported. The engine's own queries import
/// them, and can then name a constructor that the module keeps to itself:
/// `Map.foldrWithKey` matches on the constructors of `Map`, and the engine
/// follows a request through its code. The interfaces hold no instances, because the
/// table that every check starts from holds the instances of the library.
pub fn library_interfaces() -> &'static [std::sync::Arc<CheckedInterface>] {
    static INTERFACES: std::sync::OnceLock<Vec<std::sync::Arc<CheckedInterface>>> =
        std::sync::OnceLock::new();
    INTERFACES.get_or_init(|| {
        let library = knot_canonical::prelude::library_modules().iter();
        library
            .filter(|(_, raw)| {
                knot_canonical::prelude::library_requests(&raw.name)
                    .is_some_and(|requests| requests.declares_type())
            })
            .map(|(name, raw)| {
                let mut raw = raw.clone();
                raw.exports = Exports::All;
                let program = crate::check::check_library_program(name)
                    .unwrap_or_else(|report| panic!("{name}.knot: {:?}", report.errors));
                let mut interface = CheckedInterface::from_program(&program, &raw)
                    .unwrap_or_else(|error| panic!("{name}.knot: {error}"));
                interface.instances.clear();
                std::sync::Arc::new(interface)
            })
            .collect()
    })
}

impl CheckedInterface {
    pub fn from_program(program: &TypedProgram, raw: &Module) -> Result<Self, String> {
        if program.canonical.name != raw.name {
            return Err("interface/module name mismatch".into());
        }
        let exports = exported_names(raw)?;
        let mut aliases = HashMap::new();
        let mut constructors = HashMap::new();
        let mut records = Vec::new();
        let mut coverage = Vec::new();
        for d in &program.canonical.decls {
            match &d.node {
                CDecl::TypeAlias(n, ps, body) if exports.types.contains(n) => {
                    aliases.insert(n.clone(), (ps.clone(), qualify_type(body, &raw.name)));
                }
                CDecl::TypeDecl(..) | CDecl::DataInstance(_) => {
                    let imported = |name: &str| Ref::Imported {
                        module: raw.name.clone(),
                        name: name.to_string(),
                    };
                    // The name that export lists use, the type, the head of a
                    // data instance and the type variables in scope.
                    let (n, ty, head, params) = match &d.node {
                        CDecl::TypeDecl(n, params, ..) => {
                            (n.clone(), imported(n), None, params.clone())
                        }
                        CDecl::DataInstance(instance) => {
                            let family = crate::print::ref_name(&instance.family);
                            let head = instance.args.iter().map(|t| qualify_type(t, &raw.name));
                            (
                                family_name(&family).to_string(),
                                qualify(&instance.family, &raw.name),
                                Some(head.collect()),
                                instance.params(),
                            )
                        }
                        _ => unreachable!("matched above"),
                    };
                    let declared = d.node.constructors().expect("a declaration of constructors");
                    let (variants, record) = (declared.variants, declared.fields);
                    let exported = |ctor: &String| {
                        exports.constructors.get(&n).is_some_and(|cs| cs.contains(ctor))
                    };
                    if variants.iter().any(|(ctor, _)| exported(ctor)) {
                        coverage.push(
                            variants
                                .iter()
                                .map(|(ctor, fields)| (ctor.clone(), fields.len()))
                                .collect(),
                        );
                    }
                    if let Some(names) = record {
                        let exported = exports.fields.get(&n);
                        records.push(std::sync::Arc::new(crate::record::RecordInfo {
                            ty,
                            head,
                            ctor: imported(&variants[0].0),
                            params,
                            fields: names
                                .iter()
                                .cloned()
                                .zip(variants[0].1.iter().map(|t| qualify_type(t, &raw.name)))
                                .collect(),
                            hidden: names
                                .iter()
                                .filter(|f| !exported.is_some_and(|fields| fields.contains(f)))
                                .map(|f| (f.clone(), Hidden::NotExported))
                                .collect(),
                        }));
                    }
                    for (index, (ctor, fields)) in variants.iter().enumerate() {
                        if exported(ctor) {
                            constructors.insert(
                                ctor.clone(),
                                CtorInfo {
                                    arity: fields.len(),
                                    type_name: n.clone(),
                                    // Only the first constructor has fields.
                                    fields: record.filter(|_| index == 0).map(<[String]>::to_vec),
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        let mut names: Vec<_> = exports
            .values
            .iter()
            .chain(constructors.keys())
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        let schemes = names
            .into_iter()
            .map(|name| {
                let scheme = program
                    .schemes
                    .get(&SchemeKey::TopLevel(name.clone()))
                    .ok_or_else(|| format!("missing checked scheme for {name}"))?
                    .clone();
                Ok((name, scheme))
            })
            .collect::<Result<_, String>>()?;
        let mut fixities = HashMap::new();
        for d in &raw.decls {
            if let Decl::Fixity(f) = &d.node {
                for op in &f.operators {
                    if exports.values.contains(&op.node) {
                        fixities.insert(op.node.clone(), f.fixity);
                    }
                }
            }
        }
        // Only this module's instances; the loader supplies transitive interfaces
        // once each. A diamond must neither duplicate nor hide an instance.
        let instances = program
            .instances
            .iter()
            .map(|i| {
                let head = Ref::Imported {
                    module: i.head.module.clone(),
                    name: i.head.name.clone(),
                };
                let local = if i.head.module == raw.name {
                    Ref::TopLevel(i.head.name.clone())
                } else if i.head.module == ["Prelude"] {
                    Ref::Builtin(i.head.name.clone())
                } else {
                    head.clone()
                };
                (
                    i.interface.clone(),
                    if i.head.module == ["Prelude"] {
                        local.clone()
                    } else {
                        head
                    },
                    {
                        let mut entry =
                            program.instances_table.exported_entry(&i.interface, &local);
                        if let Some(relation) = &mut entry.relation {
                            relation.targets = relation
                                .targets
                                .iter()
                                .map(|t| qualify_type(t, &raw.name))
                                .collect();
                            for constraint in &mut relation.context {
                                for arg in &mut constraint.args {
                                    *arg = qualify_type(arg, &raw.name);
                                }
                            }
                        }
                        entry
                    },
                )
            })
            .collect();
        let requested = crate::request::exported_records(&program.canonical.requests, &exports);
        records.extend(requested.into_iter().map(std::sync::Arc::new));
        Ok(Self {
            name: raw.name.clone(),
            exports,
            aliases,
            fixities,
            constructors,
            records,
            derived: program.canonical.requests.clone(),
            units: program.units.clone(),
            variants: coverage,
            imports: raw.imports.iter().map(|i| i.module.clone()).collect(),
            families: {
                let mut families = crate::family::FamilyScope::default();
                families.declare(&program.canonical.decls, |name| Ref::Imported {
                    module: raw.name.clone(),
                    name: name.to_string(),
                });
                families.instances =
                    crate::family::exported(&program.canonical.decls, &raw.name);
                families
            },
            instances,
            kinds: program
                .kinds
                .iter()
                .map(|(r, k)| (qualify(r, &raw.name), k.clone()))
                .collect(),
            substitution: program.substitution.clone(),
            schemes,
        })
    }

    /// The constructors of the generated instances of the derived data
    /// family that the module exports: the request for a constructor where
    /// the module exports the constructor, and the constructor that accepts
    /// every value where it exports the type. No export list names them.
    pub fn request_constructors(&self) -> Vec<String> {
        use knot_canonical::derived;
        let mut names = Vec::new();
        for ty in self.derived.types() {
            let exported = self.exports.constructors.get(&ty.name);
            for (ctor, _) in &ty.variants {
                if exported.is_some_and(|ctors| ctors.contains(ctor)) {
                    names.push(derived::derived_name(&self.name, &ty.name, ctor));
                }
            }
            if self.exports.types.contains(&ty.name) {
                names.push(derived::derived_name(&self.name, &ty.name, derived::WILDCARD));
            }
        }
        names
    }

    pub(crate) fn seed(
        &self,
        target: &mut Substitution,
        env: &mut SchemeEnv,
        used: &HashSet<String>,
    ) {
        let source = &self.substitution;
        for (name, scheme) in &self.schemes {
            if !used.contains(name) {
                continue;
            }
            let mut copies = HashMap::new();
            let ty = copy_type(source, target, scheme.ty, &self.name, &mut copies);
            let vars = scheme
                .vars
                .iter()
                .map(|v| copy_type(source, target, *v, &self.name, &mut copies))
                .collect();
            let constraints = scheme
                .constraints
                .iter()
                .map(|(v, c)| {
                    (
                        copy_type(source, target, *v, &self.name, &mut copies),
                        c.clone(),
                    )
                })
                .collect();
            env.insert(
                SchemeKey::Imported(self.name.clone(), name.clone()),
                Scheme {
                    ty,
                    vars,
                    specified: scheme.specified,
                    constraints,
                },
            );
        }
    }
}

fn copy_type(
    source: &Substitution,
    target: &mut Substitution,
    id: TypeVarId,
    module: &[String],
    copies: &mut HashMap<TypeVarId, TypeVarId>,
) -> TypeVarId {
    let (id, shape) = source.read_root(id);
    if let Some(copy) = copies.get(&id) {
        return *copy;
    }
    let copy = target.fresh_unbound();
    copies.insert(id, copy);
    // Rigid variables belonging to a generalized signature become the scheme's
    // fresh quantified variables, never consumer-local skolems.
    if let Some(shape) = shape {
        let mut child = |id| copy_type(source, target, id, module, copies);
        let shape = match shape {
            Structure::App(r, xs) => Structure::App(
                qualify(r, module),
                xs.iter().copied().map(&mut child).collect(),
            ),
            Structure::Ctor(r, xs) => Structure::Ctor(
                qualify(r, module),
                xs.iter().copied().map(&mut child).collect(),
            ),
            Structure::Fn(a, b) => Structure::Fn(child(*a), child(*b)),
            Structure::Predicate(xs) => {
                Structure::Predicate(xs.iter().copied().map(&mut child).collect())
            }
            Structure::Tuple(xs) => Structure::Tuple(xs.iter().copied().map(&mut child).collect()),
            Structure::VarApp(f, xs) => {
                Structure::VarApp(child(*f), xs.iter().copied().map(&mut child).collect())
            }
            Structure::Unit => Structure::Unit,
        };
        target.bind(copy, shape);
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Name resolution reads `knot_canonical::prelude::library_exports`, and
    /// an import list is checked against `exported_names`. The two agree on
    /// every name of a library module; `exported_names` also lists a type
    /// without constructors, under no constructors.
    #[test]
    fn library_exports_agree_with_the_export_lists() {
        for (name, raw) in knot_canonical::prelude::library_modules() {
            let listed = exported_names(raw).unwrap();
            let known = knot_canonical::prelude::library_exports(&raw.name)
                .unwrap_or_else(|| panic!("{name} has no table of exports"));
            assert_eq!(listed.values, known.values, "values of {name}");
            assert_eq!(listed.types, known.types, "types of {name}");
            assert_eq!(listed.fields, known.fields, "fields of {name}");
            let mut constructors = listed.constructors;
            constructors.retain(|ty, names| !names.is_empty() || known.constructors.contains_key(ty));
            assert_eq!(constructors, known.constructors, "constructors of {name}");
        }
    }

    #[test]
    fn imported_types_follow_aliases_and_isolate_consumer_unification() {
        let mut source = Substitution::new();
        let first = source.fresh_unbound();
        let second = source.fresh_unbound();
        let quantified = source.fresh_rigid("a".into());
        source.link_to(first, second);
        source.link_to(second, quantified);
        let function = source.fresh_bound(Structure::Fn(first, quantified));
        let before = format!("{source:?}");

        for concrete in ["Int", "String"] {
            let mut target = Substitution::new();
            let mut copies = HashMap::new();
            let copied = copy_type(&source, &mut target, function, &["Lib".into()], &mut copies);
            let Some(Structure::Fn(input, output)) = target.resolve_structure(copied) else {
                panic!("expected the imported function type");
            };
            assert_eq!(input, output, "aliases must share one quantified variable");
            assert!(target.is_unbound(input), "imported skolems become flexible");
            target.bind(input, Structure::App(Ref::Builtin(concrete.into()), vec![]));
            assert_eq!(
                target.resolve_structure(output),
                Some(Structure::App(Ref::Builtin(concrete.into()), vec![]))
            );
            assert_eq!(
                format!("{source:?}"),
                before,
                "consumer must not mutate the frozen interface"
            );
        }
    }
}
