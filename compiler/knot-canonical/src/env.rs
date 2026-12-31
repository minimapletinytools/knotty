//! Scope tracking and name resolution shared by every `resolve::*` module.
//!
//! Two modes, matching `knot_syntax`'s own `parse` vs `parse_decls` split:
//!
//! - **Module mode** (`Env::for_module`, used by `canonicalize_module`): the
//!   module's real `import` list is known, so a qualified reference's
//!   qualifier (`Foo` in `Foo.bar`) must match a real import's alias or module
//!   path — always checkable locally, no other module's contents needed.
//!   Several imports may share a qualifier.
//! - **Snippet mode** (`Env::for_decls`, used by `canonicalize_decls`, for the
//!   same bare-declaration-list fixtures `knot-syntax`'s own corpus harness
//!   parses via `parse_decls`): there is no import list at all, so a qualified
//!   reference is trusted at face value — otherwise every existing syntax-only
//!   corpus fixture that writes e.g. `Map.fromList` with no surrounding module
//!   header would spuriously fail name resolution. Unqualified names are still
//!   checked in both modes; only qualifier trust differs.
//!
//! An unqualified name resolves to a local binding, then to the module's own
//! top level, and then to everything that brings it in: each import that isn't
//! `qualified`, and the implicit Prelude. More than one of those is
//! `UnresolvedKind::Ambiguous`, reported where the name is used. An import of
//! `Prelude` that isn't `qualified` replaces the implicit one, as in Haskell;
//! `Prelude.name` always works.
//!
//! The project loader in knot-workbench supplies checked interfaces through
//! the optional `ModuleRegistry`. It validates the entire import/export lists;
//! without it, cross-module questions this crate can't answer on its own
//! (does module X really export Y?) are resolved permissively rather than
//! rejected, documented at each such spot below.

use std::collections::{HashMap, HashSet};

use knot_syntax::ast::decl::{ExposedItem, Fixity, Import, ImportNames};

use crate::ast::Ref;
use crate::derived;
use crate::prelude;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    Value,
    Type,
    Ctor,
}

#[derive(Debug, Clone)]
pub struct CtorInfo {
    pub arity: usize,
    pub type_name: String,
    /// Field names of a record's constructor, in declaration order.
    pub fields: Option<Vec<String>>,
}

impl CtorInfo {
    fn builtin(name: &str) -> Option<CtorInfo> {
        prelude::builtin_constructor(name).map(|c| CtorInfo {
            arity: c.arity,
            type_name: c.type_name.clone(),
            fields: c.fields.clone(),
        })
    }
}

/// What another module actually exports, when known. `constructors` maps a
/// *type* name to its exported variant names (for expanding a `Foo(..)` list
/// item), and `fields` maps it to its exported record fields.
///
/// Exported operators are plain `values` (`"+++"`). Additional alias, fixity
/// and constructor metadata comes from the corresponding ModuleRegistry methods.
#[derive(Debug, Clone, Default)]
pub struct ModuleInterface {
    pub values: HashSet<String>,
    pub types: HashSet<String>,
    pub constructors: HashMap<String, Vec<String>>,
    pub fields: HashMap<String, Vec<String>>,
}

/// Export metadata is treated as a snapshot for one name-resolution pass.
pub trait ModuleRegistry {
    fn exports(&self, module: &[String]) -> Option<ModuleInterface>;
    /// Already expanded alias bodies, with nominal references qualified.
    fn aliases(&self, _module: &[String]) -> HashMap<String, (Vec<String>, crate::ast::CType)> {
        HashMap::new()
    }
    fn fixity(&self, _module: &[String], _name: &str) -> Option<Fixity> {
        None
    }
    fn constructor(&self, _module: &[String], _name: &str) -> Option<CtorInfo> {
        None
    }
    /// The data types of `module` that have an instance of the derived data
    /// family (`crate::derived`), and the reason for each one that has none.
    /// These are facts about the types: they do not depend on what the
    /// module exports. `None` if nothing is known.
    fn requests(&self, _module: &[String]) -> Option<std::sync::Arc<derived::Requests>> {
        None
    }
}

/// The data types of `module` that have an instance of the derived data
/// family: those that `registry` gives, or those of a module of the library.
/// A registry need not know the library, which is the same for every program.
pub(crate) fn requests_of(
    registry: Option<&dyn ModuleRegistry>,
    module: &[String],
) -> Option<std::sync::Arc<derived::Requests>> {
    registry
        .and_then(|r| r.requests(module))
        .or_else(|| prelude::library_requests(module).cloned())
}

/// What one import list says about one name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listed {
    Yes,
    No,
    /// A `T(..)` item of a module whose constructors are not known.
    Unknown,
}

