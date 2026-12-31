//! The derived data family (spec §5.8, unravel-design.md §5): the one data
//! family whose instances the compiler declares for every data type, and
//! whose constructors a program names under a reserved qualifier.
//!
//! `FAMILY` is the only place that names the family. Everything else in the
//! compiler asks this module.
//!
//! **Names.** The constructor `Int` of the Prelude's instance for a built-in
//! type is `Sensitivity.Int`. The Prelude's instance for a tuple has two
//! constructors, and their names hold the tuple's size:
//! `Sensitivity.Tuple2.Tuple2` and `Sensitivity.Tuple2.Any` for a pair. The constructor `Circle` of the instance that the
//! compiler generates for the type `Shape` of module `Drawing` is
//! `Sensitivity.Drawing.Shape.Circle`. That dotted spelling is the
//! constructor's name in every later stage, so no constructor of an instance
//! can collide with a constructor of a type, and no unqualified name reaches
//! one. No module has such a name: `is_reserved_module` says which module
//! names the qualifier takes.
//!
//! **Generation.** `analyse` decides which data types of a module have an
//! instance. `Requests` holds those types, and makes each of the three
//! declarations of one type's instance, the data instance, its
//! `Constriction` instance and its `Sensitive` instance, when a caller
//! first asks for it (`Requests::data_instance`, `Requests::class_instance`,
//! `Requests::sensitive_instance`). No module's declarations hold them: the
//! checker reads them from there when a program names a constructor of the
//! instance or needs one of the class instances, and checks the three
//! declarations of one type as a unit of their own
//! (`knot_checker::request`). Each declaration has the span of the data
//! type's declaration, so a diagnostic about one points at source that the
//! user wrote.
//!
//! **Classes.** `Constriction` (`CLASS`) says whether a value fits a request.
//! `Sensitive` (`SENSITIVE`) builds a request from a value or from nothing, so
//! code for every type `a` can build a request for an `a`. Only the Prelude
//! and the compiler declare the instances of the two classes for a type of
//! the family (`owns_instance`).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use knot_syntax::span::{Span, Spanned};

use crate::ast::{
    CConstraint, CDataInstance, CDecl, CExpr, CFnDef, CInstanceDecl, CPattern, CType, Ref,
};

/// The name of the derived data family, and the root of its qualifier.
pub const FAMILY: &str = "Sensitivity";

/// The constructor that every generated instance adds: it accepts every value
/// of the type.
pub const WILDCARD: &str = "Any";

/// The class that relates an instance of the family to its type.
const CLASS: &str = "Constriction";

/// The class that builds a request of the family for a type: `METHOD_EXACT`
/// gives the request that one value fits, and `METHOD_ANY` the request that
/// every value fits. This is the only place that names the class.
pub const SENSITIVE: &str = "Sensitive";

/// The method of `SENSITIVE` that takes a value to the request that only that
/// value fits.
const METHOD_EXACT: &str = "exactly";
const METHOD_IS_EXACT: &str = "isExact";

/// The method of `SENSITIVE` that is the request that every value fits.
const METHOD_ANY: &str = "anything";

/// True for an instance that only the compiler and the Prelude declare: an
/// instance of `CLASS` whose first type is an application of the family, or
/// any instance of `SENSITIVE`. The checker relies on this to learn the second
/// type of a `CLASS` constraint from the first (`improves`), and to find the
/// `SENSITIVE` instance of a data type in the type's declaration.
pub fn owns_instance(interface: &str, targets: &[CType]) -> bool {
    interface == SENSITIVE
        || interface == CLASS
            && matches!(targets.first(), Some(CType::Named(head, _)) if *head == family_ref())
}

/// The text of the error for an instance that `owns_instance` reserves.
pub fn reserved_instance(interface: &str) -> String {
    if interface == SENSITIVE {
        format!(
            "the compiler and the Prelude declare every `{SENSITIVE}` instance, one for each \
             {FAMILY} instance, so a module cannot declare one"
        )
    } else {
        format!(
            "the compiler declares every `{interface} ({FAMILY} ...)` instance, one for each \
             {FAMILY} instance, so a module cannot declare one"
        )
    }
}

/// True if `interface` is the class that builds a request of the family.
pub fn is_sensitive(interface: &str) -> bool {
    interface == SENSITIVE
}

/// Whether `interface` is the class that every instance of the family has an
/// instance of.
pub fn is_class(interface: &str) -> bool {
    interface == CLASS
}

/// True if `head` is the family and `interface` the class that relates its
/// requests to their values. A constraint `Constriction (Sensitivity x) y`
/// whose `y` does not mention the family holds only for `x ~ y`: every
/// instance that `owns_instance` reserves has that form, and any other
/// instance that matches has a `y` that holds `Sensitivity x`. The checker's
/// `Solver::improvable` lists those instances.
pub fn improves(interface: &str, head: &Ref) -> bool {
    interface == CLASS && *head == family_ref()
}

/// For a constraint that a context states: the text of an error if no
/// instance can ever meet it. `Constriction (Sensitivity x) y`, with a `y`
/// that does not mention the family, holds only where `x` and `y` are one
/// type (`improves`), and a context is stated for all types of its variables.
pub fn unmeetable(interface: &str, args: &[CType]) -> Option<String> {
    fn mentions_family(ty: &CType) -> bool {
        match ty {
            CType::Named(head, args) => *head == family_ref() || args.iter().any(mentions_family),
            CType::VarApp(_, args) | CType::Tuple(args) => args.iter().any(mentions_family),
            CType::Fn(from, to) => mentions_family(from) || mentions_family(to),
            CType::Var(_) | CType::Unit => false,
        }
    }
    let [CType::Named(head, inner), value] = args else { return None };
    let [requested] = inner.as_slice() else { return None };
    if !improves(interface, head) || mentions_family(value) || requested == value {
        return None;
    }
    Some(format!(
        "the context `{interface} ({FAMILY} {}) {}` can never hold: a request of the type \
         `{FAMILY} t` is a request for a value of the type `t` alone",
        show(requested, true),
        show(value, true),
    ))
}

/// The reference to the derived data family, which the Prelude declares.
pub fn family_ref() -> Ref {
    Ref::Builtin(FAMILY.to_string())
}

/// Whether a module of this name would hide the family's qualifier: the name
/// is the family's, or starts with it.
pub fn is_reserved_module(name: &[String]) -> bool {
    name.first().is_some_and(|first| first == FAMILY)
}

/// The name of constructor `ctor` of the Prelude's instance for a built-in
/// type: `Sensitivity.Int`.
pub fn builtin_name(ctor: &str) -> String {
    format!("{FAMILY}.{ctor}")
}

/// The name of constructor `ctor` of the Prelude's instance for a tuple of
/// `size` elements: `Sensitivity.Tuple2.Any`. A generated name has three
/// segments or more after the family (`derived_name`), so a type of a module
/// named `Tuple2` has no constructor of this name.
pub fn tuple_name(size: usize, ctor: &str) -> String {
    format!("{FAMILY}.Tuple{size}.{ctor}")
}

/// The name of the constructor of the Prelude's instance for a tuple of
/// `size` elements that holds one request for each element:
/// `Sensitivity.Tuple2.Tuple2`.
pub fn tuple_parts_name(size: usize) -> String {
    tuple_name(size, &format!("Tuple{size}"))
}

