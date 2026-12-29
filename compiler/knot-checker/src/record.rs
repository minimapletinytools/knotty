//! Record declarations: which nominal types are records, their constructor
//! and their fields in declaration order (spec §5.4).
//!
//! The table holds each field's declared type, so a field type can be built
//! in any type arena without the constructor's scheme. Every record of every
//! imported module is present, and marks the fields that are not in scope.
//! A module's table shares the records of the Prelude and of the imported
//! modules with the tables of the modules checked against the same imports.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use knot_canonical::ast::{CDecl, CType, Ref};
use knot_canonical::env::admits_field;
use knot_syntax::ast::decl::Import;
use knot_syntax::span::Spanned;

use crate::constrain::decl::instantiate_flexible;
use crate::modules::CheckedInterface;
use crate::ty::Structure;
use crate::var::{Substitution, TypeVarId};

/// The reason a field is not in scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// The record's module does not export the field.
    NotExported,
    /// The module exports the field, but no import here brings it in.
    NotImported,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordInfo {
    /// The record's type, or its data family if a data instance declares it.
    pub ty: Ref,
    /// The head of the data instance that declares the record: one type per
    /// parameter of the family `ty`. `None` for a record declared with `data`.
    pub head: Option<Vec<CType>>,
    /// Its single constructor.
    pub ctor: Ref,
    /// The type's parameters, or the type variables of a data instance head.
    pub params: Vec<String>,
    /// Field names and declared types, in declaration order.
    pub fields: Vec<(String, CType)>,
    /// The fields that are not in scope in the module that holds this table.
    pub hidden: HashMap<String, Hidden>,
}

impl RecordInfo {
    /// The unqualified name of the record's type or data family: the name an
    /// import list lists the record's fields under.
    ///
    /// The fields of an instance that the compiler generated for a data type
    /// (`knot_canonical::derived`) are listed under that type's name: an
    /// import that brings in a field of the type brings in the field of its
    /// instance.
    pub fn type_name(&self) -> String {
        let ctor = crate::print::ref_name(&self.ctor);
        let ctor = match &self.ctor {
            Ref::Imported { name, .. } => name,
            _ => &ctor,
        };
        if let Some(ty) = knot_canonical::derived::type_of_ctor(ctor) {
            return ty.to_string();
        }
        let name = crate::print::ref_name(&self.ty);
        name.rsplit('.').next().unwrap_or(&name).to_string()
    }

    pub fn index(&self, field: &str) -> Option<usize> {
        self.fields.iter().position(|(name, _)| name == field)
    }

    pub fn field_names(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(|(name, _)| name.as_str())
    }

    /// The record with a mark on each exported field that none of `imports`
    /// brings in. A qualified import is enough to bring one in. The result
    /// is `record` itself where the imports bring every exported field in.
    fn hide_unimported(record: &Arc<Self>, imports: &[Import]) -> Arc<Self> {
        // The constructor belongs to the module that declares the record. A
        // data instance can be in another module than its family is, and an
        // import list names its fields under the family's name.
        let Ref::Imported { module, .. } = &record.ctor else {
            return record.clone();
        };
        let ty = &record.type_name();
        let unimported = |field: &String| {
            !record.hidden.contains_key(field)
                && !imports.iter().any(|import| {
                    import.module == *module
                        && !import.generated
                        && admits_field(&import.names, ty, field)
                })
        };
        let mut fields = record.fields.iter().map(|(field, _)| field).filter(|f| unimported(f));
        let Some(first) = fields.next() else {
            return record.clone();
        };
        let mut hidden = record.hidden.clone();
        for field in std::iter::once(first).chain(fields) {
            hidden.insert(field.clone(), Hidden::NotImported);
        }
        Arc::new(Self { hidden, ..record.as_ref().clone() })
    }

    /// The type of every field when the record's type has arguments `args`.
    pub fn field_types(&self, sub: &mut Substitution, args: &[TypeVarId]) -> Vec<TypeVarId> {
        let mut vars: HashMap<String, TypeVarId> = match &self.head {
            Some(head) => {
                let bound = crate::family::match_head(head, args, crate::family::inferred_parts(sub));
                bound.unwrap_or_default()
            }
            None => self.params.iter().cloned().zip(args.iter().copied()).collect(),
        };
        self.fields
            .iter()
            .map(|(_, ty)| instantiate_flexible(sub, ty, &mut vars))
            .collect()
    }

