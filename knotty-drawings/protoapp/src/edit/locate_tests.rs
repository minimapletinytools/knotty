//! The whip locating unravel (unravel-design.md §8) through the unravels of the
//! drawing library.
use super::*;
use knot_workbench::{
    project::ProjectSnapshot,
    traversal::{OutputRequest, Request},
    unravel::EditLimits,
};

const STORY: &str = include_str!("../../../examples/unravel/03-09-drag-a-group.knot");

/// Locate `object`, an expression for a request for `output`, in `target`.
/// Return the located request without the parentheses and spaces that do not
/// change it, and the reasons of the parts that stopped.
fn locate(
    source: &str,
    output: &str,
    object: (&str, &str),
    target: &str,
    ty: &str,
) -> (String, Vec<String>) {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let snapshot = ProjectSnapshot::load(
        &app.join("Story.knot"),
        &[app.join("..")],
        &Default::default(),
        Some(source.into()),
        &Default::default(),
    )
    .unwrap();
    let engine = new_engine().unwrap();
    let context = engine.context(&snapshot).unwrap();
    let request = Request {
        expression: object.0.into(),
        type_name: object.1.into(),
    };
    let object = OutputRequest {
        output,
        request: &request,
    };
    let found = engine
        .locate(
            &snapshot,
            &context,
            object,
            target,
            ty,
            EditLimits::default(),
        )
        .unwrap();
    let words = found
        .request
        .expression
        .replace(['(', ')'], " ")
        .replace("Prelude.", "");
    (
        words.split_whitespace().collect::<Vec<_>>().join(" "),
        found.stopped,
    )
}

/// A request for the drawing `program` of `Story` that is `exactly` the
/// current value of the object `index`, and open for the rest.
fn object(index: usize) -> String {
    let skip = "(Prelude.Prepend Prelude.anything ".repeat(index);
    let rest = "_ : ".repeat(index);
    format!(
        "case Story.program.children of\n  {rest}node : _ -> Sensitivity.Types.Container.Container {{ kind = Prelude.anything, common = Prelude.anything, children = Sensitivity.List {skip}(Prelude.Prepend (Prelude.exactly node) Prelude.AnyRemainder){} }}",
        ")".repeat(index)
    )
}

#[test]
fn a_selected_window_locates_its_own_entry() {
    for (index, x) in [(0, "45.0"), (1, "105.0"), (2, "165.0")] {
        let (found, stopped) = locate(
            STORY,
            "program",
            (&object(2 + index), "Sensitivity Types.Container"),
            "windows",
            "Sensitivity (List Story.Opening)",
        );
        let skipped = "Prepend Sensitivity.Story.Opening.Any ".repeat(index);
        assert_eq!(
            found,
            format!("Sensitivity.List {skipped}Prepend Sensitivity.Story.Opening.Opening Sensitivity.Float Just {x} Sensitivity.Float Just 45.0 Sensitivity.Float Just 40.0 Sensitivity.Float Just 50.0 AnyRemainder"),
            "{stopped:?}"
        );
        assert_eq!(stopped, Vec::<String>::new());
    }
}

#[test]
fn an_object_that_reads_no_window_leaves_every_window_open() {
    // The door comes after the windows in `children`, so the request for it
    // asks for the length of `windows` and leaves every window open.
    let any = "Prepend Sensitivity.Story.Opening.Any ".repeat(3);
    let after = format!("{any}ExactEnd");
    for (index, expected) in [
        (0, "AnyRemainder"),
        (1, "AnyRemainder"),
        (5, after.as_str()),
    ] {
        let (found, stopped) = locate(
            STORY,
            "program",
            (&object(index), "Sensitivity Types.Container"),
            "windows",
            "Sensitivity (List Story.Opening)",
        );
        assert_eq!(
            found,
            format!("Sensitivity.List {expected}"),
            "{index}: {stopped:?}"
        );
    }
    let (found, stopped) = locate(
        STORY,
        "program",
        (&object(5), "Sensitivity Types.Container"),
        "door",
        "Sensitivity Story.Opening",
    );
    assert_eq!(
        found, "Sensitivity.Story.Opening.Opening Sensitivity.Float Just 130.0 Sensitivity.Float Nothing Sensitivity.Float Just 40.0 Sensitivity.Float Just 70.0",
        "{stopped:?}"
    );
}
