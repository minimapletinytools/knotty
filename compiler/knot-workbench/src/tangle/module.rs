//! A projection of a whole module: one node for each import and declaration.
use super::{project_definition, Graph, Origin};
use crate::project::ProjectSnapshot;
use knot_canonical::{
    ast::{CConstraint, CDecl, CInstanceDecl, CType},
    env::ModuleInterface,
    prelude::{library_exports, LIBRARY},
};
use knot_checker::{
    check::check_library_program,
    print::{print_scheme, ref_name},
    program::{Definition, TypedInstance, TypedProgram},
    solve::SchemeKey,
};
use knot_syntax::{
    ast::decl::{ExposedItem, Import, ImportNames},
    Span,
};
use serde::Serialize;
use std::sync::OnceLock;

#[derive(Serialize)]
pub struct ModuleGraph {
    /// Always "module". A `Graph` of one definition has no `kind`.
    kind: &'static str,
    snapshot: String,
    module: String,
    definition: String,
    source: String,
    source_start: u32,
    nodes: Vec<ModuleNode>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ModuleNode {
    Import(ImportNode),
    Data(DataNode),
    Alias { head: String, ty: String },
    Instance(InstanceNode),
    Function { graph: Box<Graph> },
}

#[derive(Serialize)]
struct ImportNode {
    /// The import as the source writes it.
    text: String,
    module: String,
    file: String,
    /// The first comment of the imported module.
    about: String,
    /// What the import brings into scope: types first, then values.
    types: Vec<String>,
    values: Vec<ImportedValue>,
}

#[derive(Serialize)]
struct ImportedValue {
    name: String,
    signature: String,
}

#[derive(Serialize)]
struct DataNode {
    /// The word before the name.
    keyword: &'static str,
    head: String,
    constructors: Vec<Constructor>,
    deriving: Vec<String>,
}

#[derive(Serialize)]
struct Constructor {
    name: String,
    fields: Vec<Field>,
}

#[derive(Serialize)]
struct Field {
    /// `None` for a constructor whose arguments have no names.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    ty: String,
}

#[derive(Serialize)]
struct InstanceNode {
    /// The class applied to the instance's types, such as `Default Label`.
    head: String,
    /// The constraints before `=>`, or an empty string.
    context: String,
    methods: Vec<Method>,
}

/// One method of the class, in the order that the class declares them.
#[derive(Serialize)]
struct Method {
    name: String,
    origin: MethodOrigin,
    /// The definition. `None` for a method that has no source.
    #[serde(skip_serializing_if = "Option::is_none")]
    graph: Option<Box<Graph>>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum MethodOrigin {
    /// The instance defines the method.
    Instance,
    /// The instance leaves the method out and gets the default of the class.
    Default,
    /// The compiler writes the method from the fields of the type.
    Generated,
}

/// The checked program and source of a library module.
fn library(name: &str) -> Option<Origin<'static>> {
    static PROGRAMS: [OnceLock<Option<TypedProgram>>; LIBRARY.len()] =
        [const { OnceLock::new() }; LIBRARY.len()];
    let index = LIBRARY.iter().position(|(n, _)| *n == name)?;
    let program = PROGRAMS[index]
        .get_or_init(|| check_library_program(name).ok())
        .as_ref()?;
    Some(Origin {
        program,
        source: LIBRARY[index].1,
        file: format!("{name}.knot"),
    })
}

/// Project the entry module of `snapshot`. The nodes are in source order, imports first.
pub fn project_module(snapshot: &ProjectSnapshot) -> Result<ModuleGraph, String> {
    let entry = Origin::entry(snapshot);
    let module = &entry.program.canonical;
    let mut nodes = Vec::new();
    for (nth, import) in module.imports.iter().filter(|i| !i.generated).enumerate() {
        nodes.push(ModuleNode::Import(import_node(
            snapshot,
            import,
            import_text(entry.source, nth),
        )));
    }
    // Every definition on the canvas has its own port numbers.
    let mut ports = Vec::new();
    for (index, decl) in module.decls.iter().enumerate() {
        // A tool can append declarations to the module. They lie past the end of its source.
        if snapshot.entry_source(decl.span).is_none() {
            continue;
        }
        nodes.push(match &decl.node {
            CDecl::Fn(f) => {
                let definition = entry
                    .program
                    .definition(&f.name)
                    .ok_or("Missing checked definition.")?;
                let graph =
                    project_definition(snapshot, &entry, f, decl.span, definition, ports, None)?;
                ports = graph.port_names.clone();
                ModuleNode::Function {
                    graph: Box::new(graph),
                }
            }
            CDecl::TypeAlias(name, params, ty) => ModuleNode::Alias {
                head: head(name, params),
                ty: show_type(ty, false),
            },
            CDecl::TypeDecl(name, params, variants, deriving, fields) => {
                ModuleNode::Data(DataNode {
                    keyword: "data",
                    head: head(name, params),
                    constructors: constructors(variants, fields.as_deref()),
                    deriving: deriving.clone(),
                })
            }
            CDecl::Instance(instance) => {
                let checked = entry
                    .program
                    .instances
                    .iter()
                    .find(|i| i.declaration == index && !i.derived)
                    .ok_or("Missing checked instance.")?;
                ModuleNode::Instance(instance_node(
                    snapshot, &entry, instance, checked, &mut ports,
                )?)
            }
            // Only a library module declares classes and primitives.
            CDecl::Interface(_) | CDecl::Primitive(..) => continue,
        });
    }
    let name = module.name.join(".");
    Ok(ModuleGraph {
        kind: "module",
        snapshot: snapshot.id().into(),
        definition: name.clone(),
        module: name,
        source: entry.source.into(),
        source_start: 0,
        nodes,
    })
}

fn head(name: &str, params: &[String]) -> String {
    std::iter::once(name)
        .chain(params.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

fn applied(name: &str, args: &[CType]) -> String {
    let args: Vec<_> = args.iter().map(|ty| show_type(ty, true)).collect();
    head(name, &args)
}

fn constructors(variants: &[(String, Vec<CType>)], fields: Option<&[String]>) -> Vec<Constructor> {
    variants
        .iter()
        .enumerate()
        .map(|(i, (name, types))| Constructor {
            name: name.clone(),
            fields: types
                .iter()
                .enumerate()
                .map(|(j, ty)| Field {
                    // Only the first constructor of a record has field names.
                    name: fields.filter(|_| i == 0).and_then(|f| f.get(j)).cloned(),
                    ty: show_type(ty, false),
                })
                .collect(),
        })
        .collect()
}

fn context(constraints: &[CConstraint]) -> String {
    let shown: Vec<_> = constraints
        .iter()
        .map(|c| head(&c.interface, &c.type_vars))
        .collect();
    match shown.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        many => format!("({})", many.join(", ")),
    }
}

fn instance_node(
    snapshot: &ProjectSnapshot,
    entry: &Origin,
    instance: &CInstanceDecl,
    checked: &TypedInstance,
    ports: &mut Vec<String>,
) -> Result<InstanceNode, String> {
    let head = applied(&instance.interface, &instance.targets);
    // The Prelude declares every class.
    let prelude = library("Prelude").ok_or("The Prelude does not check.")?;
    let class = prelude
        .program
        .canonical
        .decls
        .iter()
        .find_map(|d| match &d.node {
            CDecl::Interface(class) if class.name == instance.interface => Some(class),
            _ => None,
        })
        .ok_or("Unknown class.")?;
    let mut methods = Vec::new();
    for (name, _) in &class.methods {
        let of =
            |program: &TypedProgram, d: &Definition| program.bindings[&d.binding].name == *name;
        let mut project = |origin: &Origin, function, definition: &Definition, owner: &str| {
            let CFnSpan { function, span } = function;
            let taken = std::mem::take(ports);
            let graph = project_definition(
                snapshot,
                origin,
                function,
                span,
                definition,
                taken,
                Some(owner),
            )?;
            *ports = graph.port_names.clone();
            Ok::<_, String>(Some(Box::new(graph)))
        };
        let own = instance.methods.iter().find(|f| f.name == *name);
        let default = class.defaults.iter().find(|f| f.name == *name);
        let (origin, graph) = if let Some(function) = own {
            let definition = checked
                .methods
                .iter()
                .find(|d| of(entry.program, d))
                .ok_or("Missing checked method.")?;
            let owner = format!("Method of instance {head}");
            let function = CFnSpan::new(entry, function);
            (
                MethodOrigin::Instance,
                project(entry, function, definition, &owner)?,
            )
        } else if let Some(function) = default {
            let definition = &prelude
                .program
                .defaults
                .iter()
                .find(|d| d.interface == instance.interface && of(prelude.program, &d.definition))
                .ok_or("Missing checked default method.")?
                .definition;
            let owner = format!("Default method of class {}", instance.interface);
            let function = CFnSpan::new(&prelude, function);
            (
                MethodOrigin::Default,
                project(&prelude, function, definition, &owner)?,
            )
        } else {
            (MethodOrigin::Generated, None)
        };
        methods.push(Method {
            name: name.clone(),
            origin,
            graph,
        });
    }
    Ok(InstanceNode {
        head,
        context: context(&instance.constraints),
        methods,
    })
}

/// A method and the span of its whole equation. The syntax tree keeps only the spans of
/// the parameters and the body.
struct CFnSpan<'a> {
    function: &'a knot_canonical::ast::CFnDef,
    span: Span,
}

impl<'a> CFnSpan<'a> {
    fn new(origin: &Origin, function: &'a knot_canonical::ast::CFnDef) -> Self {
        let first = function
            .params
            .first()
            .map_or(function.body.span.start, |p| p.span.start);
        // An equation starts on the line that holds its name.
        let before = &origin.source[..first as usize];
        let name = before.rfind(&function.name).unwrap_or(before.len());
        let line = before[..name].rfind('\n').map_or(0, |at| at + 1);
        let indent = before[line..].len() - before[line..].trim_start().len();
        Self {
            function,
            span: Span {
                start: (line + indent) as u32,
                end: function.body.span.end,
            },
        }
    }
}

fn import_node(snapshot: &ProjectSnapshot, import: &Import, text: String) -> ImportNode {
    let module = import.module.join(".");
    let loaded = snapshot
        .graph
        .modules
        .iter()
        .find(|m| m.program.canonical.name == import.module);
    let found: Option<(Origin, std::borrow::Cow<ModuleInterface>)> = match loaded {
        Some(m) => Some((
            Origin {
                program: &m.program,
                source: &m.source,
                file: m
                    .path
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            },
            std::borrow::Cow::Borrowed(&m.interface.exports),
        )),
        None => library(&module).zip(library_exports(&import.module).map(std::borrow::Cow::Owned)),
    };
    let (mut types, mut values) = (vec![], vec![]);
    let (mut file, mut about) = (String::new(), String::new());
    if let Some((origin, exports)) = found {
        let mut substitution = origin.program.substitution.clone();
        for decl in &origin.program.canonical.decls {
            match &decl.node {
                CDecl::Fn(f) => {
                    if !exports.values.contains(&f.name) || !brings(&import.names, &f.name) {
                        continue;
                    }
                    let scheme = [
                        SchemeKey::TopLevel(f.name.clone()),
                        SchemeKey::Builtin(f.name.clone()),
                    ]
                    .iter()
                    .find_map(|key| origin.program.schemes.get(key));
                    values.push(ImportedValue {
                        name: f.name.clone(),
                        signature: scheme
                            .map(|s| print_scheme(&mut substitution, s))
                            .unwrap_or_default(),
                    });
                }
                CDecl::TypeDecl(name, params, ..) | CDecl::TypeAlias(name, params, _)
                    if exports.types.contains(name) && brings(&import.names, name) =>
                {
                    types.push(head(name, params));
                }
                _ => {}
            }
        }
        about = first_comment(origin.source);
        file = origin.file;
    }
    ImportNode {
        text,
        module,
        file,
        about,
        types,
        values,
    }
}

/// True if an import list brings `name` into scope.
fn brings(names: &ImportNames, name: &str) -> bool {
    let lists = |items: &[ExposedItem]| {
        items.iter().any(|item| match item {
            ExposedItem::Value(n)
            | ExposedItem::TypeOnly(n)
            | ExposedItem::TypeWithVariants(n)
            | ExposedItem::TypeWithItems(n, _) => n == name,
        })
    };
    match names {
        ImportNames::All => true,
        ImportNames::Only(items) => lists(items),
        ImportNames::Hiding(items) => !lists(items),
    }
}

/// The first paragraph of the comment under the module header, or an empty string where
/// something other than a comment comes first.
fn first_comment(source: &str) -> String {
    source
        .lines()
        .skip_while(|l| l.trim().is_empty() || l.starts_with("module "))
        .map_while(|l| l.strip_prefix("--"))
        .map(str::trim)
        .take_while(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `ty` as source text. `atom` parenthesizes an application.
fn show_type(ty: &CType, atom: bool) -> String {
    let wrap = |text: String, compound: bool| {
        if atom && compound {
            format!("({text})")
        } else {
            text
        }
    };
    let apply = |head: String, args: &[CType]| {
        let mut text = head;
        for a in args {
            text.push(' ');
            text.push_str(&show_type(a, true));
        }
        wrap(text, !args.is_empty())
    };
    match ty {
        CType::Var(v) => v.clone(),
        CType::Unit => "()".to_string(),
        CType::Named(r, args) => apply(ref_name(r), args),
        CType::VarApp(v, args) => apply(v.clone(), args),
        CType::Tuple(elems) => {
            let parts: Vec<_> = elems.iter().map(|e| show_type(e, false)).collect();
            format!("({})", parts.join(", "))
        }
        CType::Fn(a, b) => wrap(
            format!("{} -> {}", show_type(a, true), show_type(b, false)),
            true,
        ),
    }
}

/// The import number `nth` as the source writes it: its line and the indented lines below it.
fn import_text(source: &str, nth: usize) -> String {
    let mut lines = source.lines();
    let first = lines
        .by_ref()
        .filter(|l| l.starts_with("import "))
        .nth(nth)
        .unwrap_or_default();
    std::iter::once(first)
        .chain(lines.take_while(|l| l.starts_with(' ')))
        .collect::<Vec<_>>()
        .join("\n")
}