    /// The records one type declaration makes, if it is a record.
    fn of_decl(decl: &CDecl, own: impl Fn(&str) -> Ref) -> Option<Self> {
        let (ty, head, params, variants, names) = match decl {
            CDecl::TypeDecl(name, params, variants, _, Some(names)) => {
                (own(name), None, params.clone(), variants, names)
            }
            CDecl::DataInstance(instance) => (
                instance.family.clone(),
                Some(instance.args.clone()),
                instance.params(),
                &instance.variants,
                instance.fields.as_ref()?,
            ),
            _ => return None,
        };
        let (ctor, types) = variants.first()?;
        Some(Self {
            ty,
            head,
            ctor: own(ctor),
            params,
            fields: names.iter().cloned().zip(types.iter().cloned()).collect(),
            hidden: HashMap::new(),
        })
    }
}

/// The records of some declarations, by type and by constructor.
#[derive(Debug, Clone, Default)]
struct Records {
    /// Each record declared with `data`, by its type. A table shares a
    /// record of an imported module with the module's interface.
    by_type: HashMap<Ref, Arc<RecordInfo>>,
    /// The record data instances of each data family.
    by_family: HashMap<Ref, Vec<Arc<RecordInfo>>>,
    /// The type or family of each record constructor, and the record's
    /// position among that family's records.
    type_of_ctor: HashMap<Ref, (Ref, usize)>,
}

impl Records {
    /// The Prelude's records.
    fn builtin() -> &'static Arc<Self> {
        static RECORDS: OnceLock<Arc<Records>> = OnceLock::new();
        RECORDS.get_or_init(|| {
            let prelude = knot_canonical::canonicalize_library("Prelude")
                .unwrap_or_else(|errors| panic!("Prelude.knot doesn't canonicalize: {errors:?}"));
            let mut records = Self::default();
            for decl in &prelude.decls {
                if let Some(info) = RecordInfo::of_decl(&decl.node, |n| Ref::Builtin(n.into())) {
                    records.insert(Arc::new(info));
                }
            }
            for info in crate::request::prelude_records() {
                records.insert(Arc::new(info));
            }
            Arc::new(records)
        })
    }

    fn insert(&mut self, info: Arc<RecordInfo>) {
        if info.head.is_some() {
            let records = self.by_family.entry(info.ty.clone()).or_default();
            let known = match self.type_of_ctor.get(&info.ctor) {
                Some((ty, index)) if *ty == info.ty => Some(*index),
                _ => None,
            };
            let index = known.unwrap_or(records.len());
            self.type_of_ctor.insert(info.ctor.clone(), (info.ty.clone(), index));
            if index == records.len() {
                records.push(info);
            } else {
                records[index] = info;
            }
        } else {
            self.type_of_ctor.insert(info.ctor.clone(), (info.ty.clone(), 0));
            self.by_type.insert(info.ty.clone(), info);
        }
    }

    fn of_type(&self, ty: &Ref) -> Option<&RecordInfo> {
        self.by_type.get(ty).map(Arc::as_ref)
    }

    /// The record data instances of the data family `family`.
    fn of_family(&self, family: &Ref) -> impl Iterator<Item = &RecordInfo> {
        self.by_family.get(family).into_iter().flatten().map(Arc::as_ref)
    }

    fn of_ctor(&self, ctor: &Ref) -> Option<&RecordInfo> {
        let (ty, index) = self.type_of_ctor.get(ctor)?;
        self.by_type
            .get(ty)
            .filter(|info| info.ctor == *ctor)
            .or_else(|| self.by_family.get(ty)?.get(*index))
            .map(Arc::as_ref)
    }

    fn iter(&self) -> impl Iterator<Item = &RecordInfo> {
        self.by_type
            .values()
            .chain(self.by_family.values().flatten())
            .map(Arc::as_ref)
    }
}

