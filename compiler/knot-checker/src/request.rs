//! The instances of the derived data family (`knot_canonical::derived`, spec
//! §5.8) that the compiler generates, one for each data type.
//!
//! No module's declarations hold a generated instance. A module's check
//! reads what it needs of an instance from the data type's declaration, when
//! the module first needs it:
//!
//! - `RequestScope` finds the data type of a constructor or of a type, in
//!   the module being checked, in an imported module or in the Prelude. The
//!   solver takes a constructor's scheme from it, the exhaustiveness check a
//!   group of constructors, and instance resolution the class instances
//!   `Constriction (Sensitivity T) T` and `Sensitive T`.
//! - The instance of a record type is a record. A record is a few names and
//!   types, so every table of records holds the ones in scope from the
//!   start: `own_records` gives a module its own, and `exported_records`
//!   gives a module's interface the ones that its importers see.
//! - `Units` checks the three declarations of one type's instance as a
//!   program of their own, a unit, when a program that is lowered needs the
//!   instance at run time (`TypedProgram::demands`). A module's `Units`
//!   keeps each unit it has checked.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use knot_canonical::ast::{CConstraint, CDataInstance, CDecl, CType, Ref};
use knot_canonical::derived::{self, RequestType, Requests};
use knot_syntax::span::Spanned;

use crate::kind::Kind;
use crate::modules::{qualify, qualify_type};
use crate::program::TypedProgram;
use crate::record::{Hidden, RecordInfo};
use crate::ty::{Scheme, Structure};
use crate::var::{Substitution, TypeVarId};

/// The generated instances that one module can see: its own, those of the
/// modules it imports, and the Prelude's.
#[derive(Debug, Clone, Default)]
pub struct RequestScope {
    own: Option<Arc<Requests>>,
    /// The units of each imported module that declares a data type.
    imported: Arc<HashMap<Vec<String>, Arc<Units>>>,
}

/// The instance of one data type, as the module that holds a `RequestScope`
/// sees it.
#[derive(Clone, Copy)]
pub(crate) struct Found<'a> {
    requests: &'a Requests,
    ty: &'a RequestType,
    /// True if another module than the one being checked declares the
    /// type, and that module is not the Prelude.
    imported: bool,
}

/// The class instance of one data type: the dictionary's name and the
/// instance's head and context, as `InstanceTable` holds a declared relation
/// instance.
pub(crate) struct ClassInstance {
    pub head: Ref,
    pub targets: Vec<CType>,
    pub context: Vec<CConstraint>,
}

impl RequestScope {
    pub(crate) fn new(interfaces: &[&crate::modules::CheckedInterface]) -> Self {
        let imported: HashMap<_, _> = interfaces
            .iter()
            .filter_map(|i| Some((i.name.clone(), i.units.clone()?)))
            .collect();
        RequestScope {
            own: None,
            imported: Arc::new(imported),
        }
    }

    /// The scope with `own` as the instances of the module being checked.
    /// The scope also keeps the requests of a module whose data types all lack
    /// an instance: `Requests::reason` says why a type has none.
    pub(crate) fn with_own(&self, own: &Arc<Requests>) -> Self {
        RequestScope {
            own: own.declares_type().then(|| own.clone()),
            imported: self.imported.clone(),
        }
    }

    /// True if no module in scope but the Prelude has a generated instance.
    pub(crate) fn is_empty(&self) -> bool {
        self.own.as_ref().is_none_or(|own| own.is_empty())
            && self.imported.values().all(|units| units.requests().is_empty())
    }

    /// The units of `module`, if it is an imported module or a module of the
    /// library that declares a data type. Those of the Prelude are
    /// `crate::prelude::units`.
    pub(crate) fn units(&self, module: &[String]) -> Option<&Arc<Units>> {
        self.imported.get(module).or_else(|| crate::prelude::library_units(module))
    }