/// The one constructor of the Prelude's instance for functions, or for `IO`
/// if `io` is true.
pub fn opaque_name(io: bool) -> String {
    builtin_name(if io { "IO.Opaque" } else { "Function.Opaque" })
}

/// The name of constructor `ctor` of the instance generated for type `ty` of
/// `module`: `Sensitivity.Drawing.Shape.Circle`.
pub fn derived_name(module: &[String], ty: &str, ctor: &str) -> String {
    format!("{FAMILY}.{}.{ty}.{ctor}", module.join("."))
}

/// What a name under the family's qualifier names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Qualified<'a> {
    /// `Sensitivity.Int` or `Sensitivity.Tuple2.Any`: a constructor of the
    /// Prelude's instance for a built-in type, if the Prelude declares one
    /// of this name. Holds the one or two segments after the family.
    Builtin(&'a str),
    /// `Sensitivity.M.T.Con`: a constructor of the instance generated for the
    /// type `ty` of `module`.
    Derived {
        module: Vec<&'a str>,
        ty: &'a str,
        ctor: &'a str,
    },
}

/// Reads `name` as a name under the family's qualifier. `None` for every
/// other name.
pub fn parse(name: &str) -> Option<Qualified<'_>> {
    let rest = name.strip_prefix(FAMILY)?.strip_prefix('.')?;
    let segments: Vec<&str> = rest.split('.').collect();
    Some(match segments.as_slice() {
        [_] | [_, _] => Qualified::Builtin(rest),
        [module @ .., ty, ctor] => Qualified::Derived {
            module: module.to_vec(),
            ty,
            ctor,
        },
        [] => return None,
    })
}

/// The type whose generated instance declares the constructor `name`, or
/// `None` if `name` is not a constructor of a generated instance.
pub fn type_of_ctor(name: &str) -> Option<&str> {
    match parse(name)? {
        Qualified::Derived { ty, .. } => Some(ty),
        _ => None,
    }
}

/// The constructor of the type that the generated constructor `name` is a
/// request for: `Circle` for `Sensitivity.Drawing.Shape.Circle`.
pub fn ctor_of_type(name: &str) -> Option<&str> {
    match parse(name)? {
        Qualified::Derived { ctor, .. } => Some(ctor),
        _ => None,
    }
}

/// A data type that `generate` reads.
pub struct DataType<'a> {
    pub name: &'a str,
    pub params: &'a [String],
    pub variants: &'a [(String, Vec<CType>)],
    /// The field names of a record's constructor.
    pub fields: Option<&'a [String]>,
    /// The span of the declaration, which the generated declarations take.
    pub span: Span,
}

/// The class whose instance gives the value that `materialize` of a request
/// starts from where there is no current value.
pub const DEFAULT: &str = "Default";

/// What `generate` knows about the module and about every other one.
pub struct Scope<'a> {
    /// The reference to a type or constructor that the module declares.
    pub own: &'a dyn Fn(&str) -> Ref,
    /// Whether a type the module does not generate an instance for has an
    /// instance of the family: a type of another module, or a type whose
    /// instance the module's source declares. The error says why it has none.
    pub foreign: &'a dyn Fn(&Ref) -> Result<(), String>,
    /// Whether tuples of this many elements have an instance. Zero asks
    /// about `()`.
    pub tuple: &'a dyn Fn(usize) -> bool,
    /// A function that takes a type that has an instance and that the module
    /// generates none for, and returns the positions of the type's parameters
    /// that `RequestType::sensitive` holds. It returns none for a type whose
    /// instance the Prelude's source declares.
    pub sensitive: &'a dyn Fn(&Ref) -> Vec<usize>,
}

/// A data type that has an instance of the family, with its type variables
/// and constructors as the module that declares it names them.
#[derive(Debug)]
pub struct RequestType {
    pub name: String,
    pub params: Vec<String>,
    pub variants: Vec<(String, Vec<CType>)>,
    /// The field names of a record's constructor.
    pub fields: Option<Vec<String>>,
    /// The span of the declaration, which the generated declarations take.
    pub span: Span,
    /// Whether the module that declares the type gives it a `Default`
    /// instance with no context: an `instance Default (T a ..)`, or a
    /// `deriving (Default)` on a type with no parameters. `materialize` then
    /// starts from `default` where there is no current value.
    pub default: bool,
    /// The type parameters whose `Sensitive a` instance the `Constriction`
    /// instance of the type takes in its context (`sensitive_params`).
    pub sensitive: Vec<String>,
    /// True if the type has an instance of `KEYED`. The one entry of
    /// `variants` is then `ENTRIES` with the list of the entries, and not a
    /// constructor of the type.
    pub keyed: bool,
    data: OnceLock<Spanned<CDecl>>,
    class: OnceLock<Spanned<CDecl>>,
    sensitive_class: OnceLock<Spanned<CDecl>>,
}

impl RequestType {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: String,
        params: Vec<String>,
        variants: Vec<(String, Vec<CType>)>,
        fields: Option<Vec<String>>,
        span: Span,
        default: bool,
        sensitive: Vec<String>,
        keyed: bool,
    ) -> Self {
        RequestType {
            name,
            params,
            variants,
            fields,
            span,
            default,
            sensitive,
            keyed,
            data: OnceLock::new(),
            class: OnceLock::new(),
            sensitive_class: OnceLock::new(),
        }
    }

    /// The `data` declaration of the type, without its `deriving` clause.
    pub fn declaration(&self) -> Spanned<CDecl> {
        Spanned::new(
            self.span,
            CDecl::TypeDecl(
                self.name.clone(),
                self.params.clone(),
                self.variants.clone(),
                Vec::new(),
                self.fields.clone(),
            ),
        )
    }

    /// The arity and the field names of the constructor `ctor` of the
    /// instance: the request for the constructor `ctor` of the type, or the
    /// constructor that accepts every value.
    pub fn constructor(&self, ctor: &str) -> Option<(usize, Option<Vec<String>>)> {
        if ctor == WILDCARD {
            return Some((0, None));
        }
        let index = self.variants.iter().position(|(name, _)| name == ctor)?;
        // Only the first constructor of a record has the fields.
        let fields = self.fields.clone().filter(|_| index == 0);
        Some((self.variants[index].1.len(), fields))
    }

    /// The type parameters that a field mentions, in declaration order: each
    /// class instance has one context constraint for each.
    pub fn used_params(&self) -> Vec<String> {
        used_params(&self.params, &self.variants)
    }

    /// The positions among the type's parameters of the ones in `sensitive`.
    pub fn sensitive_positions(&self) -> Vec<usize> {
        let positions = self.params.iter().enumerate();
        positions.filter(|(_, p)| self.sensitive.contains(p)).map(|(i, _)| i).collect()
    }
}

/// The data types of one module that have an instance of the family, and the
/// reason for each one that has none.
///
/// The declarations of an instance name the module's own types and
/// constructors as the module does: `Ref::TopLevel`, or `Ref::Builtin` in the
/// Prelude.
#[derive(Debug)]
pub struct Requests {
    module: Vec<String>,
    /// True for the Prelude, whose own names are `Ref::Builtin`.
    builtin: bool,
    types: Vec<RequestType>,
    underived: Vec<(String, String)>,
}