/// True if `items` names `name` in `namespace`. In a `hiding` list a bare
/// uppercase name covers a constructor as well as a type, as in Haskell.
fn listed(
    items: &[ExposedItem],
    name: &str,
    namespace: Namespace,
    known: Option<&ModuleInterface>,
    hiding: bool,
) -> Listed {
    let mut found = Listed::No;
    for item in items {
        let answer = match (namespace, item) {
            (Namespace::Value, ExposedItem::Value(n)) => n == name,
            (
                Namespace::Type,
                ExposedItem::TypeOnly(n)
                | ExposedItem::TypeWithVariants(n)
                | ExposedItem::TypeWithItems(n, _),
            ) => n == name,
            (Namespace::Ctor, ExposedItem::TypeOnly(n)) => hiding && n == name,
            (Namespace::Ctor, ExposedItem::TypeWithItems(t, items)) => {
                items.iter().any(|i| i == name)
                    && known.is_none_or(|iface| {
                        iface.constructors.get(t).is_some_and(|cs| cs.iter().any(|c| c == name))
                    })
            }
            (Namespace::Ctor, ExposedItem::TypeWithVariants(t)) => match known {
                Some(iface) => iface
                    .constructors
                    .get(t)
                    .is_some_and(|variants| variants.iter().any(|v| v == name)),
                None => {
                    found = Listed::Unknown;
                    false
                }
            },
            _ => false,
        };
        if answer {
            return Listed::Yes;
        }
    }
    found
}

/// True if an import with this list brings in `name`, given that the module
/// exports it. A name that can't be decided counts as brought in.
fn admits(
    names: &ImportNames,
    name: &str,
    namespace: Namespace,
    known: Option<&ModuleInterface>,
) -> bool {
    match names {
        ImportNames::All => true,
        ImportNames::Only(items) => listed(items, name, namespace, known, false) != Listed::No,
        ImportNames::Hiding(items) => listed(items, name, namespace, known, true) != Listed::Yes,
    }
}

/// True if an import with this list brings in field `field` of type `ty`, given
/// that the module exports it.
pub fn admits_field(names: &ImportNames, ty: &str, field: &str) -> bool {
    let listed = |items: &[ExposedItem]| {
        items.iter().any(|item| match item {
            ExposedItem::TypeWithVariants(t) => t == ty,
            ExposedItem::TypeWithItems(t, items) => t == ty && items.iter().any(|i| i == field),
            // A bare name covers the field of that name of every type.
            ExposedItem::Value(n) => n == field,
            ExposedItem::TypeOnly(_) => false,
        })
    };
    match names {
        ImportNames::All => true,
        ImportNames::Only(items) => listed(items),
        ImportNames::Hiding(items) => !listed(items),
    }
}

/// The module and list of one import, under its qualifier.
struct ImportScope {
    module: Vec<String>,
    names: ImportNames,
}

/// Tracks, for one namespace, which modules bring a given unqualified name
/// into scope. `unknown` holds imports whose module has no interface, because
/// no `ModuleRegistry` was supplied. Such an import is a last resort: an
/// unqualified name that nothing else provides is trusted against the first
/// one that could bring it in, matching the "permissive without real project
/// knowledge" stance qualified references already take.
#[derive(Default)]
struct UnqualifiedNames {
    known: HashMap<String, Vec<Vec<String>>>,
    unknown: Vec<(Vec<String>, ImportNames)>,
}

impl UnqualifiedNames {
    fn add(&mut self, name: &str, module: &[String]) {
        let modules = self.known.entry(name.to_string()).or_default();
        if !modules.iter().any(|m| m == module) {
            modules.push(module.to_vec());
        }
    }

    /// The one module that brings in `name`, counting the implicit Prelude if
    /// `in_prelude`.
    fn resolve(
        &self,
        name: &str,
        namespace: Namespace,
        in_prelude: bool,
    ) -> Result<Ref, UnresolvedKind> {
        let imported = self.known.get(name).map_or(&[][..], Vec::as_slice);
        match (imported, in_prelude) {
            ([], true) => Ok(Ref::Builtin(name.to_string())),
            ([module], false) => Ok(module_ref(module, name)),
            ([], false) => self
                .unknown
                .iter()
                .find(|(_, names)| admits(names, name, namespace, None))
                .map(|(module, _)| module_ref(module, name))
                .ok_or(UnresolvedKind::Unbound),
            (modules, _) => {
                let mut modules = modules.to_vec();
                if in_prelude {
                    modules.push(vec!["Prelude".to_string()]);
                }
                Err(UnresolvedKind::Ambiguous(modules))
            }
        }
    }
}

fn module_ref(module: &[String], name: &str) -> Ref {
    if module == ["Prelude"] {
        Ref::Builtin(name.to_string())
    } else {
        Ref::Imported {
            module: module.to_vec(),
            name: name.to_string(),
        }
    }
}

