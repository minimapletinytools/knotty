//! Record declarations: which nominal types are records, their constructor
//! and their fields in declaration order (spec §5.4).
//!
//! The table holds each field's declared type, so a field type can be built
//! in any type arena without the constructor's scheme. An imported record is
//! present when the import exposes its constructor.

use std::collections::HashMap;
use std::sync::OnceLock;

use knot_canonical::ast::{CDecl, CType, Ref};
use knot_syntax::span::Spanned;

use crate::constrain::decl::instantiate_flexible;
use crate::modules::CheckedInterface;
use crate::ty::Structure;
use crate::var::{Substitution, TypeVarId};

#[derive(Debug, Clone, PartialEq)]
pub struct RecordInfo {
    /// The record's type.
    pub ty: Ref,
    /// Its single constructor.
    pub ctor: Ref,
    /// The type's parameters.
    pub params: Vec<String>,
    /// Field names and declared types, in declaration order.
    pub fields: Vec<(String, CType)>,
}

impl RecordInfo {
    pub fn index(&self, field: &str) -> Option<usize> {
        self.fields.iter().position(|(name, _)| name == field)
    }

    pub fn field_names(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(|(name, _)| name.as_str())
    }

    /// The type of every field when the record's type has arguments `args`.
    pub fn field_types(&self, sub: &mut Substitution, args: &[TypeVarId]) -> Vec<TypeVarId> {
        let mut vars: HashMap<String, TypeVarId> =
            self.params.iter().cloned().zip(args.iter().copied()).collect();
        self.fields
            .iter()
            .map(|(_, ty)| instantiate_flexible(sub, ty, &mut vars))
            .collect()
    }

    /// The records one type declaration makes, if it is a record.
    fn of_decl(decl: &CDecl, own: impl Fn(&str) -> Ref) -> Option<Self> {
        let CDecl::TypeDecl(name, params, variants, _, Some(names)) = decl else {
            return None;
        };
        let (ctor, types) = variants.first()?;
        Some(Self {
            ty: own(name),
            ctor: own(ctor),
            params: params.clone(),
            fields: names.iter().cloned().zip(types.iter().cloned()).collect(),
        })
    }
}

/// Every record a module can see, by type and by constructor.
#[derive(Debug, Clone, Default)]
pub struct RecordTable {
    by_type: HashMap<Ref, RecordInfo>,
    type_of_ctor: HashMap<Ref, Ref>,
}

impl RecordTable {
    /// The Prelude's records.
    pub fn builtin() -> &'static Self {
        static TABLE: OnceLock<RecordTable> = OnceLock::new();
        TABLE.get_or_init(|| {
            let prelude = knot_canonical::canonicalize_library("Prelude")
                .unwrap_or_else(|errors| panic!("Prelude.knot doesn't canonicalize: {errors:?}"));
            let mut table = Self::default();
            for decl in &prelude.decls {
                if let Some(info) = RecordInfo::of_decl(&decl.node, |n| Ref::Builtin(n.into())) {
                    table.insert(info);
                }
            }
            table
        })
    }

    /// The Prelude's records, the records `imports` expose and the records
    /// `decls` declare. `own` makes the reference for a name declared here.
    pub fn for_module(
        decls: &[Spanned<CDecl>],
        imports: &[&CheckedInterface],
        own: impl Fn(&str) -> Ref,
    ) -> Self {
        let mut table = Self::builtin().clone();
        for interface in imports {
            for info in &interface.records {
                table.insert(info.clone());
            }
        }
        for decl in decls {
            if let Some(info) = RecordInfo::of_decl(&decl.node, &own) {
                table.insert(info);
            }
        }
        table
    }

    fn insert(&mut self, info: RecordInfo) {
        self.type_of_ctor.insert(info.ctor.clone(), info.ty.clone());
        self.by_type.insert(info.ty.clone(), info);
    }

    pub fn of_type(&self, ty: &Ref) -> Option<&RecordInfo> {
        self.by_type.get(ty)
    }

    pub fn of_ctor(&self, ctor: &Ref) -> Option<&RecordInfo> {
        self.by_type.get(self.type_of_ctor.get(ctor)?)
    }

    pub fn iter(&self) -> impl Iterator<Item = &RecordInfo> {
        self.by_type.values()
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
        let info = self.of_type(&head)?;
        Some((info, info.field_types(sub, &args)))
    }

    /// The record `ty` is, read without changing `sub`.
    pub fn of_value(&self, sub: &Substitution, ty: TypeVarId) -> Option<&RecordInfo> {
        match sub.head_normal_readonly(ty)? {
            Structure::App(head, _) => self.of_type(&head),
            _ => None,
        }
    }

    /// The type of field `field` of the record `ty` is.
    pub fn field_of(
        &self,
        sub: &mut Substitution,
        ty: TypeVarId,
        field: &str,
    ) -> Option<TypeVarId> {
        let (info, types) = self.fields_of(sub, ty)?;
        Some(types[info.index(field)?])
    }
}
