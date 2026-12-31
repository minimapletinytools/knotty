//! Fancy whips (unravel-design.md §8): a control that sets the part of its
//! binding that the selected object comes from.
use super::*;
use crate::whips::{WhipEdit, WhipObject};
use std::{path::PathBuf, sync::atomic::{AtomicU64, Ordering}};

const STORY: &str = include_str!("../../../examples/unravel/09-08-a-whip-on-one-window.knot");

struct App {
    dir: PathBuf,
    drawing: Drawing,
    editor: Editor,
}
impl App {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("knot-fancy-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Story.knot");
        std::fs::write(&path, source).unwrap();
        let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let drawing = Drawing::new(path, &library, None).unwrap();
        assert!(drawing.error().is_none(), "{:?}", drawing.error());
        Self { dir, drawing, editor: Editor::new(false) }
    }
    fn snapshot(&self) -> String {
        self.drawing.last_good().unwrap().snapshot.id().into()
    }
    fn source(&self) -> String {
        std::fs::read_to_string(self.drawing.path()).unwrap()
    }
    /// The value of the first whip for the object `key`, or the reason that
    /// it has none.
    fn value(&mut self, key: &str) -> Value {
        let at = WhipObject { snapshot: self.snapshot(), index: 0, key: key.into() };
        let result = self.editor.whip_value(&self.drawing, &at);
        match result["ok"] == true {
            true => result["value"].clone(),
            false => result["reason"].clone(),
        }
    }
    fn apply(&mut self, key: &str, value: f64) -> Value {
        let edit = WhipEdit { snapshot: self.snapshot(), index: 0, key: Some(key.into()), value };
        self.editor.apply_whip(&mut self.drawing, &edit)
    }
}
impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_value_is_that_of_the_selected_window() {
    let mut app = App::new(STORY);
    assert_eq!([app.value("1"), app.value("2"), app.value("3")], [2, 3, 2]);
    assert_eq!(app.apply("2", 5.0)["ok"], true);
    assert_eq!([app.value("1"), app.value("2"), app.value("3")], [2, 5, 2]);
    assert!(app.value("0").as_str().unwrap().contains("Select the object"));
}

/// The windows change alone also where the whole list is in another group.
#[test]
fn a_window_inside_a_group_keeps_its_own_entry() {
    let nested = STORY.replace("<> facade_windows)", "<> [group facade_windows |> add_transform (Types.Translate 5 0)])");
    assert_ne!(nested, STORY);
    let mut app = App::new(&nested);
    assert_eq!([app.value("1.0"), app.value("1.1")], [2, 3]);
    assert_eq!(app.apply("1.1", 6.0)["ok"], true);
    assert_eq!(app.source(), nested.replace("panes = 3", "panes = (6)"));
}

#[test]
fn several_slider_values_can_fit() {
    let limited = STORY.replace("panes = exactly count }", "panes = exactly (min count 3) }");
    assert_ne!(limited, STORY);
    let mut app = App::new(&limited);
    assert_eq!([app.value("1"), app.value("2")], [2, 3]);
    let fixed = STORY.replace("panes = exactly count }", "panes = anything }");
    let mut app = App::new(&fixed);
    assert!(app.value("1").as_str().unwrap().contains("does not change"));
}

#[test]
fn a_value_outside_the_slider_can_still_change() {
    let mut app = App::new(&STORY.replace("panes = 3", "panes = 9"));
    assert_eq!(app.value("2"), Value::Null);
    assert_eq!(app.apply("2", 6.0)["ok"], true);
    assert_eq!(app.value("2"), 6);
}

#[test]
fn a_preview_changes_the_selected_window_until_it_is_cancelled() {
    for end in ["accept", "cancel"] {
        let mut app = App::new(STORY);
        let mut ask = |action: &str, extra: Value| {
            let mut body = json!({"action": action, "session": "s", "snapshot": app.snapshot()});
            body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let request = serde_json::from_value(body).unwrap();
            let result = app.editor.preview(&mut app.drawing, request);
            assert_eq!(result["ok"], true, "{action}: {result}");
        };
        ask("begin_whip", json!({"index": 0, "key": "2"}));
        for value in [4, 6, 1] {
            ask("update", json!({"value": value}));
        }
        ask(end, json!({}));
        let expected = match end {
            "accept" => STORY.replace("panes = 3", "panes = (1)"),
            _ => STORY.into(),
        };
        assert_eq!(app.source(), expected);
    }
}

#[test]
fn a_fancy_whip_that_cannot_work_says_why() {
    for (from, to, reason) in [
        ("OnNodes facade_windows (IntSlider \"Panes\" 1 6)", "OnNodes facade_windows (ScaleHandle \"Panes\")", "IntSlider only"),
        ("Fancy set_panes", "Fancy (\\n located -> located)", "name of a function"),
        ("Fancy set_panes", "Fancy panes_only", "must take an Int and a located request"),
    ] {
        let source = STORY.replace(from, to);
        assert_ne!(source, STORY);
        let mut app = App::new(&source);
        let shown = app.value("1");
        assert!(shown.as_str().is_some_and(|shown| shown.contains(reason)), "{to}: {shown}");
        assert_eq!(app.apply("1", 3.0)["ok"], false);
        assert_eq!(app.source(), source);
    }
    // No request reaches the target: the whip is on a list that the windows do not use.
    let source = STORY.replace("facade_windows = map draw_window windows", "facade_windows = map draw_window others\n\nothers :: List Opening\nothers = [Opening { x = 45, y = 45, panes = 2 }]");
    let mut app = App::new(&source);
    let shown = app.value("1");
    assert!(shown.as_str().is_some_and(|shown| shown.contains("no part of windows")), "{shown}");
}