pub struct Env<'a> {
    /// Local (lambda/let/case/do-bind) scopes, innermost last. Only values are
    /// ever locally scoped -- types and constructors are always module- or
    /// import-level.
    scopes: Vec<HashSet<String>>,
    /// The type variables in scope: those of the enclosing signature's
    /// `forall`, of the enclosing instance's head, or of the enclosing class.
    type_vars: HashSet<String>,
    top_level_values: HashSet<String>,
    /// Fixity declarations for this module's own operators.
    top_level_fixities: HashMap<String, Fixity>,
    top_level_types: HashSet<String>,
    /// Prelude constructors plus every locally-declared ADT's variants,
    /// populated before any declaration body is resolved (see `resolve/decl.rs`).
    constructors: HashMap<String, CtorInfo>,
    own_constructors: HashSet<String>,
    /// Qualifier (as written, dot-joined -- an alias, or a full unaliased
    /// module path) -> the imports it refers to. Empty and never consulted in
    /// snippet mode.
    import_qualifiers: HashMap<String, Vec<ImportScope>>,
    // Fetch each actual module at most once: at once for an import that brings
    // in unqualified names, otherwise at the first qualified use. Aliases share
    // the snapshot, including unknown interfaces.
    import_interfaces: HashMap<Vec<String>, std::cell::OnceCell<Option<ModuleInterface>>>,
    unqualified_values: UnqualifiedNames,
    unqualified_types: UnqualifiedNames,
    unqualified_ctors: UnqualifiedNames,
    /// False if an import of `Prelude` replaces the implicit one.
    implicit_prelude: bool,
    strict_qualifiers: bool,
    registry: Option<&'a dyn ModuleRegistry>,
    /// Set only while resolving the Prelude itself: its own top-level names
    /// are `Ref::Builtin`, as they are from everywhere else.
    own_names_builtin: bool,
    /// The name of the module being resolved; `Main` for a declaration list
    /// with no module header.
    module: Vec<String>,
    /// The data types of the module that have an instance of the derived
    /// data family (`crate::derived`), and the reason for each one that has
    /// none.
    requests: std::sync::Arc<derived::Requests>,
}

impl<'a> Env<'a> {
    fn empty(strict_qualifiers: bool, registry: Option<&'a dyn ModuleRegistry>) -> Self {
        let mut constructors = HashMap::new();
        for ctor in prelude::builtin_constructors() {
            constructors.insert(
                ctor.name.clone(),
                CtorInfo {
                    arity: ctor.arity,
                    type_name: ctor.type_name.clone(),
                    fields: ctor.fields.clone(),
                },
            );
        }
        Env {
            scopes: Vec::new(),
            type_vars: HashSet::new(),
            top_level_values: HashSet::new(),
            top_level_fixities: HashMap::new(),
            top_level_types: HashSet::new(),
            constructors,
            own_constructors: HashSet::new(),
            import_qualifiers: HashMap::new(),
            import_interfaces: HashMap::new(),
            unqualified_values: UnqualifiedNames::default(),
            unqualified_types: UnqualifiedNames::default(),
            unqualified_ctors: UnqualifiedNames::default(),
            implicit_prelude: true,
            strict_qualifiers,
            registry,
            own_names_builtin: false,
            module: vec!["Main".to_string()],
            requests: derived::Requests::none(),
        }
    }

    /// A bare declaration list with no module header/imports (`parse_decls`'s
    /// world) -- qualified references are always trusted (see module docs).
    pub fn for_decls() -> Self {
        Env::empty(false, None)
    }

    /// A full module with a real import list -- qualifiers are checked against
    /// it. `registry`, if given, says what each imported module exports; the
    /// bundled libraries' exports are known without one.
    pub fn for_module(imports: &[Import], registry: Option<&'a dyn ModuleRegistry>) -> Self {
        let mut env = Env::empty(true, registry);
        for import in imports {
            env.add_import(import);
        }
        env
    }

    fn add_import(&mut self, import: &Import) {
        let qualifier = match &import.alias {
            Some(alias) => alias.clone(),
            None => import.module.join("."),
        };
        self.import_qualifiers
            .entry(qualifier)
            .or_default()
            .push(ImportScope {
                module: import.module.clone(),
                names: import.names.clone(),
            });
        let registry = self.registry;
        let slot = self
            .import_interfaces
            .entry(import.module.clone())
            .or_default();
        if import.qualified {
            return;
        }
        if import.module == ["Prelude"] {
            self.implicit_prelude = false;
        }
        let Some(known) = slot.get_or_init(|| exports_of(registry, &import.module)) else {
            for table in [
                &mut self.unqualified_values,
                &mut self.unqualified_types,
                &mut self.unqualified_ctors,
            ] {
                table
                    .unknown
                    .push((import.module.clone(), import.names.clone()));
            }
            return;
        };
        let brings =
            |name: &str, space: Namespace| admits(&import.names, name, space, Some(known));
        for name in known.values.iter().filter(|n| brings(n, Namespace::Value)) {
            self.unqualified_values.add(name, &import.module);
        }
        for name in known.types.iter().filter(|n| brings(n, Namespace::Type)) {
            self.unqualified_types.add(name, &import.module);
        }
        for name in known.constructors.values().flatten() {
            if brings(name, Namespace::Ctor) {
                self.unqualified_ctors.add(name, &import.module);
            }
        }
    }