    /// The record that the instance of each record type of the module being
    /// checked is.
    pub(crate) fn own_records(&self) -> Vec<RecordInfo> {
        self.own.as_deref().map(|own| records(own, false)).unwrap_or_default()
    }

    /// The requests of the module that `r` names a type or constructor of,
    /// and whether `r` names it as an imported module's.
    fn module(&self, r: &Ref) -> Option<(&Requests, bool)> {
        match r {
            Ref::TopLevel(_) => Some((self.own.as_deref()?, false)),
            Ref::Builtin(_) => Some((&knot_canonical::prelude::prelude().requests, false)),
            Ref::Imported { module, .. } => {
                let requests = match self.imported.get(module) {
                    Some(units) => units.requests(),
                    None => knot_canonical::prelude::library_requests(module)?,
                };
                Some((requests, true))
            }
            Ref::Local(_) | Ref::Unresolved(_) => None,
        }
    }

    /// The instance of the data type `ty`, if `ty` is a data type that has a
    /// generated instance.
    pub(crate) fn of_type(&self, ty: &Ref) -> Option<Found<'_>> {
        let (requests, imported) = self.module(ty)?;
        let name = match ty {
            Ref::TopLevel(name) | Ref::Builtin(name) | Ref::Imported { name, .. } => name,
            _ => return None,
        };
        Some(Found {
            requests,
            ty: requests.get(name)?,
            imported,
        })
    }

    /// The instance that declares the constructor `ctor`, if `ctor` is a
    /// constructor of a generated instance.
    pub(crate) fn of_ctor(&self, ctor: &Ref) -> Option<Found<'_>> {
        let name = match ctor {
            Ref::TopLevel(name) | Ref::Builtin(name) | Ref::Imported { name, .. } => name,
            _ => return None,
        };
        let derived::Qualified::Derived { module, ty, ctor: constructor } = derived::parse(name)?
        else {
            return None;
        };
        let (requests, imported) = self.module(ctor)?;
        if !requests.module().iter().map(String::as_str).eq(module) {
            return None;
        }
        let ty = requests.get(ty)?;
        ty.constructor(constructor)?;
        Some(Found { requests, ty, imported })
    }

    /// The class instance that the relation `interface` on `args` can only
    /// be: `Constriction (Sensitivity (T ..)) y` gives the instance of `T`,
    /// if `T` has one.
    pub(crate) fn class_instance(
        &self,
        sub: &mut Substitution,
        interface: &str,
        args: &[TypeVarId],
    ) -> Option<ClassInstance> {
        if !derived::is_class(interface) {
            return None;
        }
        let [request, _] = args else { return None };
        let Some(Structure::App(family, inner) | Structure::Ctor(family, inner)) =
            sub.head_normal(*request)
        else {
            return None;
        };
        if !derived::improves(interface, &family) {
            return None;
        }
        let [requested] = inner.as_slice() else { return None };
        let Some(Structure::App(ty, _) | Structure::Ctor(ty, _)) = sub.head_normal(*requested)
        else {
            return None;
        };
        Some(self.of_type(&ty)?.class_instance())
    }

    /// Returns the context of the generated instance `interface ty`, where
    /// `interface` is `Sensitive`, as `InstanceEntry::requires` holds a
    /// context:
    ///
    /// | `interface` and `ty` | Result |
    /// | --- | --- |
    /// | `Sensitive`, and a data type with a generated instance of the family | the context of its `Sensitive` instance |
    /// | `Sensitive`, and a data type without one | the reason that it has none |
    /// | any other | `None` |
    pub(crate) fn sensitive_instance(
        &self,
        interface: &str,
        ty: &Ref,
    ) -> Option<Result<Vec<(usize, String)>, String>> {
        if !derived::is_sensitive(interface) {
            return None;
        }
        if let Some(found) = self.of_type(ty) {
            let used = found.ty.used_params();
            let params = found.ty.params.iter().enumerate();
            return Some(Ok(params
                .filter(|(_, param)| used.contains(param))
                .map(|(position, _)| (position, interface.to_string()))
                .collect()));
        }
        let name = match ty {
            Ref::TopLevel(name) | Ref::Builtin(name) | Ref::Imported { name, .. } => name,
            _ => return None,
        };
        let (requests, _) = self.module(ty)?;
        Some(Err(requests.reason(name)?.to_string()))
    }
}

