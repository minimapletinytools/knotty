//! A bundled, checked source file drives the gallery independently of the open drawing.
use knot_canonical::ast::{CDecl, CExpr, CFnDef};
use knot_workbench::{project::ProjectSnapshot, tangle};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, sync::OnceLock};

#[cfg(not(target_os = "wasi"))]
pub fn catalog() -> &'static Value {
    static CATALOG: OnceLock<Value> = OnceLock::new();
    CATALOG.get_or_init(|| build().unwrap_or_else(|reason| json!({ "error": reason })))
}

const FILE: &str = "tangle-stories.knot";
const STORIES: &str = include_str!("../../examples/tangle-stories.knot");

/// A story that shows a whole module instead of one definition.
struct ModuleStory {
    module: &'static str,
    file: &'static str,
    source: &'static str,
    description: &'static str,
}

const MODULE_STORIES: &[ModuleStory] = &[ModuleStory {
    module: "Garden",
    file: "tangle-module.knot",
    source: include_str!("../../examples/tangle-module.knot"),
    description: "A whole module: imports, data types, instances and functions. Hover an import to see what it brings in; open a (default) method or a function to see its definition.",
}];

fn load(source: String) -> Result<ProjectSnapshot, String> {
    load_file(FILE, source)
}

fn load_file(file: &str, source: String) -> Result<ProjectSnapshot, String> {
    ProjectSnapshot::load(
        Path::new(file),
        &[],
        &Default::default(),
        Some(source),
        &Default::default(),
    )
}

/// Byte span of each story's declaration in the bundled module.
fn spans() -> &'static Result<HashMap<String, (usize, usize)>, String> {
    static SPANS: OnceLock<Result<HashMap<String, (usize, usize)>, String>> = OnceLock::new();
    SPANS.get_or_init(|| {
        let snapshot = load(STORIES.into())?;
        Ok(snapshot
            .graph
            .entry()
            .program
            .canonical
            .decls
            .iter()
            .filter_map(|decl| match &decl.node {
                CDecl::Fn(f) => Some((
                    f.name.clone(),
                    (decl.span.start as usize, decl.span.end as usize),
                )),
                _ => None,
            })
            .collect())
    })
}

/// `#story("Group")` or `#story("Group", "Description")`: the group and its optional
/// description. `None` when the definition is not a story.
fn story_annotation(f: &CFnDef) -> Option<Result<(String, Option<String>), String>> {
    let annotation = f.annotations.iter().find(|a| a.key == "story")?;
    let text = |e: &CExpr| match e {
        CExpr::StringLit(s) => Some(s.clone()),
        _ => None,
    };
    Some(match &annotation.value.node {
        CExpr::StringLit(group) => Ok((group.clone(), None)),
        CExpr::Tuple(items) => match items.as_slice() {
            [group, about] => text(&group.node)
                .zip(text(&about.node))
                .map(|(group, about)| (group, Some(about)))
                .ok_or_else(|| format!("Expected #story(\"Group\", \"Description\") on {}", f.name)),
            _ => Err(format!("Expected #story(\"Group\", \"Description\") on {}", f.name)),
        },
        _ => Err(format!("Expected a story group on {}", f.name)),
    })
}

/// The description of `definition` in a checked module, if its story has one.
fn description(snapshot: &ProjectSnapshot, definition: &str) -> Result<Option<String>, String> {
    let story = snapshot.graph.entry().program.canonical.decls.iter().find_map(|decl| match &decl.node {
        CDecl::Fn(f) if f.name == definition => story_annotation(f),
        _ => None,
    });
    Ok(story.transpose()?.and_then(|(_, about)| about))
}