impl PartialEq for Requests {
    fn eq(&self, other: &Self) -> bool {
        let key = |t: &RequestType| {
            (
                t.name.clone(),
                t.params.clone(),
                t.variants.clone(),
                t.fields.clone(),
                t.span,
                t.default,
                t.sensitive.clone(),
                t.keyed,
            )
        };
        self.module == other.module
            && self.builtin == other.builtin
            && self.underived == other.underived
            && self.types.iter().map(key).eq(other.types.iter().map(key))
    }
}

impl Requests {
    pub fn new(
        module: &[String],
        builtin: bool,
        types: Vec<RequestType>,
        mut underived: Vec<(String, String)>,
    ) -> Self {
        underived.sort();
        Requests {
            module: module.to_vec(),
            builtin,
            types,
            underived,
        }
    }

    /// The requests of a module that declares no data type.
    pub fn none() -> Arc<Requests> {
        static NONE: OnceLock<Arc<Requests>> = OnceLock::new();
        NONE.get_or_init(|| Arc::new(Requests::new(&[], false, Vec::new(), Vec::new())))
            .clone()
    }

    /// The module that declares the types.
    pub fn module(&self) -> &[String] {
        &self.module
    }

    /// True if no type of the module has an instance.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// True if the module declares a data type, with an instance or without.
    pub fn declares_type(&self) -> bool {
        !self.types.is_empty() || !self.underived.is_empty()
    }

    /// The types that have an instance, in declaration order.
    pub fn types(&self) -> &[RequestType] {
        &self.types
    }

    /// The type `name`, if it has an instance.
    pub fn get(&self, name: &str) -> Option<&RequestType> {
        self.types.iter().find(|t| t.name == name)
    }

    /// Each data type of the module that has no instance, with the reason.
    pub fn underived(&self) -> &[(String, String)] {
        &self.underived
    }

    /// Why the type `name` has no instance, if the module declares it and it
    /// has none.
    pub fn reason(&self, name: &str) -> Option<&str> {
        self.underived
            .iter()
            .find(|(ty, _)| ty == name)
            .map(|(_, reason)| reason.as_str())
    }

    /// The reference to a type or constructor that the module declares, as
    /// the module names it.
    pub fn own(&self, name: &str) -> Ref {
        if self.builtin {
            Ref::Builtin(name.to_string())
        } else {
            Ref::TopLevel(name.to_string())
        }
    }

    /// The declaration `data instance Sensitivity (T a b) = ..` for the type
    /// `name`. The first call for a type makes it.
    pub fn data_instance(&self, name: &str) -> Option<&Spanned<CDecl>> {
        let ty = self.get(name)?;
        Some(ty.data.get_or_init(|| Spanned::new(ty.span, data_instance(ty, self))))
    }

    /// The declaration `instance .. => Constriction (Sensitivity (T a b))
    /// (T a b)` for the type `name`. The first call for a type makes it.
    pub fn class_instance(&self, name: &str) -> Option<&Spanned<CDecl>> {
        let ty = self.get(name)?;
        Some(ty.class.get_or_init(|| Spanned::new(ty.span, class_instance(ty, self))))
    }

    /// The declaration `instance .. => Sensitive (T a b)` for the type
    /// `name`. The first call for a type makes it.
    pub fn sensitive_instance(&self, name: &str) -> Option<&Spanned<CDecl>> {
        let ty = self.get(name)?;
        Some(ty.sensitive_class.get_or_init(|| Spanned::new(ty.span, sensitive_instance(ty, self))))
    }
}

/// The name of the dictionary of a class instance for the type `ty`, in the
/// module that declares `ty`: `targets` are the two types of an instance
/// `Constriction (Sensitivity (T a b)) (T a b)`, or the one type of an
/// instance `Sensitive (T a b)`. The two dictionaries of one type have one
/// name, each under its own interface. The checker gives a dictionary this
/// name where it resolves the instance and where it checks the instance's
/// declaration, and reads the type back with `type_of_dictionary`.
pub fn dictionary_name(interface: &str, targets: &[CType]) -> Option<String> {
    let requested = match targets {
        [CType::Named(family, inner), _] if improves(interface, family) => {
            let [requested] = inner.as_slice() else { return None };
            requested
        }
        [requested] if interface == SENSITIVE => requested,
        _ => return None,
    };
    let CType::Named(Ref::TopLevel(ty) | Ref::Builtin(ty), args) = requested else {
        return None;
    };
    args.iter().all(|a| matches!(a, CType::Var(_))).then(|| format!("{DICTIONARY}{ty}"))
}

/// The reference to the dictionary of the `SENSITIVE` instance for the type
/// `ty`, as the module that names the type `ty` names it (`dictionary_name`).
/// `None` for every other interface.
pub fn sensitive_dictionary(interface: &str, ty: &Ref) -> Option<Ref> {
    if interface != SENSITIVE {
        return None;
    }
    let name = |ty: &str| format!("{DICTIONARY}{ty}");
    match ty {
        Ref::TopLevel(ty) => Some(Ref::TopLevel(name(ty))),
        Ref::Builtin(ty) => Some(Ref::Builtin(name(ty))),
        Ref::Imported { module, name: ty } => {
            Some(Ref::Imported { module: module.clone(), name: name(ty) })
        }
        Ref::Local(_) | Ref::Unresolved(_) => None,
    }
}

/// The interface and the name of the dictionary of the `CLASS` instance for
/// the type `ty` (`dictionary_name`).
pub fn dictionary_of(ty: &str) -> (&'static str, String) {
    (CLASS, format!("{DICTIONARY}{ty}"))
}

/// The type whose class instances have the dictionary `name`
/// (`dictionary_name`).
pub fn type_of_dictionary(name: &str) -> Option<&str> {
    name.strip_prefix(DICTIONARY)
}

/// The class of the collections of the library whose request is a request for
/// the list of their entries. The Prelude declares it.
pub const KEYED: &str = "Keyed";
/// The constructor of the request for a type with an instance of `KEYED`:
/// `Sensitivity.Map.Map.Entries`.
pub const ENTRIES: &str = "Entries";
const METHOD_ENTRIES: &str = "entriesOf";
const METHOD_FROM_ENTRIES: &str = "fromEntries";

/// The prefix of the name of the dictionary of a class instance.
const DICTIONARY: &str = "$request:";

/// `ty` as source text. `atom` parenthesizes an application.
fn show(ty: &CType, atom: bool) -> String {
    let wrap = |text: String, compound: bool| {
        if atom && compound {
            format!("({text})")
        } else {
            text
        }
    };
    let name = |r: &Ref| match r {
        Ref::Local(n) | Ref::TopLevel(n) | Ref::Builtin(n) | Ref::Unresolved(n) => n.clone(),
        Ref::Imported { module, name } => format!("{}.{name}", module.join(".")),
    };
    let apply = |head: String, args: &[CType]| {
        let mut text = head;
        for a in args {
            text.push(' ');
            text.push_str(&show(a, true));
        }
        wrap(text, !args.is_empty())
    };
    match ty {
        CType::Var(v) => v.clone(),
        CType::Unit => "()".to_string(),
        CType::Named(r, args) => apply(name(r), args),
        CType::VarApp(v, args) => apply(v.clone(), args),
        CType::Tuple(elems) => {
            let parts: Vec<_> = elems.iter().map(|e| show(e, false)).collect();
            format!("({})", parts.join(", "))
        }
        CType::Fn(a, b) => wrap(format!("{} -> {}", show(a, true), show(b, false)), true),
    }
}