impl<'a> Found<'a> {
    fn data_instance(&self) -> &'a CDataInstance {
        let declaration = self.requests.data_instance(&self.ty.name);
        let CDecl::DataInstance(instance) = &declaration.expect("a type of the requests").node
        else {
            unreachable!("`Requests::data_instance` gives a data instance")
        };
        instance
    }

    /// The reference to `r`, a reference of the module that declares the
    /// type, in the module being checked.
    fn seen(&self, r: &Ref) -> Ref {
        if self.imported {
            qualify(r, self.requests.module())
        } else {
            r.clone()
        }
    }

    fn seen_type(&self, ty: &CType) -> CType {
        if self.imported {
            qualify_type(ty, self.requests.module())
        } else {
            ty.clone()
        }
    }

    /// The data instance, with every reference as the module being checked
    /// names it.
    pub(crate) fn data(&self) -> CDataInstance {
        let instance = self.data_instance();
        CDataInstance {
            family: instance.family.clone(),
            args: instance.args.iter().map(|t| self.seen_type(t)).collect(),
            variants: instance
                .variants
                .iter()
                .map(|(ctor, fields)| {
                    (ctor.clone(), fields.iter().map(|t| self.seen_type(t)).collect())
                })
                .collect(),
            fields: instance.fields.clone(),
        }
    }

    /// The class instance `Constriction (Sensitivity (T ..)) (T ..)`.
    pub(crate) fn class_instance(&self) -> ClassInstance {
        let declaration = self.requests.class_instance(&self.ty.name);
        let CDecl::Instance(instance) = &declaration.expect("a type of the requests").node
        else {
            unreachable!("`Requests::class_instance` gives a class instance")
        };
        let head = crate::interface::relation::dictionary_head(
            &instance.interface,
            &instance.targets,
        );
        let Ref::TopLevel(name) = head else {
            unreachable!("a relation's dictionary has a name of its own")
        };
        ClassInstance {
            head: self.seen(&self.requests.own(&name)),
            targets: instance.targets.iter().map(|t| self.seen_type(t)).collect(),
            context: instance
                .constraints
                .iter()
                .map(|c| CConstraint {
                    interface: c.interface.clone(),
                    args: c.args.iter().map(|t| self.seen_type(t)).collect(),
                })
                .collect(),
        }
    }

    /// The scheme of the constructor `ctor` of the instance, built in `sub`.
    pub(crate) fn scheme(&self, sub: &mut Substitution, ctor: &Ref) -> Option<Scheme> {
        let name = match ctor {
            Ref::TopLevel(name) | Ref::Builtin(name) | Ref::Imported { name, .. } => name,
            _ => return None,
        };
        let data = self.data();
        let (_, fields) = data.variants.iter().find(|(c, _)| c == name)?;
        Some(crate::constrain::decl::constructor_scheme(sub, &data.result(), fields))
    }

    /// The constructors of the instance, each with its arity.
    pub(crate) fn group(&self) -> Vec<(Ref, usize)> {
        self.data_instance()
            .variants
            .iter()
            .map(|(ctor, fields)| (self.seen(&self.requests.own(ctor)), fields.len()))
            .collect()
    }

    /// The record that the instance of a record type is, with every field
    /// in scope.
    fn record(&self) -> Option<RecordInfo> {
        let data = self.data_instance();
        let names = data.fields.as_ref()?;
        let (ctor, types) = data.variants.first()?;
        Some(RecordInfo {
            ty: data.family.clone(),
            head: Some(data.args.iter().map(|t| self.seen_type(t)).collect()),
            ctor: self.seen(&self.requests.own(ctor)),
            params: data.params(),
            fields: names.iter().cloned().zip(types.iter().map(|t| self.seen_type(t))).collect(),
            hidden: HashMap::new(),
        })
    }
}