    // -- top-level declaration bookkeeping (populated before any body is resolved) --

    pub fn declare_top_level_value(&mut self, name: &str) {
        self.top_level_values.insert(name.to_string());
    }

    pub fn set_own_names_builtin(&mut self, on: bool) {
        self.own_names_builtin = on;
    }

    /// Sets the name of the module being resolved, which a name under the
    /// qualifier of the derived data family is compared with.
    pub fn set_module(&mut self, name: &[String]) {
        self.module = name.to_vec();
    }

    pub fn module(&self) -> &[String] {
        &self.module
    }

    /// Sets the data types of this module that have an instance of the
    /// derived data family, which a name under the family's qualifier is
    /// resolved against.
    pub fn set_requests(&mut self, requests: std::sync::Arc<derived::Requests>) {
        self.requests = requests;
    }

    pub(crate) fn registry(&self) -> Option<&'a dyn ModuleRegistry> {
        self.registry
    }

    pub(crate) fn own(&self, name: &str) -> Ref {
        if self.own_names_builtin {
            Ref::Builtin(name.to_string())
        } else {
            Ref::TopLevel(name.to_string())
        }
    }

    pub fn declare_fixity(&mut self, name: &str, fixity: Fixity) {
        self.top_level_fixities.insert(name.to_string(), fixity);
    }

    /// How a resolved operator groups: its own module's declaration, or the
    /// prelude's for a builtin, an imported registry fixity, or `infixl 9`.
    /// Local binders cannot declare fixities; a registry may omit metadata.
    pub fn fixity_of(&self, op: &Ref) -> Fixity {
        let declared = match op {
            Ref::TopLevel(name) => self.top_level_fixities.get(name).copied(),
            Ref::Builtin(name) => prelude::builtin_fixity(name),
            Ref::Imported { module, name } => self.registry.and_then(|r| r.fixity(module, name)),
            _ => None,
        };
        declared.unwrap_or(Fixity::DEFAULT)
    }

    pub fn declare_top_level_type(&mut self, name: &str) {
        self.top_level_types.insert(name.to_string());
    }

    pub fn declare_ctor(
        &mut self,
        name: &str,
        arity: usize,
        type_name: &str,
        fields: Option<Vec<String>>,
    ) {
        self.own_constructors.insert(name.to_string());
        self.constructors.insert(
            name.to_string(),
            CtorInfo {
                arity,
                type_name: type_name.to_string(),
                fields,
            },
        );
    }

    pub fn ctor_info(&self, name: &str) -> Option<&CtorInfo> {
        self.constructors.get(name)
    }

    // -- local scoping --

    pub fn push_scope(&mut self) {
        self.scopes.push(HashSet::new());
    }

    pub fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    /// Runs `body` with `vars` added to the type variables in scope.
    pub fn with_type_vars<T>(
        &mut self,
        vars: impl IntoIterator<Item = String>,
        body: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let outer = self.type_vars.clone();
        self.type_vars.extend(vars);
        let result = body(self);
        self.type_vars = outer;
        result
    }

    pub fn type_var_in_scope(&self, name: &str) -> bool {
        self.type_vars.contains(name)
    }

    /// Binds `name` in the innermost scope. Callers that need duplicate-in-one-
    /// pattern detection track their own set across a single pattern's sibling
    /// binders and don't rely on this for that -- shadowing across *different*
    /// lexical layers (e.g. a `let` shadowing an outer `let`) is always fine.
    pub fn bind_local(&mut self, name: &str) {
        self.scopes
            .last_mut()
            .expect("bind_local called with no open scope")
            .insert(name.to_string());
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|frame| frame.contains(name))
    }

    // -- resolution --

    /// Splits `name` on its *last* `.` -- everything before is the qualifier
    /// (itself possibly dotted, for a multi-segment module path), everything
    /// after is the unqualified name. `None` for an unqualified name, which
    /// includes an operator that contains a `.`.
    fn split_qualified(name: &str) -> Option<(&str, &str)> {
        name.starts_with(|c: char| c.is_ascii_uppercase())
            .then(|| name.rsplit_once('.'))
            .flatten()
    }

    pub fn resolve_value(&self, name: &str) -> Result<Ref, UnresolvedKind> {
        if let Some((qualifier, unqualified)) = Self::split_qualified(name) {
            return self.resolve_qualified(qualifier, unqualified, Namespace::Value);
        }
        if self.is_local(name) {
            return Ok(Ref::Local(name.to_string()));
        }
        if self.top_level_values.contains(name) {
            return Ok(self.own(name));
        }
        self.unqualified_values.resolve(
            name,
            Namespace::Value,
            self.implicit_prelude && prelude::is_builtin_value(name),
        )
    }

    /// The `Qualifier.name` that names a value or constructor of another module
    /// here, or `None` if no import gives it one. `imports` is the list this
    /// `Env` was built from.
    pub fn qualified_spelling(
        &self,
        imports: &[Import],
        module: &[String],
        name: &str,
    ) -> Option<String> {
        let target = module_ref(module, name);
        imports
            .iter()
            .filter(|import| import.module == module)
            .map(|import| match &import.alias {
                Some(alias) => format!("{alias}.{name}"),
                None => format!("{}.{name}", module.join(".")),
            })
            .find(|spelling| {
                self.resolve_value(spelling).ok().as_ref() == Some(&target)
                    || self.resolve_ctor(spelling).is_ok_and(|(r, _)| r == target)
            })
    }

    /// Constructors used as *values* (e.g. `Just` applied like a function) and
    /// constructors used in pattern position share the same namespace/table.
    pub fn resolve_ctor(&self, name: &str) -> Result<(Ref, Option<CtorInfo>), UnresolvedKind> {
        if let Some(qualified) = derived::parse(name) {
            return self.resolve_derived_ctor(name, qualified);
        }
        if let Some((qualifier, unqualified)) = Self::split_qualified(name) {
            let r = self.resolve_qualified(qualifier, unqualified, Namespace::Ctor)?;
            let info = self.imported_ctor_info(&r);
            return Ok((r, info));
        }
        if self.own_constructors.contains(name) {
            return Ok((self.own(name), self.constructors.get(name).cloned()));
        }
        let r = self.unqualified_ctors.resolve(
            name,
            Namespace::Ctor,
            self.implicit_prelude && prelude::builtin_constructor(name).is_some(),
        )?;
        let info = self.imported_ctor_info(&r);
        Ok((r, info))
    }

    /// Resolves a constructor under the qualifier of the derived data family
    /// (`crate::derived`). The compiler resolves the qualifier itself: no
    /// import provides it, and no alias of an import shortens it.
    ///
    /// `Sensitivity.Int` and `Sensitivity.Tuple2.Any` are constructors of the
    /// Prelude. `Sensitivity.M.T.Con`
    /// is a constructor of module `M`, which must be this module, the Prelude,
    /// or a module that an import here takes the type `T` from. No
    /// declaration holds such a constructor: it exists where `T` has an
    /// instance of the family and `Con` is a constructor of `T` or the
    /// constructor that accepts every value, and it has the arity and the
    /// field names of `Con`.
    fn resolve_derived_ctor(
        &self,
        name: &str,
        qualified: derived::Qualified,
    ) -> Result<(Ref, Option<CtorInfo>), UnresolvedKind> {
        let (module, ty, ctor) = match qualified {
            derived::Qualified::Builtin(_) => {
                return match CtorInfo::builtin(name) {
                    Some(info) => Ok((Ref::Builtin(name.to_string()), Some(info))),
                    None => Err(UnresolvedKind::Unbound),
                }
            }
            derived::Qualified::Derived { module, ty, ctor } => (module, ty, ctor),
        };
        let no_instance = |reason: Option<String>| match reason {
            Some(reason) => Err(UnresolvedKind::NoDerivedInstance { reason }),
            None => Err(UnresolvedKind::Unbound),
        };
        let constructor = |requests: &derived::Requests| {
            requests.get(ty)?.constructor(ctor).map(|(arity, fields)| CtorInfo {
                arity,
                type_name: derived::FAMILY.to_string(),
                fields,
            })
        };
        let declared = |requests: &derived::Requests, r: Ref| match constructor(requests) {
            Some(info) => Ok((r, Some(info))),
            None => no_instance(requests.reason(ty).map(str::to_string)),
        };
        if module == self.module {
            return declared(&self.requests, self.own(name));
        }
        if module == ["Prelude"] {
            return declared(&prelude::prelude().requests, Ref::Builtin(name.to_string()));
        }
        let module: Vec<String> = module.iter().map(|s| s.to_string()).collect();
        let imported = Ref::Imported {
            module: module.clone(),
            name: name.to_string(),
        };
        if !self.strict_qualifiers {
            return Ok((imported, None));
        }
        // The names are available where an import brings in the type.
        let mut imports = self
            .import_qualifiers
            .values()
            .flatten()
            .filter(|scope| scope.module == module)
            .peekable();
        if imports.peek().is_none() {
            return Err(UnresolvedKind::UnknownQualifier);
        }
        let known = self.import_interfaces.get(&module).and_then(|slot| {
            slot.get_or_init(|| exports_of(self.registry, &module))
                .as_ref()
        });
        let Some(known) = known else {
            // Nothing says what the module exports: trust the name.
            return Ok((imported, None));
        };
        if !known.types.contains(ty) {
            return Err(UnresolvedKind::NotExported { module });
        }
        if !imports.any(|scope| admits(&scope.names, ty, Namespace::Type, Some(known))) {
            return Err(UnresolvedKind::LeftOut { module });
        }
        // The module exports the request for a constructor where it exports
        // the constructor. It exports the one that accepts every value, and the
        // one for the list of the entries, where it exports the type.
        let requests = requests_of(self.registry, &module);
        let exported = ctor == derived::WILDCARD
            || requests.as_ref().and_then(|r| r.get(ty)).is_some_and(|ty| ty.keyed)
            || known.constructors.get(ty).is_some_and(|ctors| ctors.iter().any(|c| c == ctor));
        match requests.as_deref().filter(|_| exported).and_then(constructor) {
            Some(info) => Ok((imported, Some(info))),
            None => match requests.and_then(|r| r.reason(ty).map(str::to_string)) {
                Some(reason) => Err(UnresolvedKind::NoDerivedInstance { reason }),
                None => Err(UnresolvedKind::NotExported { module }),
            },
        }
    }

    fn imported_ctor_info(&self, r: &Ref) -> Option<CtorInfo> {
        match r {
            Ref::Imported { module, name } => {
                self.registry.and_then(|r| r.constructor(module, name))
            }
            Ref::Builtin(name) => CtorInfo::builtin(name),
            _ => None,
        }
    }

    pub fn resolve_type(&self, name: &str) -> Result<Ref, UnresolvedKind> {
        if let Some((qualifier, unqualified)) = Self::split_qualified(name) {
            return self.resolve_qualified(qualifier, unqualified, Namespace::Type);
        }
        if self.top_level_types.contains(name) {
            return Ok(self.own(name));
        }
        self.unqualified_types.resolve(
            name,
            Namespace::Type,
            self.implicit_prelude && prelude::is_builtin_type(name),
        )
    }

    fn resolve_qualified(
        &self,
        qualifier: &str,
        unqualified: &str,
        namespace: Namespace,
    ) -> Result<Ref, UnresolvedKind> {
        // `Prelude.reverse` reaches a prelude name that something shadows or an
        // import hides, unless the qualifier is another module's alias.
        let scopes = self.import_qualifiers.get(qualifier);
        if qualifier == "Prelude"
            && scopes.is_none_or(|s| s.iter().all(|i| i.module == ["Prelude"]))
        {
            let known = match namespace {
                Namespace::Value => prelude::is_builtin_value(unqualified),
                Namespace::Type => prelude::is_builtin_type(unqualified),
                Namespace::Ctor => prelude::builtin_constructor(unqualified).is_some(),
            };
            return if known {
                Ok(Ref::Builtin(unqualified.to_string()))
            } else {
                Err(UnresolvedKind::Unbound)
            };
        }
        if !self.strict_qualifiers {
            let module: Vec<String> = qualifier.split('.').map(str::to_string).collect();
            return Ok(module_ref(&module, unqualified));
        }
        let scopes = scopes.ok_or(UnresolvedKind::UnknownQualifier)?;
        let mut found: Vec<Vec<String>> = Vec::new();
        let mut failure = None;
        for ImportScope { module, names } in scopes {
            let known = self.import_interfaces.get(module).and_then(|slot| {
                slot.get_or_init(|| exports_of(self.registry, module))
                    .as_ref()
            });
            let exported = known.is_none_or(|iface| match namespace {
                Namespace::Value => iface.values.contains(unqualified),
                Namespace::Type => iface.types.contains(unqualified),
                Namespace::Ctor => iface
                    .constructors
                    .values()
                    .any(|vs| vs.iter().any(|v| v == unqualified)),
            });
            if !exported {
                failure.get_or_insert(UnresolvedKind::NotExported {
                    module: module.clone(),
                });
            } else if !admits(names, unqualified, namespace, known) {
                failure = Some(UnresolvedKind::LeftOut {
                    module: module.clone(),
                });
            } else if !found.contains(module) {
                found.push(module.clone());
            }
        }
        match found.as_slice() {
            [module] => Ok(module_ref(module, unqualified)),
            [] => Err(failure.expect("a qualifier has at least one import")),
            _ => Err(UnresolvedKind::Ambiguous(found)),
        }
    }
}