/// True for a function type and for `IO a`. The request for a value of such a
/// type is `Opaque` (`opaque_name`), whatever types it is built from.
pub fn is_opaque(ty: &CType) -> bool {
    match ty {
        CType::Fn(..) => true,
        CType::Named(Ref::Builtin(name), _) => name == "IO",
        _ => false,
    }
}

/// Why the family has no instance at the field type `ty`, or `None` if it has
/// one. `local` holds each type of the module that may still get a generated
/// instance, and `failed` each one that gets none.
fn field_problem(
    ty: &CType,
    scope: &Scope,
    local: &HashMap<Ref, usize>,
    failed: &HashMap<Ref, String>,
) -> Option<String> {
    let all = |args: &[CType]| {
        args.iter()
            .find_map(|a| field_problem(a, scope, local, failed))
    };
    match ty {
        // The Prelude's instance of an opaque type needs none for a type
        // inside it.
        CType::Var(_) | CType::Fn(..) => None,
        ty if is_opaque(ty) => None,
        CType::VarApp(v, _) => Some(format!(
            "`{}` applies the type variable `{v}`",
            show(ty, false)
        )),
        CType::Unit => (!(scope.tuple)(0)).then(|| format!("`()` has no {FAMILY} instance")),
        CType::Tuple(elems) => {
            if (scope.tuple)(elems.len()) {
                all(elems)
            } else {
                Some(format!(
                    "a tuple of {} elements has no {FAMILY} instance",
                    elems.len()
                ))
            }
        }
        CType::Named(r, args) => {
            if let Some(reason) = failed.get(r) {
                // The whole reason, down to the field that no instance can
                // hold.
                return Some(format!(
                    "`{}` has no {FAMILY} instance: {reason}",
                    show(&CType::Named(r.clone(), Vec::new()), false)
                ));
            }
            if !local.contains_key(r) {
                if let Err(reason) = (scope.foreign)(r) {
                    return Some(reason);
                }
            }
            all(args)
        }
    }
}

/// Which of `types`, the data types of one module, have an instance of the
/// family: one answer for each type, in order, and the reason for each type
/// that has none.
///
/// A type has an instance unless one of its fields has a type with no
/// instance, or one of its constructors is named `Any`. Types may refer to
/// one another: the types that have an instance are the largest set in which
/// every field of every type has one.
pub fn analyse(types: &[DataType], scope: &Scope) -> (Vec<bool>, Vec<(String, String)>) {
    let own_type = |name: &str| (scope.own)(name);
    let mut local: HashMap<Ref, usize> = HashMap::new();
    let mut failed: HashMap<Ref, String> = HashMap::new();
    let mut underived: Vec<(String, String)> = Vec::new();
    let mut fail = |index: usize,
                    reason: String,
                    local: &mut HashMap<Ref, usize>,
                    failed: &mut HashMap<Ref, String>| {
        let r = own_type(types[index].name);
        local.remove(&r);
        failed.insert(r, reason.clone());
        underived.push((types[index].name.to_string(), reason));
    };
    for (index, ty) in types.iter().enumerate() {
        let r = own_type(ty.name);
        // The module's source declares the instance of a built-in type.
        if (scope.foreign)(&r).is_ok() {
            continue;
        }
        if ty.variants.is_empty() {
            let reason = format!("`{}` is an opaque type", ty.name);
            fail(index, reason, &mut local, &mut failed);
        } else if ty.variants.iter().any(|(ctor, _)| ctor == WILDCARD) {
            let reason = format!(
                "`{}` has a constructor named `{WILDCARD}`, which is the name of the \
                 constructor that a {FAMILY} instance adds",
                ty.name
            );
            fail(index, reason, &mut local, &mut failed);
        } else {
            local.insert(r, index);
        }
    }
    loop {
        let mut newly_failed = Vec::new();
        for (index, ty) in types.iter().enumerate() {
            if !local.contains_key(&own_type(ty.name)) {
                continue;
            }
            let problem = ty.variants.iter().find_map(|(ctor, fields)| {
                fields.iter().find_map(|field| {
                    field_problem(field, scope, &local, &failed).map(|why| {
                        format!(
                            "the constructor `{ctor}` of `{}` has a field of type `{}`: {why}",
                            ty.name,
                            show(field, false)
                        )
                    })
                })
            });
            if let Some(reason) = problem {
                newly_failed.push((index, reason));
            }
        }
        if newly_failed.is_empty() {
            break;
        }
        for (index, reason) in newly_failed {
            fail(index, reason, &mut local, &mut failed);
        }
    }
    let eligible = types
        .iter()
        .map(|ty| local.contains_key(&own_type(ty.name)))
        .collect();
    (eligible, underived)
}

/// Returns, for each of `types`, the data types of one module, the type
/// parameters whose `Sensitive a` instance the `Constriction` instance of the
/// type takes in its context. `eligible` says which types have an instance
/// (`analyse`); a type without one gets no parameter.
///
/// The Prelude's `Constriction` instance of a tuple takes `Sensitive` of each
/// element in its context, because `materialize` of the request `Any` of a
/// tuple calls `materialize anything` for each element. A generated
/// `Constriction` instance therefore takes `Sensitive` of these parameters:
///
/// - each parameter that a field holds in a tuple
/// - each parameter that a field gives to a type whose own instance takes
///   `Sensitive` at that position
///
/// Types may refer to one another, so the function returns the smallest sets
/// that satisfy both rules. A parameter anywhere under a tuple counts, except
/// inside an opaque type (`is_opaque`), whether or not the instance of the
/// tuple's element uses it.
pub fn sensitive_params(types: &[DataType], eligible: &[bool], scope: &Scope) -> Vec<Vec<String>> {
    fn every_var(ty: &CType, out: &mut Vec<String>) {
        match ty {
            ty if is_opaque(ty) => {}
            CType::Var(v) => {
                if !out.contains(v) {
                    out.push(v.clone());
                }
            }
            CType::VarApp(_, args) | CType::Named(_, args) | CType::Tuple(args) => {
                args.iter().for_each(|a| every_var(a, out))
            }
            CType::Fn(..) | CType::Unit => {}
        }
    }
    fn collect(ty: &CType, positions: &dyn Fn(&Ref) -> Vec<usize>, out: &mut Vec<String>) {
        match ty {
            CType::Tuple(_) => every_var(ty, out),
            CType::Named(r, args) => {
                let sensitive = positions(r);
                for (index, arg) in args.iter().enumerate() {
                    if sensitive.contains(&index) {
                        every_var(arg, out);
                    } else {
                        collect(arg, positions, out);
                    }
                }
            }
            CType::Var(_) | CType::VarApp(..) | CType::Fn(..) | CType::Unit => {}
        }
    }
    let own: HashMap<Ref, usize> = types
        .iter()
        .enumerate()
        .filter(|(index, _)| eligible[*index])
        .map(|(index, ty)| ((scope.own)(ty.name), index))
        .collect();
    let mut found: Vec<Vec<String>> = vec![Vec::new(); types.len()];
    loop {
        let mut changed = false;
        for (index, ty) in types.iter().enumerate() {
            if !eligible[index] {
                continue;
            }
            let positions = |r: &Ref| match own.get(r) {
                Some(&other) => {
                    let params = types[other].params.iter().enumerate();
                    params.filter(|(_, p)| found[other].contains(p)).map(|(i, _)| i).collect()
                }
                None => (scope.sensitive)(r),
            };
            let mut vars = Vec::new();
            for (_, fields) in ty.variants {
                fields.iter().for_each(|field| collect(field, &positions, &mut vars));
            }
            // Declaration order, as `used_params` gives the others.
            let vars: Vec<String> =
                ty.params.iter().filter(|p| vars.contains(p)).cloned().collect();
            if vars != found[index] {
                found[index] = vars;
                changed = true;
            }
        }
        if !changed {
            return found;
        }
    }
}

