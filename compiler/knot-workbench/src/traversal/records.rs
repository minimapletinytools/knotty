//! Record declarations as the traversal reads them. A record value is its
//! constructor applied to its fields in declaration order; the names say
//! which constructor field a `.field`, an update or a pattern selects.
use super::*;
use knot_checker::program::TypedProgram;

#[derive(Debug)]
pub(super) struct RecordShape {
    pub ctor: GlobalName,
    /// Field names in declaration order.
    pub fields: Vec<String>,
    params: Vec<String>,
    /// The declared type of each field, as `module` refers to it.
    types: Vec<CType>,
    module: Vec<String>,
}
impl RecordShape {
    pub fn index(&self, field: &str) -> Option<usize> {
        self.fields.iter().position(|name| name == field)
    }
    /// The position in `self` of each field of `other`, when both have the
    /// same field names.
    pub fn positions_of(&self, other: &Self) -> Option<Vec<usize>> {
        if self.fields.len() != other.fields.len() {
            return None;
        }
        other.fields.iter().map(|name| self.index(name)).collect()
    }
    /// The type of every field of a record with type arguments `args`.
    fn field_types(&self, args: &[Ty]) -> Option<Vec<Ty>> {
        let arguments = self
            .params
            .iter()
            .map(String::as_str)
            .zip(args)
            .collect::<BTreeMap<_, _>>();
        self.types
            .iter()
            .map(|ty| instantiate(ty, &arguments, &self.module))
            .collect()
    }
}
fn instantiate(
    ty: &CType,
    arguments: &BTreeMap<&str, &Ty>,
    module: &[String],
) -> Option<Ty> {
    let all = |types: &[CType]| {
        types
            .iter()
            .map(|ty| instantiate(ty, arguments, module))
            .collect::<Option<Vec<_>>>()
    };
    Some(match ty {
        CType::Var(name) => (*arguments.get(name.as_str())?).clone(),
        CType::Named(name, args) => Ty::Named(type_name(&reference(name, module)), all(args)?),
        CType::VarApp(name, args) => {
            let Ty::Named(head, mut given) = (*arguments.get(name.as_str())?).clone() else {
                return None;
            };
            given.extend(all(args)?);
            Ty::Named(head, given)
        }
        CType::Fn(a, b) => Ty::Function(
            Box::new(instantiate(a, arguments, module)?),
            Box::new(instantiate(b, arguments, module)?),
        ),
        CType::Tuple(parts) => Ty::Tuple(all(parts)?),
        CType::Unit => Ty::Unit,
    })
}

/// Every record the modules of one snapshot can see, by constructor and by
/// the name `Ty` gives its type.
#[derive(Default)]
pub(super) struct RecordIndex {
    by_ctor: BTreeMap<GlobalName, Arc<RecordShape>>,
    by_type: BTreeMap<String, Arc<RecordShape>>,
}
impl RecordIndex {
    pub fn new<'a>(programs: impl IntoIterator<Item = &'a TypedProgram>) -> Self {
        let mut index = Self::default();
        for program in programs {
            for info in program.records.iter() {
                let ctor = reference(&info.ctor, &program.canonical.name);
                if index.by_ctor.contains_key(&ctor) {
                    continue;
                }
                let ty = reference(&info.ty, &program.canonical.name);
                let shape = Arc::new(RecordShape {
                    ctor: ctor.clone(),
                    fields: info.field_names().map(str::to_owned).collect(),
                    params: info.params.clone(),
                    types: info.fields.iter().map(|(_, ty)| ty.clone()).collect(),
                    module: program.canonical.name.clone(),
                });
                index.by_type.insert(type_name(&ty), shape.clone());
                index.by_ctor.insert(ctor, shape);
            }
        }
        index
    }
    pub fn of_ctor(&self, ctor: &GlobalName) -> Option<&Arc<RecordShape>> {
        self.by_ctor.get(ctor)
    }
    pub fn of_type(&self, ty: &Ty) -> Option<&Arc<RecordShape>> {
        match ty {
            Ty::Named(name, _) => self.by_type.get(name),
            _ => None,
        }
    }
    /// The type of every field of `ty`, in declaration order, if it is a record.
    pub fn field_types(&self, ty: &Ty) -> Option<Vec<Ty>> {
        let Ty::Named(_, args) = ty else {
            return None;
        };
        self.of_type(ty)?.field_types(args)
    }
    pub fn field_type(&self, ty: &Ty, field: &str) -> Option<Ty> {
        let index = self.of_type(ty)?.index(field)?;
        self.field_types(ty)?.into_iter().nth(index)
    }
}