/// Replace one story's declaration with edited text, check the whole module and
/// project the story again. Nothing is saved: a reload restores the original.
/// Errors inside the edited text carry a line and column relative to it.
pub fn edit(definition: &str, source: &str) -> Value {
    if let Some(story) = MODULE_STORIES.iter().find(|s| s.module == definition) {
        return edit_module(story, source);
    }
    let result = (|| -> Result<Value, (String, Option<(usize, usize)>)> {
        let spans = spans().as_ref().map_err(|e| (e.clone(), None))?;
        let &(start, end) = spans
            .get(definition)
            .ok_or_else(|| (format!("Unknown story {definition}."), None))?;
        let module = format!("{}{source}{}", &STORIES[..start], &STORIES[end..]);
        let first = STORIES[..start].matches('\n').count() + 1;
        let lines = source.matches('\n').count() + 1;
        // The rest of the module checked before, so an error outside the edit
        // (say, a parser that gives up later) still belongs to it.
        let located = |reason: String| {
            let at = position(FILE, &reason).map(|(line, column)| {
                if line < first {
                    (1, 1)
                } else if line >= first + lines {
                    (lines, source.lines().last().map_or(1, |l| l.len() + 1))
                } else {
                    (line + 1 - first, column)
                }
            });
            (reason, at)
        };
        let snapshot = load(module).map_err(located)?;
        let graph = tangle::project(&snapshot, definition).map_err(located)?;
        let description = description(&snapshot, definition).map_err(located)?;
        Ok(json!({ "ok": true, "graph": graph, "description": description }))
    })();
    result.unwrap_or_else(|(reason, at)| match at {
        Some((line, column)) => json!({ "ok": false, "reason": reason, "line": line, "column": column }),
        None => json!({ "ok": false, "reason": reason }),
    })
}

/// Check the edited text of a module story and project the module again.
fn edit_module(story: &ModuleStory, source: &str) -> Value {
    let graph = load_file(story.file, source.into())
        .and_then(|snapshot| tangle::project_module(&snapshot));
    match graph {
        Ok(graph) => json!({ "ok": true, "graph": graph, "description": story.description }),
        Err(reason) => match position(story.file, &reason) {
            Some((line, column)) => {
                json!({ "ok": false, "reason": reason, "line": line, "column": column })
            }
            None => json!({ "ok": false, "reason": reason }),
        },
    }
}

/// Request body for [`edit`].
pub fn edit_request(body: &str) -> Value {
    #[derive(serde::Deserialize)]
    struct Edit {
        definition: String,
        source: String,
    }
    match serde_json::from_str::<Edit>(body) {
        Ok(e) => edit(&e.definition, &e.source),
        Err(e) => json!({ "ok": false, "reason": format!("bad story request: {e}") }),
    }
}

/// "tangle-stories.knot:10:3: …" or "tangle-stories.knot: 10:3: …"
fn position(file: &str, reason: &str) -> Option<(usize, usize)> {
    let rest = &reason[reason.find(file)? + file.len()..];
    let mut parts = rest.strip_prefix(':')?.trim_start().splitn(3, ':');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(not(target_os = "wasi"))]