/// The family applied to `ty`.
fn request(ty: CType) -> CType {
    CType::Named(family_ref(), vec![ty])
}

/// The type `T a b` of the data type `ty`.
fn applied(ty: &RequestType, scope: &Requests) -> CType {
    CType::Named(
        scope.own(&ty.name),
        ty.params.iter().cloned().map(CType::Var).collect(),
    )
}

/// `data instance Sensitivity (T a b) = Con (Sensitivity f) .. | .. | Any`.
fn data_instance(ty: &RequestType, scope: &Requests) -> CDecl {
    let name = |ctor: &str| derived_name(&scope.module, &ty.name, ctor);
    let mut variants: Vec<(String, Vec<CType>)> = ty
        .variants
        .iter()
        .map(|(ctor, fields)| (name(ctor), fields.iter().cloned().map(request).collect()))
        .collect();
    // The record constructor stays first: a record's fields are those of its
    // first constructor.
    variants.push((name(WILDCARD), Vec::new()));
    CDecl::DataInstance(CDataInstance {
        family: family_ref(),
        args: vec![applied(ty, scope)],
        variants,
        fields: ty.fields.clone(),
    })
}

/// The type parameters of a data type that a field mentions, in declaration
/// order. A mention inside an opaque type (`is_opaque`) does not count: the
/// request for the opaque type holds no request for it.
fn used_params(params: &[String], variants: &[(String, Vec<CType>)]) -> Vec<String> {
    fn mentions(ty: &CType, var: &str) -> bool {
        match ty {
            ty if is_opaque(ty) => false,
            CType::Var(v) => v == var,
            CType::VarApp(v, args) => v == var || args.iter().any(|a| mentions(a, var)),
            CType::Named(_, args) | CType::Tuple(args) => args.iter().any(|a| mentions(a, var)),
            CType::Fn(..) | CType::Unit => false,
        }
    }
    params
        .iter()
        .filter(|p| {
            variants
                .iter()
                .any(|(_, fields)| fields.iter().any(|f| mentions(f, p)))
        })
        .cloned()
        .collect()
}

/// Builds the expressions and patterns of one generated declaration. Every
/// node has the span of the data type's declaration.
struct Build {
    span: Span,
}

impl Build {
    /// The conjunction of `checks` with `&&`: `True` if there are none.
    fn all(&self, checks: Vec<Spanned<CExpr>>) -> Spanned<CExpr> {
        let and = |rest, check| {
            let op = Ref::Builtin("&&".to_string());
            self.at(CExpr::BinOp(op, Arc::new(check), Arc::new(rest)))
        };
        checks.into_iter().rev().reduce(and).unwrap_or_else(|| self.prelude_ctor("True"))
    }

    fn at<T>(&self, node: T) -> Spanned<T> {
        Spanned::new(self.span, node)
    }

    fn expr(&self, node: CExpr) -> Arc<Spanned<CExpr>> {
        Arc::new(self.at(node))
    }

    fn local(&self, name: &str) -> Spanned<CExpr> {
        self.at(CExpr::Var(Ref::Local(name.to_string())))
    }

    fn prelude_ctor(&self, name: &str) -> Spanned<CExpr> {
        self.at(CExpr::Ctor(Ref::Builtin(name.to_string())))
    }

    /// `method argument ..`, for a method of the class.
    fn call(&self, method: &str, args: Vec<Spanned<CExpr>>) -> Spanned<CExpr> {
        let head = self.at(CExpr::Var(Ref::Builtin(method.to_string())));
        self.apply(head, args)
    }

    /// `combine @(Sensitivity field) @field first second`. The type of
    /// `combine` does not name the type of the value, so the call gives it.
    fn combine(&self, field: &CType, first: &str, second: &str) -> Spanned<CExpr> {
        let head = self.at(CExpr::TypeApp(
            self.expr(CExpr::Var(Ref::Builtin("combine".to_string()))),
            vec![self.at(request(field.clone())), self.at(field.clone())],
        ));
        self.apply(head, vec![self.local(first), self.local(second)])
    }

    fn apply(&self, head: Spanned<CExpr>, args: Vec<Spanned<CExpr>>) -> Spanned<CExpr> {
        args.into_iter().fold(head, |f, arg| {
            self.at(CExpr::App(Arc::new(f), Arc::new(arg)))
        })
    }

    fn case(
        &self,
        scrutinee: Spanned<CExpr>,
        arms: Vec<(Spanned<CPattern>, Spanned<CExpr>)>,
    ) -> Spanned<CExpr> {
        self.at(CExpr::Case(Arc::new(scrutinee), arms))
    }

    fn ctor_pattern(&self, ctor: Ref, binders: &[String]) -> Spanned<CPattern> {
        let slots = binders
            .iter()
            .map(|b| self.at(CPattern::Var(b.clone())))
            .collect();
        self.at(CPattern::Ctor(ctor, slots))
    }

    fn method(&self, name: &str, params: &[&str], body: Spanned<CExpr>) -> CFnDef {
        CFnDef {
            name: name.to_string(),
            signature: None,
            params: params
                .iter()
                .map(|p| self.at(CPattern::Var(p.to_string())))
                .collect(),
            body,
            annotations: Vec::new(),
        }
    }
}

