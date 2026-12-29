//! Local project loading with conservative reuse of unchanged checked imports.
use knot_canonical::{
    ast::CType,
    env::{CtorInfo, ModuleInterface, ModuleRegistry},
};
use knot_checker::{
    host::HostDeclarations,
    modules::{check_import_list, exported_names, CheckedInterface},
    program::TypedProgram,
};
use knot_syntax::ast::decl::{Decl, ExposedItem, Exports, Fixity, Import, ImportNames, Module};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Extra imports, each a module and its qualifier, are added to the AST as
/// qualified imports; suffix declarations are appended verbatim. The extra
/// imports bring no record fields into scope, so the entry's own field uses are
/// checked against its own imports. The suffix cannot use those fields either.
/// Original source bytes and their offsets never move.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EntryExtension {
    pub imports: Vec<(Vec<String>, String)>,
    pub suffix: String,
    /// Modules that the compiler generated, each a name and its source. An
    /// import of one of these names loads this source and no file. A generated
    /// module may declare data families and data instances, which a module
    /// read from a file can't, and may import any module of the project.
    pub generated: Vec<(Vec<String>, String)>,
}

#[derive(Clone)]
pub struct LoadedModule {
    pub path: PathBuf,
    pub source: String,
    pub program: Arc<TypedProgram>,
    pub interface: Arc<CheckedInterface>,
    // The import header is sufficient to re-resolve byte-identical dependency sources.
    imports: Arc<[Import]>,
    pub(crate) exports_all: bool,
    /// Whether the compiler generated the module: see
    /// `EntryExtension::generated`.
    pub generated: bool,
    /// Transitive user dependencies, in deterministic dependency order.
    pub dependencies: Vec<Vec<String>>,
}
impl LoadedModule {
    /// Parses the module's source again, as the loader parsed it: a generated
    /// module may declare what a module read from a file can't.
    pub fn parse(&self) -> Result<Module, knot_syntax::ParseError> {
        if self.generated {
            knot_syntax::parse_generated(&self.source)
        } else {
            knot_syntax::parse(&self.source)
        }
    }
}
pub struct ModuleGraph {
    /// Dependencies precede consumers. The entry module is last.
    pub modules: Vec<LoadedModule>,
    hosts: HostDeclarations,
}
/// The browser mounts a flat, symlink-free project directory at an absolute path.
pub fn module_path(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(target_os = "wasi")]
    {
        std::fs::metadata(path)?;
        Ok(path.to_owned())
    }
    #[cfg(not(target_os = "wasi"))]
    path.canonicalize()
}

impl ModuleGraph {
    /// Defaults to the entry file's directory if roots is empty. With explicit
    /// roots, all imports must resolve uniquely beneath one of those roots.
    pub fn load(entry: &Path, roots: &[PathBuf], hosts: &HostDeclarations) -> Result<Self, String> {
        Self::load_with_source(entry, roots, hosts, None)
    }
    /// An editor/CLI can replace the entry source without writing a temporary file.
    pub fn load_with_source(
        entry: &Path,
        roots: &[PathBuf],
        hosts: &HostDeclarations,
        source: Option<String>,
    ) -> Result<Self, String> {
        Self::load_extended(entry, roots, hosts, source, &EntryExtension::default())
    }

    pub fn load_extended(
        entry: &Path,
        roots: &[PathBuf],
        hosts: &HostDeclarations,
        source: Option<String>,
        extension: &EntryExtension,
    ) -> Result<Self, String> {
        Self::load_reusing(entry, roots, hosts, source, extension, None)
    }