/// The name `Ty::Named` holds for the type `name`.
pub(super) fn type_name(name: &GlobalName) -> String {
    if name.module == ["Prelude"] {
        name.name.clone()
    } else {
        format!("{}.{}", name.module.join("."), name.name)
    }
}

/// Print a construction of the record `constructor` names.
pub(super) fn construction(constructor: &str, fields: &[(&str, String)]) -> String {
    let fields = fields
        .iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect::<Vec<_>>();
    if fields.is_empty() {
        format!("{constructor} {{}}")
    } else {
        format!("{constructor} {{ {} }}", fields.join(", "))
    }
}
/// Print the `Feed` of an input: its value and its pin, a `Maybe`.
pub(super) fn feed(value: &str, pinned: &str) -> String {
    construction(
        "Prelude.Feed",
        &[("value", value.into()), ("pinned", pinned.into())],
    )
}

impl Walker<'_> {
    /// The constructor and field expressions, in declaration order, of the
    /// record construction or update at `site`. A field that an update leaves
    /// out is a projection of the updated record.
    pub(super) fn record_fields(
        &self,
        site: &Site,
    ) -> Result<(GlobalName, Vec<Site>), EditError> {
        let index = self.probes.records();
        let shape = match (&site.expr.node, &site.ty) {
            (CExpr::Record(constructor, _), _) => {
                index.of_ctor(&reference(constructor, &site.module))
            }
            (_, Some(ty)) => index.of_type(ty),
            _ => None,
        }
        .ok_or_else(|| EditError::Unsupported("record source needs a visible record type".into()))?;
        let types = site.ty.as_ref().and_then(|ty| index.field_types(ty));
        let children = shape
            .fields
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut child =
                    projections::direct(index, site, &ProjectionKind::Field(name.clone()))
                        .ok_or_else(|| EditError::Internal("record source field".into()))?;
                child.ty = types.as_ref().map(|types| types[i].clone());
                Ok(child)
            })
            .collect::<Result<_, EditError>>()?;
        Ok((shape.ctor.clone(), children))
    }

    /// Select a rule for the fields of a record from the registered product
    /// rules or, when the request is a record with the same field names, the
    /// rule that requests each field from the field of the same name.
    pub(super) fn select_record_rule(
        &mut self,
        site: &Site,
        args: &[Site],
        request: &Ty,
    ) -> Result<Option<(String, Ty)>, EditError> {
        let Some(value) = &site.ty else {
            return Ok(None);
        };
        let index = self.probes.records().clone();
        let Some(shape) = index.of_type(value) else {
            return Ok(None);
        };
        if args.is_empty() {
            return Ok(None);
        }
        let rules = self.registered_products(value);
        if !rules.is_empty() {
            if let Some(selected) = self.select_field_rule(site, args, request, &rules)? {
                return Ok(Some(selected));
            }
        }
        let Some((request_shape, positions)) = index
            .of_type(request)
            .and_then(|request| Some((request, request.positions_of(shape)?)))
        else {
            return Ok(None);
        };
        let names = (0..args.len())
            .map(|i| format!("field{i}"))
            .collect::<Vec<_>>();
        let requests = positions
            .iter()
            .map(|&i| names[i].clone())
            .collect::<Vec<_>>();
        let rule = format!(
            "\\_ request -> case request of\n  {} -> Unravel {}",
            constructor_rules::constructor_pattern(&request_shape.ctor, &names),
            group(&requests)
        );
        self.select_field_rule(site, args, request, &[rule])?
            .map(Some)
            .ok_or_else(|| {
                EditError::Check("record request requires compatible field validators".into())
            })
    }
}