/// `instance (Constriction (Sensitivity a) a, ..) =>
///    Constriction (Sensitivity (T a ..)) (T a ..)`.
///
/// `fits` returns `True` for `Any` and every value, and for the request for
/// a constructor and a value built with that constructor whose fields fit.
///
/// `materialize request current` returns:
///
/// | request | `current` | result |
/// |---|---|---|
/// | `Any` | `Just value` | `Just value` |
/// | `Any` | `Nothing` | `Just default` where `RequestType::default` says that the type has a `Default` instance with no context, and `Nothing` otherwise |
/// | a constructor | `Just` of a value built with that constructor | the constructor applied to `materialize` of each field's request with `Just` of the field's value |
/// | a constructor | `Just` of a value built with another constructor, or `Nothing`, where `RequestType::default` is true and `default` is built with the constructor of the request | the constructor applied to `materialize` of each field's request with `Just` of the field of `default` |
/// | a constructor | `Just` of a value built with another constructor, or `Nothing`, in every other case | the constructor applied to `materialize` of each field's request with `Nothing` |
///
/// The result for a constructor is `Nothing` where `materialize` returns
/// `Nothing` for a field. `materialize` matches on `default` itself and does
/// not call itself for it, so it ends where neither the current value nor
/// `default` has the constructor of the request.
///
/// `combine_method` describes `combine`.
fn class_instance(ty: &RequestType, scope: &Requests) -> CDecl {
    let b = Build { span: ty.span };
    let request_ctor = |ctor: &str| scope.own(&derived_name(&scope.module, &ty.name, ctor));
    let value_ctor = |ctor: &str| scope.own(ctor);
    let names = |prefix: &str, count: usize| -> Vec<String> {
        (0..count).map(|i| format!("{prefix}{i}")).collect()
    };
    let any_arm = |result: Spanned<CExpr>| (b.ctor_pattern(request_ctor(WILDCARD), &[]), result);

    if ty.keyed {
        return relation_instance(ty, scope, keyed_methods(&b, ty, scope));
    }

    // fits request actual = case request of
    //   Any -> True
    //   Con r0 r1 -> case actual of
    //     Con a0 a1 -> fits r0 a0 && fits r1 a1
    //     _ -> False
    let mut fits_arms = Vec::new();
    for (ctor, fields) in &ty.variants {
        let requests = names("r", fields.len());
        let actuals = names("a", fields.len());
        let checks: Vec<_> = requests
            .iter()
            .zip(&actuals)
            .map(|(r, a)| b.call("fits", vec![b.local(r), b.local(a)]))
            .collect();
        let mut inner = vec![(b.ctor_pattern(value_ctor(ctor), &actuals), b.all(checks))];
        if ty.variants.len() > 1 {
            inner.push((b.at(CPattern::Wildcard(None)), b.prelude_ctor("False")));
        }
        fits_arms.push((
            b.ctor_pattern(request_ctor(ctor), &requests),
            b.case(b.local("actual"), inner),
        ));
    }
    fits_arms.push(any_arm(b.prelude_ctor("True")));
    let fits = b.method(
        "fits",
        &["request", "actual"],
        b.case(b.local("request"), fits_arms),
    );

    // materialize request current = case request of
    //   Any -> case current of
    //     Nothing -> Just default
    //     _ -> current
    //   Con r0 r1 -> case current of
    //     Just (Con c0 c1) -> case materialize r0 (Just c0) of
    //       Nothing -> Nothing
    //       Just a0 -> case materialize r1 (Just c1) of
    //         Nothing -> Nothing
    //         Just a1 -> Just (Con a0 a1)
    //     _ -> case default of
    //       Con c0 c1 -> the same as for `Just (Con c0 c1)`
    //       _ -> case materialize r0 Nothing of
    //         Nothing -> Nothing
    //         Just a0 -> case materialize r1 Nothing of
    //           Nothing -> Nothing
    //           Just a1 -> Just (Con a0 a1)
    //
    // A constructor with no field has `Con -> Just Con`. The `case` on
    // `default` has no second arm where the type has one constructor. A type
    // with no `Default` instance has `Any -> current`, and the second arm of
    // the `case` on `default` in place of that `case`.
    let nothing = || b.prelude_ctor("Nothing");
    let just = |value: Spanned<CExpr>| {
        b.at(CExpr::App(b.expr(b.prelude_ctor("Just").node), Arc::new(value)))
    };
    let default = || b.at(CExpr::Var(Ref::Builtin("default".to_string())));
    let nothing_pattern = || b.ctor_pattern(Ref::Builtin("Nothing".to_string()), &[]);
    let mut materialize_arms = Vec::new();
    for (ctor, fields) in &ty.variants {
        let requests = names("r", fields.len());
        let currents = names("c", fields.len());
        let actuals = names("a", fields.len());
        // The constructor applied to `materialize` of each field's request,
        // with `Just` of the local `c0`, `c1`, .. for the field where
        // `current` is true and with `Nothing` where it is false.
        let fieldwise = |current: bool| {
            let built = b.apply(
                b.at(CExpr::Ctor(value_ctor(ctor))),
                actuals.iter().map(|a| b.local(a)).collect(),
            );
            let mut body = just(built);
            for ((r, c), a) in requests.iter().zip(&currents).zip(&actuals).rev() {
                let field = if current { just(b.local(c)) } else { nothing() };
                body = b.case(
                    b.call("materialize", vec![b.local(r), field]),
                    vec![
                        (nothing_pattern(), nothing()),
                        (
                            b.ctor_pattern(
                                Ref::Builtin("Just".to_string()),
                                std::slice::from_ref(a),
                            ),
                            body,
                        ),
                    ],
                );
            }
            body
        };
        let body = if fields.is_empty() {
            fieldwise(false)
        } else {
            let same = b.at(CPattern::Ctor(
                Ref::Builtin("Just".to_string()),
                vec![b.ctor_pattern(value_ctor(ctor), &currents)],
            ));
            let fresh = if ty.default {
                let mut arms = vec![(b.ctor_pattern(value_ctor(ctor), &currents), fieldwise(true))];
                if ty.variants.len() > 1 {
                    arms.push((b.at(CPattern::Wildcard(None)), fieldwise(false)));
                }
                b.case(default(), arms)
            } else {
                fieldwise(false)
            };
            b.case(
                b.local("current"),
                vec![(same, fieldwise(true)), (b.at(CPattern::Wildcard(None)), fresh)],
            )
        };
        materialize_arms.push((b.ctor_pattern(request_ctor(ctor), &requests), body));
    }
    materialize_arms.push(any_arm(if ty.default {
        b.case(
            b.local("current"),
            vec![
                (nothing_pattern(), just(default())),
                (b.at(CPattern::Wildcard(None)), b.local("current")),
            ],
        )
    } else {
        b.local("current")
    }));
    let materialize = b.method(
        "materialize",
        &["request", "current"],
        b.case(b.local("request"), materialize_arms),
    );

    relation_instance(ty, scope, vec![fits, materialize, combine_method(&b, ty, scope)])
}