/// What `module` exports, or `None` if nothing says so.
fn exports_of(registry: Option<&dyn ModuleRegistry>, module: &[String]) -> Option<ModuleInterface> {
    let library = || prelude::library_exports(module).cloned();
    if module == ["Prelude"] {
        return library();
    }
    // The registry comes first: the one of the engine's own queries shows every
    // declaration of a library module.
    registry.and_then(|r| r.exports(module)).or_else(library)
}

/// Why a name didn't resolve -- callers (see `resolve/*.rs`) turn this into the
/// right `CanonErrorKind` variant, since the *kind* of name (variable vs.
/// constructor vs. type) determines which `CanonErrorKind` applies but the
/// lookup logic above is identical either way.
pub enum UnresolvedKind {
    Unbound,
    UnknownQualifier,
    Ambiguous(Vec<Vec<String>>),
    NotExported { module: Vec<String> },
    /// The module exports the name, but the import's list leaves it out.
    LeftOut { module: Vec<String> },
    /// The name is under the qualifier of the derived data family, and its
    /// type has no instance of the family.
    NoDerivedInstance { reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Registry {
        lookups: Cell<usize>,
        interface: RefCell<Option<ModuleInterface>>,
    }
    impl ModuleRegistry for Registry {
        fn exports(&self, _: &[String]) -> Option<ModuleInterface> {
            self.lookups.set(self.lookups.get() + 1);
            self.interface.borrow().clone()
        }
    }

    #[test]
    fn export_snapshot_preserves_namespaces_aliases_and_visibility_across_passes() {
        let module = knot_syntax::parse("module Main where\nimport Library as A\nimport qualified Library as B\nresult = A.value\n").unwrap();
        let registry = Registry {
            lookups: Cell::new(0),
            interface: RefCell::new(Some(ModuleInterface {
                values: ["value".into()].into(),
                types: ["Thing".into()].into(),
                constructors: [("Thing".into(), vec!["Make".into()])].into(),
                ..Default::default()
            })),
        };
        let mut env = Env::for_module(&module.imports, Some(&registry));
        let imported = |name: &str| Ref::Imported {
            module: vec!["Library".into()],
            name: name.into(),
        };
        assert_eq!(env.resolve_value("A.value").ok(), Some(imported("value")));
        assert_eq!(env.resolve_value("B.value").ok(), Some(imported("value")));
        assert_eq!(env.resolve_type("A.Thing").ok(), Some(imported("Thing")));
        assert_eq!(env.resolve_ctor("B.Make").ok().unwrap().0, imported("Make"));
        assert!(matches!(
            env.resolve_value("A.hidden"),
            Err(UnresolvedKind::NotExported { .. })
        ));
        assert!(matches!(
            env.resolve_value("A.Thing"),
            Err(UnresolvedKind::NotExported { .. })
        ));
        assert!(matches!(
            env.resolve_type("B.value"),
            Err(UnresolvedKind::NotExported { .. })
        ));
        assert!(matches!(
            env.resolve_ctor("A.Hidden"),
            Err(UnresolvedKind::NotExported { .. })
        ));
        assert!(matches!(
            env.resolve_value("Other.value"),
            Err(UnresolvedKind::UnknownQualifier)
        ));
        env.declare_top_level_value("value");
        assert_eq!(
            env.resolve_value("value").ok(),
            Some(Ref::TopLevel("value".into()))
        );
        assert_eq!(
            registry.lookups.get(),
            1,
            "aliases and qualified uses share one export fetch"
        );

        registry.interface.borrow_mut().as_mut().unwrap().values = ["next".into()].into();
        let next = Env::for_module(&module.imports, Some(&registry));
        assert!(matches!(
            next.resolve_value("A.value"),
            Err(UnresolvedKind::NotExported { .. })
        ));
        assert_eq!(next.resolve_value("B.next").ok(), Some(imported("next")));
        assert_eq!(env.resolve_value("A.value").ok(), Some(imported("value")));
        assert_eq!(
            registry.lookups.get(),
            2,
            "a new resolution pass fetches a new snapshot"
        );
    }

    #[test]
    fn qualified_imports_fetch_exports_only_when_used() {
        let module = knot_syntax::parse("module Main where\nimport qualified Library as A\nimport qualified Library as B\nimport qualified Unused\nresult = A.value\n").unwrap();
        let registry = Registry {
            lookups: Cell::new(0),
            interface: RefCell::new(Some(ModuleInterface {
                values: ["value".into()].into(),
                ..Default::default()
            })),
        };
        let env = Env::for_module(&module.imports, Some(&registry));
        assert_eq!(registry.lookups.get(), 0);
        assert!(matches!(
            env.resolve_value("Other.value"),
            Err(UnresolvedKind::UnknownQualifier)
        ));
        assert_eq!(registry.lookups.get(), 0);
        assert!(env.resolve_value("A.value").is_ok());
        assert!(env.resolve_value("B.value").is_ok());
        assert!(matches!(
            env.resolve_value("A.hidden"),
            Err(UnresolvedKind::NotExported { .. })
        ));
        assert_eq!(
            registry.lookups.get(),
            1,
            "unused imports need no export table"
        );
    }

    #[test]
    fn unknown_export_snapshot_retains_permissive_import_resolution() {
        let module = knot_syntax::parse("module Main where\nimport Library as A\nimport qualified Library as B\nresult = A.value\n").unwrap();
        let registry = Registry {
            lookups: Cell::new(0),
            interface: RefCell::new(None),
        };
        let env = Env::for_module(&module.imports, Some(&registry));
        assert!(env.resolve_value("A.value").is_ok());
        assert!(env.resolve_type("B.Thing").is_ok());
        assert!(env.resolve_ctor("A.Make").is_ok());
        assert!(env.resolve_value("value").is_ok());
        assert!(matches!(
            env.resolve_value("Other.value"),
            Err(UnresolvedKind::UnknownQualifier)
        ));
        assert_eq!(registry.lookups.get(), 1);
    }

    fn library(name: &str) -> Ref {
        Ref::Imported {
            module: vec!["Library".into()],
            name: name.into(),
        }
    }

    /// Resolves `check` in a module with the given imports. `Library` exports
    /// `value`, `map`, and a type `Thing` with the constructor `Make`.
    fn with_imports(imports: &str, check: impl FnOnce(Env)) {
        let source = format!("module Main where\n{imports}\nresult = 1\n");
        let module = knot_syntax::parse(&source).unwrap();
        let registry = Registry {
            lookups: Cell::new(0),
            interface: RefCell::new(Some(ModuleInterface {
                values: ["value".into(), "map".into()].into(),
                types: ["Thing".into()].into(),
                constructors: [("Thing".into(), vec!["Make".into()])].into(),
                ..Default::default()
            })),
        };
        check(Env::for_module(&module.imports, Some(&registry)));
    }

    #[test]
    fn an_import_list_limits_both_forms_of_a_name() {
        with_imports("import Library (value, Thing)", |env| {
            assert_eq!(env.resolve_value("value").ok(), Some(library("value")));
            assert_eq!(env.resolve_value("Library.value").ok(), Some(library("value")));
            assert_eq!(env.resolve_value("map").ok(), Some(Ref::Builtin("map".into())));
            assert!(matches!(
                env.resolve_value("Library.map"),
                Err(UnresolvedKind::LeftOut { .. })
            ));
            assert_eq!(env.resolve_type("Thing").ok(), Some(library("Thing")));
            assert!(env.resolve_ctor("Make").is_err());
        });
        with_imports("import Library (Thing(..))", |env| {
            assert_eq!(env.resolve_ctor("Make").ok().unwrap().0, library("Make"));
            assert!(env.resolve_value("value").is_err());
        });
        with_imports("import Library hiding (map, Thing(..))", |env| {
            assert_eq!(env.resolve_value("value").ok(), Some(library("value")));
            assert_eq!(env.resolve_value("map").ok(), Some(Ref::Builtin("map".into())));
            assert!(env.resolve_type("Thing").is_err());
            assert!(env.resolve_ctor("Library.Make").is_err());
        });
    }

    #[test]
    fn a_name_from_an_import_and_the_prelude_is_ambiguous_until_it_is_defined() {
        with_imports("import Library", |mut env| {
            let Err(UnresolvedKind::Ambiguous(modules)) = env.resolve_value("map") else {
                panic!("map comes from Library and the Prelude")
            };
            assert_eq!(modules, [vec!["Library".to_string()], vec!["Prelude".to_string()]]);
            assert_eq!(env.resolve_value("Library.map").ok(), Some(library("map")));
            env.declare_top_level_value("map");
            assert_eq!(env.resolve_value("map").ok(), Some(Ref::TopLevel("map".into())));
        });
        with_imports("import qualified Library", |env| {
            assert_eq!(env.resolve_value("map").ok(), Some(Ref::Builtin("map".into())));
            assert!(env.resolve_value("value").is_err());
        });
    }

    #[test]
    fn imports_may_share_a_qualifier() {
        with_imports("import qualified Library as L\nimport Library as L (value)", |env| {
            assert_eq!(env.resolve_value("L.map").ok(), Some(library("map")));
            assert_eq!(env.resolve_value("L.value").ok(), Some(library("value")));
        });
        with_imports("import qualified Library as L\nimport qualified Other as L", |env| {
            assert!(matches!(
                env.resolve_value("L.value"),
                Err(UnresolvedKind::Ambiguous(_))
            ));
        });
    }

    #[test]
    fn an_import_of_the_prelude_replaces_the_implicit_one() {
        with_imports("import Prelude hiding (map)\nimport Library", |env| {
            assert_eq!(env.resolve_value("map").ok(), Some(library("map")));
            assert_eq!(env.resolve_value("filter").ok(), Some(Ref::Builtin("filter".into())));
            assert_eq!(
                env.resolve_value("Prelude.map").ok(),
                Some(Ref::Builtin("map".into()))
            );
        });
        with_imports("import Prelude (filter)", |env| {
            assert!(env.resolve_value("map").is_err());
        });
        with_imports("import qualified Prelude as P", |env| {
            assert_eq!(env.resolve_value("P.map").ok(), Some(Ref::Builtin("map".into())));
            assert_eq!(env.resolve_value("map").ok(), Some(Ref::Builtin("map".into())));
        });
    }
}