    /// Re-resolve and read imports on every load. Only checked imports with
    /// identical source, path, host declarations and transitive dependencies
    /// are reused. The entry is always checked, including generated extensions.
    pub fn load_reusing(
        entry: &Path,
        roots: &[PathBuf],
        hosts: &HostDeclarations,
        source: Option<String>,
        extension: &EntryExtension,
        previous: Option<&Self>,
    ) -> Result<Self, String> {
        let previous = previous
            .filter(|p| p.hosts.types == hosts.types && p.hosts.functions == hosts.functions);
        let entry = match module_path(entry) {
            Ok(path) => path,
            Err(error)
                if source.is_some()
                    && error.kind() == std::io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(entry).is_err() =>
            {
                // Unsaved buffers still need a real parent for import resolution.
                let parent = entry
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                module_path(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?
                    .join(entry.file_name().ok_or("entry needs a file name")?)
            }
            Err(error) => return Err(format!("{}: {error}", entry.display())),
        };
        let roots = if roots.is_empty() {
            vec![entry.parent().expect("file parent").to_owned()]
        } else {
            roots
                .iter()
                .map(|p| {
                    module_path(p)
                        .map_err(|e| format!("{}: {e}", p.display()))
                })
                .collect::<Result<_, _>>()?
        };
        let source = match source {
            Some(s) => s,
            None => read(&entry)?,
        };
        let source = source + &extension.suffix;
        let mut raw = parse(&entry, &source)?;
        for (module, alias) in &extension.imports {
            raw.imports.push(Import {
                module: module.clone(),
                qualified: true,
                alias: Some(alias.clone()),
                names: ImportNames::All,
                generated: true,
                span: knot_syntax::span::Span::new(0, 0),
            });
        }
        let mut loader = Loader {
            roots,
            hosts,
            previous,
            modules: Vec::new(),
            indices: BTreeMap::new(),
            stack: Vec::new(),
            generated: &extension.generated,
        };
        for (name, raw) in knot_canonical::prelude::library_modules() {
            if hosts.exports(&raw.name).is_some() {
                return Err(format!(
                    "host module {name} collides with a bundled library"
                ));
            }
            if extension.generated.iter().any(|(n, _)| *n == raw.name) {
                return Err(format!(
                    "generated module {name} collides with a bundled library"
                ));
            }
        }
        reject_reserved_name(&raw.name).map_err(|e| format!("{}: {e}", entry.display()))?;
        for (i, (name, _)) in extension.generated.iter().enumerate() {
            let name_text = name.join(".");
            reject_reserved_name(name)?;
            if hosts.exports(name).is_some() {
                return Err(format!(
                    "generated module {name_text} collides with a host module"
                ));
            }
            if extension.generated[..i].iter().any(|(n, _)| n == name) {
                return Err(format!("generated module {name_text} is given twice"));
            }
            if *name == raw.name {
                return Err(format!(
                    "generated module {name_text} collides with the entry module"
                ));
            }
        }
        loader.visit(entry, source, ModuleInput::Parsed(raw))?;
        Ok(Self {
            modules: loader.modules,
            hosts: hosts.clone(),
        })
    }
    /// Prepare a bounded inspector expression in any module's lexical scope.
    /// Replace that module's typed program before linking a new session. As with
    /// single-file queries, this does not attach code to an existing session.
    pub fn prepare_query(
        &self,
        module: &[String],
        target: knot_syntax::span::Span,
        expression: &str,
    ) -> Result<crate::query::PreparedQuery, String> {
        let selected = self
            .modules
            .iter()
            .find(|m| m.interface.name == module)
            .ok_or("module not loaded")?;
        let imports: Vec<_> = self
            .modules
            .iter()
            .filter(|m| selected.dependencies.contains(&m.interface.name))
            .map(|m| m.interface.as_ref())
            .collect();
        let ast = selected.parse().map_err(|e| e.render(&selected.source))?;
        crate::query::prepare_parsed(
            ast,
            &selected.source,
            target,
            expression,
            &self.hosts,
            &self.registry(),
            &imports,
        )
    }

    /// The unit of the derived data family (`knot_checker::request`) that
    /// declares the global `name`: a constructor of the instance that the
    /// compiler generates for a data type, or the dictionary of its class
    /// instance. `None` for every other global.
    pub fn unit_of(&self, name: &knot_checker::program::GlobalName) -> Option<Arc<TypedProgram>> {
        let (module, ty) = knot_checker::request::unit_of_global(&name.module, &name.name)?;
        self.units_of(&module)?.unit(&ty)
    }

    /// The units of the data types of `module`: a module of the project or
    /// the Prelude.
    pub fn units_of(&self, module: &[String]) -> Option<Arc<knot_checker::request::Units>> {
        match self.modules.iter().find(|m| m.interface.name == module) {
            Some(loaded) => loaded.program.units.clone(),
            None => self.entry().program.units_of(module),
        }
    }

    pub(crate) fn registry(&self) -> Registry<'_> {
        Registry {
            modules: &self.modules,
            hosts: &self.hosts,
        }
    }