/// The method `combine` of the `Constriction` instance of `ty`. It returns:
///
/// | the two requests | result |
/// |---|---|
/// | `Any` and a request | `Just` the request |
/// | two requests with one constructor | `Just` the constructor applied to `combine` of the two requests for each field, or `Nothing` where `combine` returns `Nothing` for a field |
/// | two requests with different constructors | `Nothing` |
///
/// ```text
/// combine first second = case first of
///   Con r0 r1 -> case second of
///     Con s0 s1 -> case combine r0 s0 of
///       Nothing -> Nothing
///       Just c0 -> case combine r1 s1 of
///         Nothing -> Nothing
///         Just c1 -> Just (Con c0 c1)
///     Any -> Just first
///     _ -> Nothing
///   Any -> Just second
/// ```
///
/// The method of a type with `RequestType::keyed` has the same form: its one
/// constructor is `Entries`, and its field the list of the entries.
fn combine_method(b: &Build, ty: &RequestType, scope: &Requests) -> CFnDef {
    let request_ctor = |ctor: &str| scope.own(&derived_name(&scope.module, &ty.name, ctor));
    let names = |prefix: &str, count: usize| -> Vec<String> {
        (0..count).map(|i| format!("{prefix}{i}")).collect()
    };
    let just = |value: Spanned<CExpr>| b.apply(b.prelude_ctor("Just"), vec![value]);
    let any = || b.ctor_pattern(request_ctor(WILDCARD), &[]);
    let mut arms = Vec::new();
    for (ctor, fields) in &ty.variants {
        let firsts = names("r", fields.len());
        let seconds = names("s", fields.len());
        let combined = names("c", fields.len());
        let mut body = just(b.apply(
            b.at(CExpr::Ctor(request_ctor(ctor))),
            combined.iter().map(|c| b.local(c)).collect(),
        ));
        for (i, field) in fields.iter().enumerate().rev() {
            let some = Ref::Builtin("Just".to_string());
            body = b.case(
                b.combine(field, &firsts[i], &seconds[i]),
                vec![
                    (
                        b.ctor_pattern(Ref::Builtin("Nothing".to_string()), &[]),
                        b.prelude_ctor("Nothing"),
                    ),
                    (b.ctor_pattern(some, std::slice::from_ref(&combined[i])), body),
                ],
            );
        }
        let mut inner = vec![
            (b.ctor_pattern(request_ctor(ctor), &seconds), body),
            (any(), just(b.local("first"))),
        ];
        if ty.variants.len() > 1 {
            inner.push((b.at(CPattern::Wildcard(None)), b.prelude_ctor("Nothing")));
        }
        arms.push((
            b.ctor_pattern(request_ctor(ctor), &firsts),
            b.case(b.local("second"), inner),
        ));
    }
    arms.push((any(), just(b.local("second"))));
    b.method("combine", &["first", "second"], b.case(b.local("first"), arms))
}

/// The methods of `CLASS` for a type with `RequestType::keyed`. `fits` and
/// `materialize` send the request for the list to the entries of the value,
/// and `combine_method` gives `combine`:
///
/// ```text
/// fits request actual = case request of
///   Entries r0 -> fits r0 (entriesOf actual)
///   Any -> True
/// materialize request current = case request of
///   Entries r0 -> case materialize r0 (case current of
///       Nothing -> Nothing
///       Just c0 -> Just (entriesOf c0)) of
///     Nothing -> Nothing
///     Just a0 -> Just (fromEntries a0)
///   Any -> current
/// ```
fn keyed_methods(b: &Build, ty: &RequestType, scope: &Requests) -> Vec<CFnDef> {
    let request_ctor = |ctor: &str| scope.own(&derived_name(&scope.module, &ty.name, ctor));
    let entries = || b.ctor_pattern(request_ctor(ENTRIES), &["r0".to_string()]);
    let any = || b.ctor_pattern(request_ctor(WILDCARD), &[]);
    // `case value of { Nothing -> Nothing; Just name -> Just body }`
    let mapped = |value: Spanned<CExpr>, name: &str, body: Spanned<CExpr>| {
        let nothing = b.ctor_pattern(Ref::Builtin("Nothing".to_string()), &[]);
        let just = b.ctor_pattern(Ref::Builtin("Just".to_string()), &[name.to_string()]);
        let built = b.apply(b.prelude_ctor("Just"), vec![body]);
        b.case(value, vec![(nothing, b.prelude_ctor("Nothing")), (just, built)])
    };
    let fits = b.call(
        "fits",
        vec![b.local("r0"), b.call(METHOD_ENTRIES, vec![b.local("actual")])],
    );
    let current = mapped(
        b.local("current"),
        "c0",
        b.call(METHOD_ENTRIES, vec![b.local("c0")]),
    );
    let built = mapped(
        b.call("materialize", vec![b.local("r0"), current]),
        "a0",
        b.call(METHOD_FROM_ENTRIES, vec![b.local("a0")]),
    );
    let body = |entry: Spanned<CExpr>, open: Spanned<CExpr>| {
        b.case(b.local("request"), vec![(entries(), entry), (any(), open)])
    };
    vec![
        b.method("fits", &["request", "actual"], body(fits, b.prelude_ctor("True"))),
        b.method("materialize", &["request", "current"], body(built, b.local("current"))),
        combine_method(b, ty, scope),
    ]
}

/// The instance of `CLASS` for the type `ty`, with `methods`.
fn relation_instance(ty: &RequestType, scope: &Requests, methods: Vec<CFnDef>) -> CDecl {
    let value = applied(ty, scope);
    CDecl::Instance(CInstanceDecl {
        interface: CLASS.to_string(),
        constraints: ty
            .used_params()
            .into_iter()
            .map(|p| CConstraint {
                interface: CLASS.to_string(),
                args: vec![request(CType::Var(p.clone())), CType::Var(p)],
            })
            .chain(ty.sensitive.iter().cloned().map(sensitive_of))
            .collect(),
        targets: vec![request(value.clone()), value],
        methods,
    })
}

/// The constraint `Sensitive param`, for a type parameter.
fn sensitive_of(param: String) -> CConstraint {
    CConstraint { interface: SENSITIVE.to_string(), args: vec![CType::Var(param)] }
}