/// A function that gives the record that the instance of each record type of
/// `requests` is, as the module of `requests` names it or, if `imported`, as
/// a module that imports it does.
fn records(requests: &Requests, imported: bool) -> Vec<RecordInfo> {
    let types = requests.types().iter().filter(|ty| ty.fields.is_some());
    types.filter_map(|ty| Found { requests, ty, imported }.record()).collect()
}

/// A function that gives the record that the instance of each record type of
/// the Prelude is.
pub(crate) fn prelude_records() -> Vec<RecordInfo> {
    records(&knot_canonical::prelude::prelude().requests, false)
}

/// A function that gives the record that the instance of each record type of
/// `requests` is, as a module that imports the module of `requests` names
/// it. Each record marks the fields that `exports` does not hold: the
/// instance of a type exports the fields that the type does.
pub(crate) fn exported_records(
    requests: &Requests,
    exports: &knot_canonical::env::ModuleInterface,
) -> Vec<RecordInfo> {
    let mut records = records(requests, true);
    for info in &mut records {
        let exported = exports.fields.get(&info.type_name());
        info.hidden = info
            .fields
            .iter()
            .map(|(field, _)| field)
            .filter(|field| !exported.is_some_and(|fields| fields.contains(field)))
            .map(|field| (field.clone(), Hidden::NotExported))
            .collect();
    }
    records
}

/// The units of one module: the generated instance of each of its data
/// types, checked as a program of its own when a caller first asks for it.
///
/// A unit is a function of the module's checked program alone, so the units
/// live as long as that program and no longer: a module that is checked
/// again gets new `Units`.
///
/// The code of a unit is code of the module: lowering gives its expressions
/// the module's revision. A module's check numbers its nodes from the
/// bottom, so each unit numbers its own from a range at the top, the range
/// of the first data type the highest. The size of a range comes from the
/// type's declaration (`unit_nodes`), so the numbers depend on the module's
/// data types alone, and not on which units a program demands or in which
/// order.
pub struct Units {
    module: Vec<String>,
    /// The revision of the module's checked program.
    revision: crate::program::ModuleRevisionId,
    /// The first node number that the module's check did not use.
    free_nodes: u32,
    is_prelude: bool,
    requests: Arc<Requests>,
    /// The kind of every type that the module can name.
    kinds: Arc<HashMap<Ref, Kind>>,
    /// The instances that the module can see.
    table: Arc<crate::interface::instance::InstanceTable>,
    /// For each data type of `requests`, in order, the first node number
    /// above the range of its unit.
    ends: OnceLock<Vec<u32>>,
    checked: Mutex<HashMap<String, Arc<TypedProgram>>>,
}

impl std::fmt::Debug for Units {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Units").field("module", &self.module).finish_non_exhaustive()
    }
}