    pub fn entry(&self) -> &LoadedModule {
        self.modules.last().expect("entry module")
    }
    pub fn entry_mut(&mut self) -> &mut LoadedModule {
        self.modules.last_mut().expect("entry module")
    }
}
/// Refuses a module name that the qualifier of the derived data family
/// reserves (`knot_canonical::derived`): `Sensitivity`, or a name below it. The
/// compiler resolves that qualifier itself, so a module of such a name could
/// never be used. This holds for a module read from a file and for one the
/// compiler generated; a test holds the bundled library to it.
fn reject_reserved_name(name: &[String]) -> Result<(), String> {
    if knot_canonical::derived::is_reserved_module(name) {
        return Err(format!(
            "module {}: the qualifier {family} names the constructors of {family} instances, \
             so no module can have a name that starts with {family}",
            name.join("."),
            family = knot_canonical::derived::FAMILY,
        ));
    }
    Ok(())
}
/// Whether `name` is a module of the bundled library, which no file, host or
/// generated module may replace.
fn is_bundled(name: &[String]) -> bool {
    knot_canonical::prelude::library_exports(name).is_some()
}
fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}
fn parse(path: &Path, source: &str) -> Result<Module, String> {
    knot_syntax::parse(source).map_err(|e| format!("{}: {}", path.display(), e.render(source)))
}
enum ModuleInput<'a> {
    Parsed(Module),
    Checked(&'a LoadedModule),
}