/// `instance (Sensitive a, ..) => Sensitive (T a ..)`.
///
/// `exactly` takes a value to the request for its constructor, with the
/// `exactly` request of each field. `anything` is `Any`. `isExact` returns
/// `False` for `Any`, and for a constructor `True` if it does for each field.
fn sensitive_instance(ty: &RequestType, scope: &Requests) -> CDecl {
    let b = Build { span: ty.span };
    let request_ctor = |ctor: &str| scope.own(&derived_name(&scope.module, &ty.name, ctor));

    // exactly value = case value of
    //   Con a0 a1 -> Sensitivity.M.T.Con (exactly a0) (exactly a1)
    //
    // and for a type with `RequestType::keyed`:
    //
    // exactly value = Sensitivity.M.T.Entries (exactly (entriesOf value))
    let arms = ty
        .variants
        .iter()
        .map(|(ctor, fields)| {
            let actuals: Vec<String> = (0..fields.len()).map(|i| format!("a{i}")).collect();
            let built = b.apply(
                b.at(CExpr::Ctor(request_ctor(ctor))),
                actuals.iter().map(|a| b.call(METHOD_EXACT, vec![b.local(a)])).collect(),
            );
            (b.ctor_pattern(scope.own(ctor), &actuals), built)
        })
        .collect();
    let exact = if ty.keyed {
        let entries = b.call(METHOD_ENTRIES, vec![b.local("value")]);
        let request = b.at(CExpr::Ctor(request_ctor(ENTRIES)));
        b.apply(request, vec![b.call(METHOD_EXACT, vec![entries])])
    } else {
        b.case(b.local("value"), arms)
    };
    let exact = b.method(METHOD_EXACT, &["value"], exact);
    let any = b.method(METHOD_ANY, &[], b.at(CExpr::Ctor(request_ctor(WILDCARD))));

    // isExact request = case request of
    //   Sensitivity.M.T.Con r0 r1 -> isExact r0 && isExact r1
    //   Sensitivity.M.T.Any -> False
    let mut arms: Vec<_> = ty
        .variants
        .iter()
        .map(|(ctor, fields)| {
            let requests: Vec<String> = (0..fields.len()).map(|i| format!("r{i}")).collect();
            let checks = requests.iter().map(|r| b.call(METHOD_IS_EXACT, vec![b.local(r)]));
            (b.ctor_pattern(request_ctor(ctor), &requests), b.all(checks.collect()))
        })
        .collect();
    arms.push((b.ctor_pattern(request_ctor(WILDCARD), &[]), b.prelude_ctor("False")));
    let is_exact = b.method(METHOD_IS_EXACT, &["request"], b.case(b.local("request"), arms));

    CDecl::Instance(CInstanceDecl {
        interface: SENSITIVE.to_string(),
        constraints: ty.used_params().into_iter().map(sensitive_of).collect(),
        targets: vec![applied(ty, scope)],
        methods: vec![exact, any, is_exact],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_under_the_qualifier_is_a_builtin_or_a_generated_constructor() {
        assert_eq!(parse("Sensitivity.Int"), Some(Qualified::Builtin("Int")));
        assert_eq!(
            parse("Sensitivity.Drawing.Shape.Circle"),
            Some(Qualified::Derived {
                module: vec!["Drawing"],
                ty: "Shape",
                ctor: "Circle"
            })
        );
        assert_eq!(
            parse("Sensitivity.A.B.Shape.Any"),
            Some(Qualified::Derived {
                module: vec!["A", "B"],
                ty: "Shape",
                ctor: "Any"
            })
        );
        assert_eq!(parse("Sensitivity.Tuple2.Any"), Some(Qualified::Builtin("Tuple2.Any")));
        assert_eq!(tuple_name(2, "Any"), "Sensitivity.Tuple2.Any");
        assert_eq!(tuple_parts_name(3), "Sensitivity.Tuple3.Tuple3");
        // Two segments name no generated constructor, whatever they are.
        assert_eq!(parse("Sensitivity.Shape.Circle"), Some(Qualified::Builtin("Shape.Circle")));
        assert_eq!(
            parse("Sensitivity.Tuple2.Shape.Any"),
            Some(Qualified::Derived {
                module: vec!["Tuple2"],
                ty: "Shape",
                ctor: "Any"
            })
        );
        assert_eq!(parse("Sensitivity"), None);
        assert_eq!(parse("Sensitivities.Int"), None);
        assert_eq!(parse("Drawing.Circle"), None);
        let module = ["Drawing".to_string()];
        assert_eq!(
            derived_name(&module, "Shape", "Circle"),
            "Sensitivity.Drawing.Shape.Circle"
        );
        assert_eq!(type_of_ctor("Sensitivity.Drawing.Shape.Circle"), Some("Shape"));
        assert_eq!(ctor_of_type("Sensitivity.Drawing.Shape.Circle"), Some("Circle"));
        assert_eq!(type_of_ctor("Sensitivity.Int"), None);
    }

    #[test]
    fn the_two_class_instances_of_a_type_have_one_dictionary_name() {
        let ty = |name: &str| CType::Named(Ref::TopLevel(name.to_string()), vec![CType::Var("a".into())]);
        let request = CType::Named(family_ref(), vec![ty("Tree")]);
        let name = dictionary_name(CLASS, &[request.clone(), ty("Tree")]).unwrap();
        assert_eq!(dictionary_name(SENSITIVE, &[ty("Tree")]), Some(name.clone()));
        assert_eq!(type_of_dictionary(&name), Some("Tree"));
        assert_eq!(dictionary_of("Tree"), (CLASS, name.clone()));
        assert_eq!(
            sensitive_dictionary(SENSITIVE, &Ref::TopLevel("Tree".into())),
            Some(Ref::TopLevel(name))
        );
        assert_eq!(sensitive_dictionary("Eq", &Ref::TopLevel("Tree".into())), None);
        // A tuple has an instance of the Prelude, with a pattern's name.
        assert_eq!(dictionary_name(SENSITIVE, &[CType::Tuple(vec![ty("Tree"), ty("Tree")])]), None);
        assert!(owns_instance(SENSITIVE, &[ty("Tree")]));
        assert!(owns_instance(CLASS, &[request, ty("Tree")]));
        assert!(!owns_instance(CLASS, &[ty("Tree"), ty("Tree")]));
    }

    #[test]
    fn a_parameter_under_a_tuple_needs_its_sensitive_instance() {
        let var = |name: &str| CType::Var(name.to_string());
        let own = |name: &str| Ref::TopLevel(name.to_string());
        let named = |name: &str, args: Vec<CType>| CType::Named(own(name), args);
        let list = |arg: CType| CType::Named(Ref::Builtin("List".into()), vec![arg]);
        let params = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let (ab, a) = (params(&["a", "b"]), params(&["a"]));
        // data Plain a b = Plain a (List b)
        let plain = vec![("Plain".to_string(), vec![var("a"), list(var("b"))])];
        // data Pair a b = Pair a (List (b, Int))
        let int = CType::Named(Ref::Builtin("Int".into()), vec![]);
        let pair = vec![("Pair".to_string(), vec![var("a"), list(CType::Tuple(vec![var("b"), int]))])];
        // data Through a = Through (Pair Int a) (Other a)
        let through = vec![(
            "Through".to_string(),
            vec![named("Pair", vec![named("Plain", vec![]), var("a")]), named("Other", vec![var("a")])],
        )];
        // data Other a = Other (Through a) (Pair a a)
        let other = vec![(
            "Other".to_string(),
            vec![named("Through", vec![var("a")]), named("Pair", vec![var("a"), var("a")])],
        )];
        // data Far a = Far (Foreign a)
        let far = vec![("Far".to_string(), vec![CType::Named(Ref::Builtin("Foreign".into()), vec![var("a")])])];
        let data = |name: &'static str, params: &'static [String], variants: &'static [(String, Vec<CType>)]| {
            DataType { name, params, variants, fields: None, span: Span::new(0, 0) }
        };
        let leak = |v: Vec<(String, Vec<CType>)>| -> &'static [(String, Vec<CType>)] { v.leak() };
        let (ab, a): (&'static [String], &'static [String]) = (ab.leak(), a.leak());
        let types = [
            data("Plain", ab, leak(plain)),
            data("Pair", ab, leak(pair)),
            data("Through", a, leak(through)),
            data("Other", a, leak(other)),
            data("Far", a, leak(far)),
        ];
        let scope = Scope {
            own: &own,
            foreign: &|_| Ok(()),
            tuple: &|_| true,
            sensitive: &|r| if *r == Ref::Builtin("Foreign".into()) { vec![0] } else { vec![] },
        };
        let found = sensitive_params(&types, &[true; 5], &scope);
        assert_eq!(found, vec![params(&[]), params(&["b"]), params(&["a"]), params(&["a"]), params(&["a"])]);
    }

    #[test]
    fn the_qualifier_reserves_every_module_name_below_it() {
        let name = |text: &str| text.split('.').map(str::to_string).collect::<Vec<_>>();
        assert!(is_reserved_module(&name("Sensitivity")));
        assert!(is_reserved_module(&name("Sensitivity.Drawing")));
        assert!(!is_reserved_module(&name("Sensitivities")));
        assert!(!is_reserved_module(&name("Drawing.Sensitivity")));
    }
}