fn build() -> Result<Value, String> {
    let snapshot = load(STORIES.into())?;
    let mut stories = Vec::new();
    for decl in &snapshot.graph.entry().program.canonical.decls {
        if let CDecl::Fn(f) = &decl.node {
            if let Some(story) = story_annotation(f) {
                let (group, description) = story?;
                stories.push(json!({
                    "group": group,
                    "description": description,
                    "graph": tangle::project(&snapshot, &f.name)?,
                }));
            }
        }
    }
    for story in MODULE_STORIES {
        let snapshot = load_file(story.file, story.source.into())?;
        stories.push(json!({
            "group": "Modules",
            "description": story.description,
            "graph": tangle::project_module(&snapshot)?,
        }));
    }
    Ok(json!({ "stories": stories }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story(name: &str) -> String {
        catalog()["stories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["graph"]["definition"] == name)
            .unwrap()["graph"]["source"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn edited_stories_project_again_and_errors_point_into_the_edit() {
        let original = story("operators");
        let unchanged = edit("operators", &original);
        assert_eq!(unchanged["graph"]["source"], original.as_str());
        let changed = edit("operators", &original.replace("b * 3", "b * 7"));
        assert_eq!(changed["ok"], true, "{changed}");
        assert!(changed["graph"]["source"].as_str().unwrap().contains("b * 7"));
        assert_ne!(changed["graph"], unchanged["graph"]);
        let broken = edit("operators", &original.replace("b * 3", "b * \"x\""));
        assert_eq!(broken["ok"], false);
        let line = broken["line"].as_u64().unwrap() as usize;
        assert!(original.lines().nth(line - 1).unwrap().contains("b * 3"), "{broken}");
        let parse = edit("operators", &original.replace("b * 3", "b * ("));
        assert_eq!(parse["ok"], false);
        assert!(parse["line"].is_u64(), "{parse}");
        assert_eq!(edit("missing", "x = 1")["ok"], false);
    }

    #[test]
    fn a_section_is_its_operator_with_one_operand_connected() {
        let result = edit("operator_sections", &story("operator_sections"));
        let mut sections = Vec::new();
        let mut pending = vec![&result["graph"]];
        while let Some(value) = pending.pop() {
            match value {
                serde_json::Value::Object(fields) => {
                    if value["kind"].as_str().is_some_and(|k| k.starts_with("section")) {
                        let inputs = value["inputs"].as_array().unwrap();
                        let open = value["open_inputs"].as_array().unwrap();
                        assert_eq!((inputs.len(), open.len()), (1, 1), "{value}");
                        sections.push(format!(
                            "{} {} {}",
                            value["kind"].as_str().unwrap(),
                            value["label"].as_str().unwrap(),
                            inputs[0]["label"].as_str().unwrap(),
                        ));
                    }
                    pending.extend(fields.values());
                }
                serde_json::Value::Array(items) => pending.extend(items),
                _ => {}
            }
        }
        sections.sort();
        assert_eq!(sections, ["section-left - 10", "section-right + 2"]);
    }
    #[test]
    fn a_type_argument_is_part_of_the_label_of_its_name() {
        let result = edit("type_arguments", &story("type_arguments"));
        let mut labels = Vec::new();
        let mut pending = vec![&result["graph"]];
        while let Some(value) = pending.pop() {
            match value {
                serde_json::Value::Object(fields) => {
                    let label = value["label"].as_str().filter(|label| label.contains('@'));
                    labels.extend(label.map(|label| (label, value["kind"].as_str().unwrap())));
                    pending.extend(fields.values());
                }
                serde_json::Value::Array(items) => pending.extend(items),
                _ => {}
            }
        }
        labels.sort();
        assert_eq!(labels, [("fmap @Maybe @a", "call"), ("mempty @a", "value")]);
    }

    #[test]
    fn a_module_story_has_a_node_for_each_declaration() {
        let stories = catalog()["stories"].as_array().unwrap();
        let graph = &stories.iter().find(|s| s["group"] == "Modules").unwrap()["graph"];
        let nodes = graph["nodes"].as_array().unwrap();
        let of = |kind: &str| nodes.iter().filter(|n| n["kind"] == kind).collect::<Vec<_>>();
        let counts = ["import", "alias", "data", "instance", "function"].map(|k| of(k).len());
        assert_eq!(counts, [2, 1, 4, 5, 3]);

        // An import list limits what the import brings in.
        let names = |n: &Value| n["values"].as_array().unwrap().iter()
            .map(|v| v["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(names(of("import")[1]), ["strip", "justifyLeft"]);
        assert!(names(of("import")[0]).contains(&"lookup".to_owned()));

        let plant = of("data")[1];
        assert_eq!(plant["constructors"][0]["fields"][1], json!({ "name": "blooms", "ty": "Season" }));
        assert_eq!(plant["deriving"], json!(["Eq"]));

        let equality = of("instance")[1];
        assert_eq!(equality["head"], "Eq Size");
        let [own, default] = [0, 1].map(|i| &equality["methods"][i]);
        assert_eq!([&own["origin"], &default["origin"]], ["instance", "default"]);
        assert_eq!(own["graph"]["source"], "(==) (Size a) (Size b) = abs (a - b) < 0.5");
        assert_eq!(default["graph"]["source"], "(/=) x y = not (x == y)");
        assert_eq!(default["graph"]["module"], "Prelude");

        let source = graph["source"].as_str().unwrap();
        assert_eq!(edit("Garden", source)["ok"], true);
        let broken = edit("Garden", &source.replace("default = Spring", "default = 3"));
        assert_eq!(broken["ok"], false);
        assert_eq!(broken["line"], 21, "{broken}");
    }

    #[test]
    fn stories_carry_an_optional_description_that_edits_can_change() {
        let stories = catalog()["stories"].as_array().unwrap();
        assert_eq!(stories[0]["group"], "Start Here");
        let numbers = stories.iter().find(|s| s["graph"]["definition"] == "numbers").unwrap();
        assert!(numbers["description"].is_null());
        let original = story("numbers");
        let described = original.replace(r#"#story("Values")"#, r#"#story("Values", "Literals.")"#);
        assert_eq!(edit("numbers", &described)["description"], "Literals.");
        let malformed = original.replace(r#"#story("Values")"#, r#"#story("Values", 3)"#);
        assert_eq!(edit("numbers", &malformed)["ok"], false);
    }
}
