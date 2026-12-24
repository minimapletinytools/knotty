//! Decide whether two revisions of a project offer queries the same
//! interface.
use super::*;

/// The modules of one revision of a project, in dependency order with the
/// entry module last, and the text of the entry module.
#[derive(Clone, Copy)]
pub(super) struct Revision<'a> {
    pub modules: &'a [Arc<knot_checker::program::TypedProgram>],
    pub entry_source: &'a str,
}
impl<'a> Revision<'a> {
    pub fn of(context: &'a ProbeContext) -> Self {
        Self {
            modules: &context.type_modules,
            entry_source: &context.entry_source,
        }
    }
}

/// Return true if every query that checks against `old` checks the same way
/// against `new`: the two entry modules declare the same types, instances
/// and names, and every top-level value has the same type scheme.
///
/// Returns true only when the modules before the entry are the same checked
/// programs, the two entry sources are byte for byte the same outside the
/// definitions of functions and values, each changed definition keeps its
/// name, signature and annotations, and `preserve_types` accepts `new`. Any
/// other pair gets false, also one that happens to keep the interface.
pub(super) fn keeps_interface(old: Revision<'_>, new: Revision<'_>) -> bool {
    let (Some((old_entry, old_dependencies)), Some((new_entry, new_dependencies))) =
        (old.modules.split_last(), new.modules.split_last())
    else {
        return false;
    };
    if old_dependencies.len() != new_dependencies.len()
        || old_dependencies
            .iter()
            .zip(new_dependencies)
            .any(|(a, b)| !Arc::ptr_eq(a, b))
    {
        return false;
    }
    if Arc::ptr_eq(old_entry, new_entry) {
        return true;
    }
    let (old_module, new_module) = (&old_entry.canonical, &new_entry.canonical);
    if old_module.name != new_module.name
        || old_module.exposing != new_module.exposing
        || old_module.imports != new_module.imports
        || old_module.decls.len() != new_module.decls.len()
    {
        return false;
    }
    let (old_source, new_source) = (old.entry_source, new.entry_source);
    // The end of the previous declaration in each source.
    let (mut old_at, mut new_at) = (0, 0);
    for (a, b) in old_module.decls.iter().zip(&new_module.decls) {
        if a.span.start < old_at || b.span.start < new_at {
            return false;
        }
        // What is written between two declarations: comments, and whatever
        // the canonical module does not keep.
        match (
            text(old_source, old_at, a.span.start),
            text(new_source, new_at, b.span.start),
        ) {
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
        (old_at, new_at) = (a.span.end, b.span.end);
        match (
            text(old_source, a.span.start, a.span.end),
            text(new_source, b.span.start, b.span.end),
        ) {
            (Some(a), Some(b)) if a == b => continue,
            (Some(_), Some(_)) => {}
            _ => return false,
        }
        let (CDecl::Fn(f), CDecl::Fn(g)) = (&a.node, &b.node) else {
            return false;
        };
        let signature = |f: &CFnDef| f.signature.as_ref().map(|s| s.node.clone());
        if f.name != g.name
            || signature(f) != signature(g)
            || f.annotations.len() != g.annotations.len()
        {
            return false;
        }
        for (x, y) in f.annotations.iter().zip(&g.annotations) {
            match (
                text(old_source, x.value.span.start, x.value.span.end),
                text(new_source, y.value.span.start, y.value.span.end),
            ) {
                (Some(a), Some(b)) if x.key == y.key && a == b => {}
                _ => return false,
            }
        }
    }
    if old_source.get(old_at as usize..) != new_source.get(new_at as usize..) {
        return false;
    }
    preserve_types(old_entry, new_entry).is_ok()
}

fn text(source: &str, start: u32, end: u32) -> Option<&str> {
    source.get(start as usize..end as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str = "module Main exposing (..)

-- sizes
type Size = Small | Large Int

@cleat(\"width\")
width :: Float
width = 12.5

label = \"wide\"

instance Show Size where
  show size = \"size\"

area :: Float -> Float
area height = width * height + 1
";

    fn load(dir: &std::path::Path, source: &str, previous: Option<&ProjectSnapshot>) -> ProjectSnapshot {
        ProjectSnapshot::load_reusing(
            &dir.join("Main.knot"),
            &[],
            &Default::default(),
            Some(source.into()),
            &Default::default(),
            previous,
        )
        .unwrap()
    }
    /// Return what `keeps_interface` says of `ORIGINAL` and `ORIGINAL` with
    /// the first `from` replaced by `to`.
    fn kept(from: &str, to: &str) -> bool {
        let dir = std::env::temp_dir().join(format!(
            "knot-interface-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(ORIGINAL.contains(from));
        let original = load(&dir, ORIGINAL, None);
        let candidate = load(&dir, &ORIGINAL.replacen(from, to, 1), Some(&original));
        let modules = |snapshot: &ProjectSnapshot| {
            snapshot
                .graph
                .modules
                .iter()
                .map(|m| m.program.clone())
                .collect::<Vec<_>>()
        };
        let source = |snapshot: &ProjectSnapshot| snapshot.sources()[snapshot.entry_path()].clone();
        let (old_modules, new_modules) = (modules(&original), modules(&candidate));
        let (old_source, new_source) = (source(&original), source(&candidate));
        let result = keeps_interface(
            Revision {
                modules: &old_modules,
                entry_source: &old_source,
            },
            Revision {
                modules: &new_modules,
                entry_source: &new_source,
            },
        );
        std::fs::remove_dir_all(dir).unwrap();
        result
    }

    #[test]
    fn a_changed_body_with_the_same_type_keeps_the_interface() {
        // A longer literal moves every declaration after it.
        assert!(kept("12.5", "(1250.75)"));
        assert!(kept("\"wide\"", "\"narrow\""));
        assert!(kept("width * height + 1", "height * 2"));
    }

    #[test]
    fn a_change_outside_a_body_or_to_a_type_does_not_keep_the_interface() {
        // The inferred type of `label` changes.
        assert!(!kept("label = \"wide\"", "label = 1"));
        assert!(!kept("Large Int", "Large Float"));
        assert!(!kept("@cleat(\"width\")", "@cleat(\"breadth\")"));
        assert!(!kept("width :: Float\n", ""));
        assert!(!kept("label = \"wide\"", "label = \"wide\"\n\nextra = 1"));
        // Refused although the interface is the same: only the definitions
        // of functions and values may differ.
        assert!(!kept("-- sizes", "-- the sizes"));
        assert!(!kept("show size = \"size\"", "show size = \"a size\""));
    }
}