/// The records of the Prelude and of a list of imported modules, as the
/// last module that asked for them sees them. Modules that are checked
/// against the same interfaces with the same import declarations, as the
/// queries of one session are, share one table of those records and do not
/// each build it.
#[derive(Debug, Default)]
pub(crate) struct ImportedRecords {
    last: Mutex<Option<(Vec<Import>, Arc<Records>)>>,
}

impl ImportedRecords {
    /// The Prelude's records and the records of the modules in
    /// `interfaces`, with the fields that `imports` brings into scope. Every
    /// call on one `ImportedRecords` gives the same `interfaces`.
    fn get(&self, imports: &[Import], interfaces: &[&CheckedInterface]) -> Arc<Records> {
        if interfaces.iter().all(|interface| interface.records.is_empty()) {
            return Records::builtin().clone();
        }
        let mut last = self.last.lock().expect("no panic while the lock is held");
        if let Some((_, records)) = last.as_ref().filter(|(known, _)| known == imports) {
            return records.clone();
        }
        let mut records = Records::builtin().as_ref().clone();
        for interface in interfaces {
            for info in &interface.records {
                records.insert(RecordInfo::hide_unimported(info, imports));
            }
        }
        let records = Arc::new(records);
        *last = Some((imports.to_vec(), records.clone()));
        records
    }
}

/// Every record a module can see, by type and by constructor.
#[derive(Debug, Clone, Default)]
pub struct RecordTable {
    /// The records of the Prelude and of the imported modules.
    imported: Arc<Records>,
    /// The records that the module declares. One of them hides a record of
    /// `imported` with the same constructor: the Prelude's own check
    /// declares the Prelude's records again.
    own: Records,
}

