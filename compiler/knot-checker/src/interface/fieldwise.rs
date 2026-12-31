//! The fieldwise `Constriction` between two records (spec §10.7).
//!
//! The compiler writes the `fits` of an instance that leaves `fits` out. The
//! generated `fits` checks field by field, in the value record's declaration
//! order, with each field pair's own `Constriction`. The compiler writes a
//! `materialize` that the instance leaves out as well: it calls `materialize`
//! of each field pair with `Just` of the current record's field. Where there
//! is no current record, it passes `Just` of the field of `default` if the
//! value record has a `Default` instance, and `Nothing` otherwise. It writes a
//! `combine` that the instance leaves out too: it returns the request record of
//! `combine` of each two field requests, or `Nothing` where one is `Nothing`. Both
//! records must have exactly the same field names, all in scope.

use knot_canonical::ast::{CDecl, CInstanceDecl, CType};
use knot_syntax::span::Spanned;

use crate::error::{TypeError, TypeErrorKind};
use crate::print::ref_name;
use crate::record::{RecordInfo, RecordTable};

/// Whether `inst` takes the fieldwise `fits`.
pub fn applies(inst: &CInstanceDecl) -> bool {
    inst.interface == "Constriction" && !inst.methods.iter().any(|m| m.name == "fits")
}

fn record_of<'a>(ty: &CType, records: &'a RecordTable) -> Option<&'a RecordInfo> {
    match ty {
        CType::Named(head, args) => records.of_written(head, args),
        _ => None,
    }
}

/// Rejects each fieldwise instance whose two types are not records with the
/// same field names.
pub fn check(decls: &[Spanned<CDecl>], records: &RecordTable) -> Vec<TypeError> {
    let mut errors = Vec::new();
    for decl in decls {
        let CDecl::Instance(inst) = &decl.node else {
            continue;
        };
        let [request, value] = inst.targets.as_slice() else {
            continue;
        };
        if !applies(inst) {
            continue;
        }
        let reason = match (record_of(request, records), record_of(value, records)) {
            (Some(request), Some(value)) => {
                let missing = |from: &RecordInfo, other: &RecordInfo| -> Vec<String> {
                    other
                        .field_names()
                        .filter(|name| from.index(name).is_none())
                        .map(str::to_string)
                        .collect()
                };
                let (in_request, in_value) = (missing(request, value), missing(value, request));
                let hidden = [request, value].into_iter().find_map(|info| {
                    let field = info.field_names().find(|f| info.hidden.contains_key(*f))?;
                    Some(format!("field {field} of {} is not in scope", ref_name(&info.ty)))
                });
                if hidden.is_none() && in_request.is_empty() && in_value.is_empty() {
                    continue;
                }
                let mut parts = Vec::new();
                if let Some(hidden) = hidden {
                    parts.push(hidden);
                }
                if !in_request.is_empty() {
                    parts.push(format!("the request has no field {}", in_request.join(", ")));
                }
                if !in_value.is_empty() {
                    parts.push(format!("the value has no field {}", in_value.join(", ")));
                }
                parts.join("; ")
            }
            _ => "an instance without `fits` needs two record types".to_string(),
        };
        errors.push(TypeError {
            span: decl.span,
            kind: TypeErrorKind::NoFieldwiseConstriction { reason },
        });
    }
    errors
}