/// A function that gives how many node numbers the unit of `ty` gets: at
/// least as many as the check of the unit uses. The check makes one node for
/// each declaration, method, expression and pattern of the unit
/// (`knot_canonical::derived`):
///
/// | Declarations | For the type | For each constructor | For each field |
/// | --- | --- | --- | --- |
/// | the data instance and the rest of the `Constriction` instance | 13 | 13 | 42 |
/// | `combine` of the `Constriction` instance | 9 | 13, or 11 for the only constructor | 14 |
/// | the `Sensitive` instance | 12 | 2, and 2 more for one without fields | 10 |
///
/// Where the type has a `Default` instance, `materialize` matches on
/// `default`, which adds:
///
/// | Constructors of the type | For the type | For each constructor | For each field |
/// | --- | --- | --- | --- |
/// | one | 7 | 3 | 3 |
/// | more than one | 7 | 7 | 15 |
///
/// A type with `RequestType::keyed` has one constructor with one field, and
/// its methods add at most 20 nodes to the counts above.
fn unit_nodes(ty: &RequestType) -> u64 {
    let constructors = ty.variants.len() as u64;
    let fields = ty.variants.iter().map(|(_, fields)| fields.len() as u64).sum::<u64>();
    let default = match (ty.default, constructors) {
        (false, _) => 0,
        (true, 1) => 7 + 3 + 3 * fields,
        (true, _) => 7 + 7 * constructors + 15 * fields,
    };
    let fieldless = ty.variants.iter().filter(|(_, fields)| fields.is_empty()).count() as u64;
    let sensitive = 12 + 2 * constructors + 2 * fieldless + 10 * fields;
    let combine = 9 + if constructors == 1 { 11 } else { 13 * constructors } + 14 * fields;
    let keyed = if ty.keyed { 20 } else { 0 };
    13 + 13 * constructors + 42 * fields + combine + default + sensitive + keyed
}

impl Units {
    pub(crate) fn new(
        module: &[String],
        revision: crate::program::ModuleRevisionId,
        free_nodes: u32,
        is_prelude: bool,
        requests: Arc<Requests>,
        kinds: Arc<HashMap<Ref, Kind>>,
        table: Arc<crate::interface::instance::InstanceTable>,
    ) -> Self {
        Units {
            module: module.to_vec(),
            revision,
            free_nodes,
            is_prelude,
            requests,
            kinds,
            table,
            ends: OnceLock::new(),
            checked: Mutex::new(HashMap::new()),
        }
    }

    /// The node numbers of the unit for the data type `ty`: its check uses
    /// numbers of this range and no other. `None` if `ty` has no generated
    /// instance.
    ///
    /// Panics if the ranges of the module's units reach down into the
    /// numbers of the module's own check. The two together then need more
    /// than 2^32 numbers, which takes data types with more than two hundred
    /// million constructors and fields between them.
    pub fn nodes(&self, ty: &str) -> Option<std::ops::Range<u32>> {
        let types = self.requests.types();
        let index = types.iter().position(|t| t.name == ty)?;
        let ends = self.ends.get_or_init(|| {
            let mut end = u64::from(u32::MAX);
            let mut ends = Vec::with_capacity(types.len());
            for ty in types {
                ends.push(u32::try_from(end).expect("at most the first end"));
                end = end
                    .checked_sub(unit_nodes(ty))
                    .filter(|end| *end >= u64::from(self.free_nodes))
                    .expect("too many typed nodes");
            }
            ends
        });
        let end = ends[index];
        let size = u32::try_from(unit_nodes(&types[index])).expect("less than the end");
        Some(end - size..end)
    }

    /// The module whose data types the units are for.
    pub fn module(&self) -> &[String] {
        &self.module
    }

    /// The revision of the checked program of the module.
    pub fn revision(&self) -> crate::program::ModuleRevisionId {
        self.revision
    }

    /// The data types of the module that have a unit.
    pub fn requests(&self) -> &Arc<Requests> {
        &self.requests
    }