struct Loader<'a> {
    roots: Vec<PathBuf>,
    hosts: &'a HostDeclarations,
    previous: Option<&'a ModuleGraph>,
    modules: Vec<LoadedModule>,
    indices: BTreeMap<Vec<String>, usize>,
    stack: Vec<Vec<String>>,
    /// The modules the compiler generated: see `EntryExtension::generated`.
    generated: &'a [(Vec<String>, String)],
}
/// The path that stands for the generated module `name` in diagnostics. No
/// file is read from it.
fn generated_path(name: &[String]) -> PathBuf {
    PathBuf::from(format!("<generated {}>", name.join(".")))
}
fn parse_generated(path: &Path, source: &str) -> Result<Module, String> {
    knot_syntax::parse_generated(source)
        .map_err(|e| format!("{}: {}", path.display(), e.render(source)))
}
impl Loader<'_> {
    fn find(&self, name: &[String]) -> Result<PathBuf, String> {
        let relative = name.iter().collect::<PathBuf>().with_extension("knot");
        let mut matches = BTreeSet::new();
        for root in &self.roots {
            let candidate = root.join(&relative);
            match module_path(&candidate) {
                Ok(p) if p.is_file() => {
                    matches.insert(p);
                }
                Ok(_) => return Err(format!("{} is not a module file", candidate.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", candidate.display())),
            }
        }
        match matches.len() {
            0 => Err(format!(
                "missing module {} (expected {})",
                name.join("."),
                relative.display()
            )),
            1 => Ok(matches.into_iter().next().unwrap()),
            _ => Err(format!("ambiguous module {}: {matches:?}", name.join("."))),
        }
    }
    fn dependency(&mut self, name: &[String]) -> Result<(), String> {
        if self.stack.iter().any(|n| n == name) {
            return Err(format!(
                "cyclic module import: {} -> {}",
                self.trace(),
                name.join(".")
            ));
        }
        if self.indices.contains_key(name)
            || is_bundled(name)
            || self.hosts.exports(name).is_some()
        {
            return Ok(());
        }
        reject_reserved_name(name)
            .map_err(|e| format!("{e}\nimport trace: {} -> {}", self.trace(), name.join(".")))?;
        let generated = self.generated.iter().find(|(n, _)| n == name);
        let path = match generated {
            Some(_) => generated_path(name),
            None => self.find(name).map_err(|e| {
                format!("{e}\nimport trace: {} -> {}", self.trace(), name.join("."))
            })?,
        };
        let parse = if generated.is_some() { parse_generated } else { parse };
        let trace = format!("{} -> {}", self.trace(), name.join("."));
        let result = (|| {
            let source = match generated {
                Some((_, source)) => source.clone(),
                None => read(&path)?,
            };
            // A previous entry may have synthetic imports. Only dependency modules
            // have headers and checked programs derived solely from these disk bytes.
            let previous = self.previous.and_then(|g| {
                g.modules
                    .split_last()?
                    .1
                    .iter()
                    .find(|m| m.path == path && m.interface.name == name && m.source == source)
            });
            let input = if let Some(old) = previous {
                ModuleInput::Checked(old)
            } else {
                let raw = parse(&path, &source)?;
                if raw.name != name {
                    return Err(format!(
                        "{}: requested {}, but declares {}",
                        path.display(),
                        name.join("."),
                        raw.name.join(".")
                    ));
                }
                ModuleInput::Parsed(raw)
            };
            self.visit(path, source, input)
        })();
        result.map_err(|e| {
            if e.contains("import trace:") || e.contains("cyclic module import:") {
                e
            } else {
                format!("{e}\nimport trace: {trace}")
            }
        })
    }

    fn trace(&self) -> String {
        self.stack
            .iter()
            .map(|n| n.join("."))
            .collect::<Vec<_>>()
            .join(" -> ")
    }
    fn visit(
        &mut self,
        path: PathBuf,
        source: String,
        input: ModuleInput<'_>,
    ) -> Result<(), String> {
        let (name, imports) = match &input {
            ModuleInput::Parsed(raw) => {
                if is_bundled(&raw.name) || self.hosts.exports(&raw.name).is_some() {
                    return Err(format!(
                        "{}: module {} collides with a reserved bundled/host module",
                        path.display(),
                        raw.name.join(".")
                    ));
                }
                exported_names(raw).map_err(|e| format!("{}: {e}", path.display()))?;
                (&raw.name, raw.imports.as_slice())
            }
            ModuleInput::Checked(old) => (&old.interface.name, old.imports.as_ref()),
        };
        self.stack.push(name.clone());
        for import in imports {
            self.dependency(&import.module)?;
            if let ImportNames::Only(names) | ImportNames::Hiding(names) = &import.names {
                let registry = Registry {
                    modules: &self.modules,
                    hosts: self.hosts,
                };
                let mut exports = registry.exports(&import.module).expect("loaded import");
                // A list that names the derived data family is an error that
                // name resolution reports with its own message. The module
                // has the family's name to list where it exports a
                // constructor of a generated instance.
                let family = knot_canonical::derived::FAMILY;
                let names_family = names.iter().any(|item| match item {
                    ExposedItem::TypeWithVariants(n) | ExposedItem::TypeWithItems(n, _) => {
                        n == family
                    }
                    ExposedItem::Value(_) | ExposedItem::TypeOnly(_) => false,
                });
                if names_family {
                    if let Some(interface) = registry.interface(&import.module) {
                        let constructors = interface.request_constructors();
                        if !constructors.is_empty() {
                            exports.constructors.insert(family.to_string(), constructors);
                        }
                    }
                }
                check_import_list(&exports, names)
                .map_err(|e| {
                    format!(
                        "{}: import {}: {e}",
                        path.display(),
                        import.module.join(".")
                    )
                })?;
            }
        }
        let mut needed = BTreeSet::new();
        for import in imports {
            if let Some(i) = self.indices.get(&import.module) {
                needed.insert(import.module.clone());
                needed.extend(self.modules[*i].dependencies.iter().cloned());
            }
        }
        let dependencies: Vec<_> = self
            .modules
            .iter()
            .filter(|m| needed.contains(&m.interface.name))
            .map(|m| m.interface.name.clone())
            .collect();
        let raw = match input {
            ModuleInput::Parsed(raw) => raw,
            ModuleInput::Checked(old) => {
                let unchanged = old.dependencies == dependencies
                    && dependencies.iter().all(|name| {
                        self.previous
                            .and_then(|g| g.modules.iter().find(|m| &m.interface.name == name))
                            .is_some_and(|m| {
                                Arc::ptr_eq(&m.program, &self.modules[self.indices[name]].program)
                            })
                    });
                if unchanged {
                    self.stack.pop();
                    self.indices
                        .insert(old.interface.name.clone(), self.modules.len());
                    self.modules.push(old.clone());
                    return Ok(());
                }
                if old.generated {
                    parse_generated(&path, &source)?
                } else {
                    parse(&path, &source)?
                }
            }
        };
        let canonical = knot_canonical::canonicalize_module(
            &raw,
            Some(&Registry {
                modules: &self.modules,
                hosts: self.hosts,
            }),
        )
        .map_err(|errors| {
            errors
                .iter()
                .map(|e| diagnostic(&path, &source, e.span, format!("{:?}", e.kind)))
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let interfaces: Vec<_> = dependencies
            .iter()
            .map(|n| self.modules[self.indices[n]].interface.as_ref())
            .collect();
        let program =
            knot_checker::check::check_program_with_imports(&canonical, self.hosts, &interfaces)
                .map_err(|report| {
                    report
                        .errors
                        .iter()
                        .map(|e| diagnostic(&path, &source, e.span, format!("{:?}", e.kind)))
                        .collect::<Vec<_>>()
                        .join("\n")
                })?;
        let interface = CheckedInterface::from_program(&program, &raw)?;
        self.stack.pop();
        let generated = path == generated_path(&raw.name);
        self.indices.insert(raw.name, self.modules.len());
        self.modules.push(LoadedModule {
            generated,
            path,
            source,
            program: Arc::new(program),
            interface: Arc::new(interface),
            imports: raw.imports.into(),
            exports_all: raw.exports == Exports::All,
            dependencies,
        });
        Ok(())
    }
}
fn diagnostic(path: &Path, source: &str, span: knot_syntax::span::Span, message: String) -> String {
    let (line, col) = knot_syntax::line_index::LineIndex::new(source).line_col(span.start);
    let excerpt = source
        .lines()
        .nth(line.saturating_sub(1) as usize)
        .unwrap_or("");
    format!(
        "{}:{line}:{col}: {message}\n  {}",
        path.display(),
        excerpt.chars().take(160).collect::<String>()
    )
}
pub(crate) struct Registry<'a> {
    modules: &'a [LoadedModule],
    hosts: &'a HostDeclarations,
}
impl Registry<'_> {
    fn interface(&self, module: &[String]) -> Option<&CheckedInterface> {
        self.modules
            .iter()
            .find(|m| m.interface.name == module)
            .map(|m| m.interface.as_ref())
    }
}
impl ModuleRegistry for Registry<'_> {
    fn exports(&self, module: &[String]) -> Option<ModuleInterface> {
        self.interface(module)
            .map(|i| i.exports.clone())
            .or_else(|| {
                knot_canonical::prelude::library_modules()
                    .iter()
                    .find(|(_, m)| m.name == module)
                    .map(|(_, m)| exported_names(m).expect("bundled exports"))
            })
            .or_else(|| self.hosts.exports(module))
    }
    fn aliases(&self, module: &[String]) -> HashMap<String, (Vec<String>, CType)> {
        self.interface(module)
            .map(|i| i.aliases.clone())
            .unwrap_or_default()
    }
    fn fixity(&self, module: &[String], name: &str) -> Option<Fixity> {
        self.interface(module)
            .and_then(|i| i.fixities.get(name).copied())
            .or_else(|| {
                if module == ["Prelude"] {
                    knot_canonical::prelude::builtin_fixity(name)
                } else {
                    None
                }
            })
    }
    fn requests(&self, module: &[String]) -> Option<Arc<knot_canonical::derived::Requests>> {
        self.interface(module).map(|i| i.derived.clone())
    }
    fn constructor(&self, module: &[String], name: &str) -> Option<CtorInfo> {
        self.interface(module)
            .and_then(|i| i.constructors.get(name).cloned())
            .or_else(|| {
                let (_, raw) = knot_canonical::prelude::library_modules()
                    .iter()
                    .find(|(_, m)| m.name == module)?;
                for d in &raw.decls {
                    // A constructor of a data instance is filed under the
                    // family's unqualified name, as the checker files it.
                    let (n, variants, names) = match &d.node {
                        Decl::TypeDecl(n, _, variants, _, names) => (n.as_str(), variants, names),
                        Decl::DataInstance(i) => {
                            let family = i.family.rsplit('.').next().unwrap_or(&i.family);
                            (family, &i.variants, &i.fields)
                        }
                        _ => continue,
                    };
                    if let Some((_, fields)) = variants.iter().find(|(c, _)| c == name) {
                        return Some(CtorInfo {
                            arity: fields.len(),
                            type_name: n.to_string(),
                            fields: names.clone(),
                        });
                    }
                }
                None
            })
    }
}