impl RecordTable {
    /// The Prelude's records.
    pub fn builtin() -> &'static Self {
        static TABLE: OnceLock<RecordTable> = OnceLock::new();
        TABLE.get_or_init(|| RecordTable {
            imported: Records::builtin().clone(),
            own: Records::default(),
        })
    }

    /// The Prelude's records, the records of the modules in `interfaces` and
    /// the records `decls` declare. `imports` decides which fields are in
    /// scope; the Prelude's always are, because `Prelude.name` needs no import.
    /// `own` makes the reference for a name declared here. `imported` is the
    /// table of the Prelude's and the imported records that the modules
    /// checked against `interfaces` share.
    ///
    /// The instance of the derived data family for a record type is a record
    /// that no declaration gives (`crate::request`). The Prelude's records
    /// and an interface's hold theirs, and `requests` gives the ones of the
    /// module's own types.
    pub(crate) fn for_module(
        decls: &[Spanned<CDecl>],
        imports: &[Import],
        interfaces: &[&CheckedInterface],
        imported: &ImportedRecords,
        requests: &crate::request::RequestScope,
        own: impl Fn(&str) -> Ref,
    ) -> Self {
        let mut table = RecordTable {
            imported: imported.get(imports, interfaces),
            own: Records::default(),
        };
        for decl in decls {
            if let Some(info) = RecordInfo::of_decl(&decl.node, &own) {
                table.own.insert(Arc::new(info));
            }
        }
        for info in requests.own_records() {
            table.own.insert(Arc::new(info));
        }
        table
    }

    /// The record declared with `data` whose type is `ty`. A record that a
    /// data instance declares needs the family's arguments: see `of_written`.
    pub fn of_type(&self, ty: &Ref) -> Option<&RecordInfo> {
        self.declared(ty, |records| records.of_type(ty))
    }

    /// The answer of `get` for the records that can hold what `name`, a
    /// type or a constructor, declares. The module's own records hold a name
    /// of the module, the imported records a name of another module, and
    /// either a name of the Prelude: the module's own if it is the Prelude.
    fn declared<'a>(
        &'a self,
        name: &Ref,
        get: impl Fn(&'a Records) -> Option<&'a RecordInfo>,
    ) -> Option<&'a RecordInfo> {
        match name {
            Ref::TopLevel(_) => get(&self.own),
            Ref::Imported { .. } => get(&self.imported),
            _ => get(&self.own).or_else(|| get(&self.imported)),
        }
    }

    /// The record declared with `data` whose type is `head`, or the record
    /// of the data family `head` whose head `matches` accepts. A module can
    /// declare an instance of a family of another module.
    fn of_head(&self, head: &Ref, matches: impl Fn(&[CType]) -> bool) -> Option<&RecordInfo> {
        self.of_type(head).or_else(|| {
            let mut instances = self.own.of_family(head).chain(self.imported.of_family(head));
            instances
                .find(|info| matches(info.head.as_deref().unwrap_or_default()))
        })
    }

    /// The record the written type `head args` is.
    pub fn of_written(&self, head: &Ref, args: &[CType]) -> Option<&RecordInfo> {
        self.of_head(head, |pattern| {
            crate::family::match_head(pattern, args, crate::family::written_parts).is_some()
        })
    }

    /// The record the type `head args` is, read without changing `sub`.
    fn of_application(
        &self,
        sub: &Substitution,
        head: &Ref,
        args: &[TypeVarId],
    ) -> Option<&RecordInfo> {
        self.of_head(head, |pattern| {
            crate::family::match_head(pattern, args, crate::family::inferred_parts(sub)).is_some()
        })
    }

    pub fn of_ctor(&self, ctor: &Ref) -> Option<&RecordInfo> {
        self.declared(ctor, |records| records.of_ctor(ctor))
    }

    pub fn iter(&self) -> impl Iterator<Item = &RecordInfo> {
        let imported = self.imported.iter();
        self.own
            .iter()
            .chain(imported.filter(|info| !self.own.type_of_ctor.contains_key(&info.ctor)))
    }

    /// The record `ty` is, with the type of each of its fields. `None` if
    /// `ty` is not known to be a record type.
    pub fn fields_of(
        &self,
        sub: &mut Substitution,
        ty: TypeVarId,
    ) -> Option<(&RecordInfo, Vec<TypeVarId>)> {
        let Some(Structure::App(head, args)) = sub.head_normal(ty) else {
            return None;
        };
        let info = self.of_application(sub, &head, &args)?;
        Some((info, info.field_types(sub, &args)))
    }

    /// The record `ty` is, read without changing `sub`.
    pub fn of_value(&self, sub: &Substitution, ty: TypeVarId) -> Option<&RecordInfo> {
        match sub.head_normal_readonly(ty)? {
            Structure::App(head, args) => self.of_application(sub, &head, &args),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use knot_syntax::ast::decl::ImportNames;

    /// The checks of one import scope share the table of the imported
    /// records while their import declarations are the same, and a check
    /// with other import declarations gets a table of its own, with the
    /// fields that its imports bring into scope.
    #[test]
    fn checks_share_the_imported_records_of_the_same_import_declarations() {
        let source = "module Shapes where\ndata Size = Size { width :: Float }\n";
        let raw = knot_syntax::parse(source).unwrap();
        let canonical = knot_canonical::canonicalize_module(&raw, None).unwrap();
        let program = crate::check::check_program(&canonical).unwrap();
        let interface = CheckedInterface::from_program(&program, &raw).unwrap();
        let import = |names| Import {
            module: vec!["Shapes".to_string()],
            qualified: false,
            alias: None,
            names,
            generated: false,
            span: knot_syntax::span::Span::new(0, 0),
        };
        let (all, none) = ([import(ImportNames::All)], [import(ImportNames::Only(Vec::new()))]);
        let shared = ImportedRecords::default();
        let hidden = |records: &Records| -> Vec<_> {
            let mut hidden: Vec<_> = records.iter().map(|info| info.hidden.clone()).collect();
            hidden.sort_by_key(|fields| fields.len());
            hidden
        };
        let not_imported = HashMap::from([("width".to_string(), Hidden::NotImported)]);

        let first = shared.get(&all, &[&interface]);
        // The record `Size` and the record that its `Sensitivity` instance is.
        assert_eq!(first.iter().count(), Records::builtin().iter().count() + 2);
        assert!(first.iter().all(|info| info.hidden.is_empty()));
        assert!(Arc::ptr_eq(&first, &shared.get(&all, &[&interface])));

        let second = shared.get(&none, &[&interface]);
        assert_eq!(hidden(&second)[second.iter().count() - 2..], [not_imported.clone(), not_imported]);
        assert!(first.iter().all(|info| info.hidden.is_empty()));
        assert!(hidden(&shared.get(&all, &[&interface])).iter().all(HashMap::is_empty));
    }
}