    /// The units of `module`, if `module` is this module or one that it
    /// imports.
    pub fn of_module<'a>(self: &'a Arc<Self>, module: &[String]) -> Option<&'a Arc<Units>> {
        if module == self.module {
            return Some(self);
        }
        self.table.requests.units(module)
    }

    /// The name of the dictionary of the class instance for the data type
    /// `ty` of the module: the interface and the dictionary's own name.
    pub fn dictionary(&self, ty: &str) -> (String, crate::program::GlobalName) {
        let (interface, name) = derived::dictionary_of(ty);
        let name = crate::program::GlobalName { module: self.module.clone(), name };
        (interface.to_string(), name)
    }

    /// How many units of the module have been checked.
    pub fn checked(&self) -> usize {
        self.checked.lock().expect("no panic while a unit is checked").len()
    }

    /// The unit for the data type `ty`: the checked program of the three
    /// declarations of its instance. `None` if `ty` has no generated
    /// instance. The first call for a type checks the unit, and every later
    /// call gives the same program.
    pub fn unit(&self, ty: &str) -> Option<Arc<TypedProgram>> {
        self.requests.get(ty)?;
        if let Some(unit) = self.checked.lock().expect("no panic in a check").get(ty) {
            return Some(unit.clone());
        }
        let unit = Arc::new(self.check(ty));
        let mut checked = self.checked.lock().expect("no panic in a check");
        Some(checked.entry(ty.to_string()).or_insert(unit).clone())
    }

    fn check(&self, ty: &str) -> TypedProgram {
        let request = self.requests.get(ty).expect("checked by the caller");
        let data = self.requests.data_instance(ty).expect("checked by the caller");
        let class = self.requests.class_instance(ty).expect("checked by the caller");
        let sensitive = self.requests.sensitive_instance(ty).expect("checked by the caller");
        // The data type's own declaration gives the checker the type's
        // constructors. It is the last one, and the unit's program drops it:
        // the module's program declares the type.
        let decls: Vec<Spanned<CDecl>> = vec![
            data.clone(),
            class.clone(),
            sensitive.clone(),
            request.declaration(),
        ];
        let module = knot_canonical::ast::CModule {
            name: self.module.clone(),
            exports: knot_syntax::ast::decl::Exports::All,
            imports: Vec::new(),
            decls,
            requests: Requests::none(),
        };
        let nodes = self.nodes(ty).expect("checked by the caller");
        let (mut program, next) =
            crate::check::check_unit(&module, self, nodes.start).unwrap_or_else(|report| {
                panic!(
                    "the generated instance of `{}.{ty}` does not check: {:?}",
                    self.module.join("."),
                    report.errors
                )
            });
        assert!(
            next <= nodes.end,
            "the unit of `{}.{ty}` uses {} nodes of {}",
            self.module.join("."),
            next - nodes.start,
            nodes.len()
        );
        program.canonical.decls.truncate(3);
        program.declaration_nodes.truncate(3);
        program
    }

    pub(crate) fn kinds(&self) -> &HashMap<Ref, Kind> {
        &self.kinds
    }

    pub(crate) fn table(&self) -> &Arc<crate::interface::instance::InstanceTable> {
        &self.table
    }

    pub(crate) fn is_prelude(&self) -> bool {
        self.is_prelude
    }
}

/// The units that a checked program needs at run time, in a fixed order: one
/// for each generated instance whose constructor the program names or one of
/// whose class instances one of its dictionaries is.
pub type Demands = BTreeSet<(Vec<String>, String)>;

/// The name of an environment variable that makes every checked module
/// demand the unit of each of its data types, whether or not the program
/// uses the instance. Tests set it to compare a program that has every
/// instance with one that has the instances it uses; nothing else does.
pub const EVERY_UNIT: &str = "KNOT_EVERY_SENSITIVITY_INSTANCE";

/// Whether `EVERY_UNIT` is set.
pub(crate) fn every_unit() -> bool {
    static SET: OnceLock<bool> = OnceLock::new();
    *SET.get_or_init(|| std::env::var_os(EVERY_UNIT).is_some())
}

/// The unit that declares the global `name` of `module`: the constructor
/// `Sensitivity.M.T.Con` or the dictionary of a class instance of `T`.
pub fn unit_of_global(module: &[String], name: &str) -> Option<(Vec<String>, String)> {
    if let Some(ty) = derived::type_of_dictionary(name) {
        return Some((module.to_vec(), ty.to_string()));
    }
    match derived::parse(name)? {
        derived::Qualified::Derived { ty, .. } => Some((module.to_vec(), ty.to_string())),
        _ => None,
    }
}
