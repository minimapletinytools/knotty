//! Tests that a drawing with a kept scene session (`KeptScene` in `drawing.rs`)
//! publishes what a drawing without one publishes, and a benchmark of the two.
use super::preview::PreviewRequest;
use super::*;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

/// One drawing file opened by an editor.
struct Side {
    dir: PathBuf,
    drawing: Drawing,
    editor: Editor,
    /// The `live_whip_anchors` of every update that `update` sends.
    live_whip_anchors: bool,
    /// The `fast_evaluator` of every update that `update` sends.
    fast_evaluator: bool,
}
/// How a `Side` evaluates its scenes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Scenes {
    /// In a session of each render.
    Fresh,
    /// In a kept session of Twine's own evaluator.
    Kept,
    /// In a kept session of `twine::fast`.
    Fast,
}
/// The two kinds of kept session. Each test of a kept session runs with
/// both.
const KEPT: [Scenes; 2] = [Scenes::Kept, Scenes::Fast];
impl Side {
    fn new(source: &str, scenes: Scenes) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "knot-kept-scene-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Drawing.knot");
        std::fs::write(&path, source).unwrap();
        let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let drawing = match scenes {
            Scenes::Kept => Drawing::new(path, &library, None),
            Scenes::Fast => Drawing::with_fast_evaluator(path, &library),
            Scenes::Fresh => Drawing::without_kept_scene(path, &library),
        }
        .unwrap();
        assert!(drawing.error().is_none(), "{:?}", drawing.error());
        Self {
            dir,
            drawing,
            editor: Editor::new(false),
            live_whip_anchors: false,
            fast_evaluator: false,
        }
    }
    fn snapshot(&self) -> String {
        self.drawing.last_good().unwrap().snapshot.id().into()
    }
    fn render(&self) -> &crate::drawing::Render {
        self.drawing.last_good().unwrap()
    }
    fn preview(&mut self, request: PreviewRequest) -> Value {
        self.editor.preview(&mut self.drawing, request)
    }
    fn update(&mut self, value: Value) -> Value {
        let snapshot = self.snapshot();
        self.preview(PreviewRequest::Update {
            session: "drag".into(),
            snapshot,
            value,
            live_whip_anchors: self.live_whip_anchors,
            fast_evaluator: self.fast_evaluator,
        })
    }
    /// The whips of the displayed render, as the app sends them.
    fn whips(&self) -> Value {
        json!(self.render().whips)
    }
    /// The whips of a drawing that opens the file of this one: the anchors
    /// of a render that found them itself.
    fn whips_of_the_file(&self) -> Value {
        let source = std::fs::read_to_string(self.drawing.path()).unwrap();
        Side::new(&source, Scenes::Kept).whips()
    }
    fn begin_geometry(&mut self, key: &str) {
        let snapshot = self.snapshot();
        let begun = self.preview(PreviewRequest::BeginGeometry {
            session: "drag".into(),
            snapshot,
            key: key.into(),
            route: None,
        });
        assert_eq!(begun["ok"], true, "{begun}");
    }
    fn begin_whip(&mut self, index: usize, key: &str) {
        let snapshot = self.snapshot();
        let begun = self.preview(PreviewRequest::BeginWhip {
            session: "drag".into(),
            snapshot,
            index,
            key: Some(key.into()),
        });
        assert_eq!(begun["ok"], true, "{begun}");
    }
    /// Send one update, assert that it rendered, and return the
    /// `whip_anchors` and the `whips_steps` of its timings.
    fn drag(&mut self, value: Value) -> (String, u64) {
        let response = self.update(value);
        assert_eq!(response["ok"], true, "{response}");
        let render = &response["timings"]["save"]["render"];
        (
            render["whip_anchors"].as_str().unwrap().to_owned(),
            render["whips_steps"].as_u64().unwrap(),
        )
    }
    /// End the preview with OK (`keep`) or Cancel and return the response.
    fn finish(&mut self, keep: bool) -> Value {
        let session = "drag".into();
        let response = self.preview(if keep {
            PreviewRequest::Accept { session }
        } else {
            PreviewRequest::Cancel { session }
        });
        assert_eq!(response["ok"], true, "{response}");
        response
    }
    /// The key of the node with `id` in the displayed scene.
    fn key(&self, id: &str) -> String {
        fn find(node: &Value, id: &str) -> Option<String> {
            if node["id"] == id {
                return node["key"].as_str().map(Into::into);
            }
            node["children"]
                .as_array()?
                .iter()
                .find_map(|child| find(child, id))
        }
        find(&self.render().scene, id).unwrap_or_else(|| panic!("no node {id}"))
    }
    /// The `commands` of the path at `key`, with `(dx, dy)` added to the
    /// first control point of its first curve.
    fn moved_handle(&self, key: &str, dx: f64, dy: f64) -> Value {
        let mut commands =
            crate::find_node(&self.render().scene, key).unwrap()["props"]["commands"].clone();
        for (index, delta) in [(1, dx), (2, dy)] {
            let coordinate = &mut commands[1][index];
            *coordinate = json!(coordinate.as_f64().unwrap() + delta);
        }
        json!({ "commands": commands })
    }
    /// The value the app sends when a drag scales the shape at `key` by
    /// `scale` about the origin and then moves it by `(dx, dy)`: the
    /// geometry fields of the node, as `affine` of `web/geometry.js` gives
    /// them. A `scale` of 1 is a move of the whole shape.
    fn transformed(&self, key: &str, scale: f64, dx: f64, dy: f64) -> Value {
        let node = crate::find_node(&self.render().scene, key).unwrap();
        let props = &node["props"];
        let (x, y) = (|n: &Value| json!(scale * n.as_f64().unwrap() + dx), |n: &Value| {
            json!(scale * n.as_f64().unwrap() + dy)
        });
        let size = |n: &Value| json!(scale * n.as_f64().unwrap());
        let pairs = |list: &Value, skip: usize| -> Vec<Value> {
            let list = list.as_array().unwrap().iter().enumerate();
            list.map(|(index, n)| match index.checked_sub(skip) {
                None => n.clone(),
                Some(place) if place % 2 == 0 => x(n),
                Some(_) => y(n),
            })
            .collect()
        };
        let each = |list: &Value, skip: usize| -> Value {
            list.as_array().unwrap().iter().map(|item| json!(pairs(item, skip))).collect()
        };
        match node["kind"].as_str().unwrap() {
            "rect" => json!({
                "x": x(&props["x"]), "y": y(&props["y"]),
                "width": size(&props["width"]), "height": size(&props["height"]),
            }),
            "circle" => json!({ "cx": x(&props["cx"]), "cy": y(&props["cy"]), "r": size(&props["r"]) }),
            "text" => json!({
                "x": x(&props["x"]), "y": y(&props["y"]), "font.size": size(&props["font.size"]),
            }),
            "polygon" => json!({ "points": each(&props["points"], 0) }),
            "path" => json!({ "commands": each(&props["commands"], 1) }),
            kind => panic!("no geometry for {kind}"),
        }
    }
    /// Everything the app shows of the drawing: the parts of the response
    /// payload that do not name the file or the snapshot.
    fn shown(&self, response: &Value) -> Value {
        let payload = crate::scene_response::payload(&self.drawing, &self.editor, false, None);
        let render = self.render();
        // An error names the revision of its module, and the two drawings
        // number their revisions from one counter of the process.
        let reason = response["reason"].as_str().map(|reason| {
            let mut parts = reason.split("ModuleRevisionId(");
            let first = parts.next().unwrap().to_owned();
            parts.fold(first, |text, part| {
                text + "ModuleRevisionId(" + part.trim_start_matches(|c: char| c.is_ascii_digit())
            })
        });
        json!({
            "ok": response["ok"], "reason": reason, "closed": response["closed"],
            "scene": payload["scene"], "svg": payload["svg"], "whips": payload["whips"],
            "source": payload["source"], "error": payload["error"], "canUndo": payload["canUndo"],
            "sourceRootKey": payload["sourceRootKey"],
            "renderScene": *render.scene, "renderSvg": render.svg,
            "file": std::fs::read_to_string(self.drawing.path()).unwrap(),
        })
    }
}
impl Drop for Side {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The same drawing opened twice: `kept` has a kept scene session and
/// `fresh` has none. `step` runs one action on both and compares what they
/// show.
struct Pair {
    kept: Side,
    fresh: Side,
    /// The `timings.save.render.kept.mode` of every step of `kept` that rendered.
    modes: Vec<String>,
}
impl Pair {
    fn new(source: &str, scenes: Scenes) -> Self {
        let pair = Self {
            kept: Side::new(source, scenes),
            fresh: Side::new(source, Scenes::Fresh),
            modes: vec![],
        };
        let evaluator = if scenes == Scenes::Fast { "fast" } else { "twine" };
        assert_eq!(pair.kept.render().timings.kept.evaluator, evaluator);
        assert_eq!(pair.kept.render().timings.kept.evaluator_fallbacks, 0);
        assert_eq!(pair.kept.render().timings.kept.mode, "new");
        assert_eq!(pair.fresh.render().timings.kept.mode, "off");
        assert_eq!(pair.kept.shown(&json!({})), pair.fresh.shown(&json!({})));
        pair
    }
    /// Run `action` on both sides and return the response of `kept`.
    fn step(&mut self, what: &str, action: impl Fn(&mut Side) -> Value) -> Value {
        let kept = action(&mut self.kept);
        let fresh = action(&mut self.fresh);
        let (shown, expected) = (self.kept.shown(&kept), self.fresh.shown(&fresh));
        // Compare the parts first: a whole scene is too long to read.
        for part in ["ok", "reason", "error", "source", "file", "whips", "svg"] {
            assert_eq!(shown[part], expected[part], "{what}: {part}");
        }
        assert!(shown == expected, "{what}: the scenes differ");
        if let Some(mode) = kept["timings"]["save"]["render"]["kept"]["mode"].as_str() {
            self.modes.push(mode.into());
        }
        kept
    }
    /// Assert that the kept session evaluated every render since the first
    /// with kept values, and that the fast evaluator handed no render to
    /// Twine's own and started no new session.
    fn kept_every_render(&self) {
        let kept = self.modes.iter().filter(|mode| *mode == "kept").count();
        let timings = &self.kept.render().timings.kept;
        assert_eq!(kept, self.modes.len(), "{:?}", self.modes);
        assert_eq!((timings.evaluator_fallbacks, timings.evaluator_restarts), (0, 0));
    }
    fn ok(&mut self, what: &str, action: impl Fn(&mut Side) -> Value) -> Value {
        let response = self.step(what, action);
        assert_eq!(response["ok"], true, "{what}: {response}");
        response
    }
    fn refused(&mut self, what: &str, action: impl Fn(&mut Side) -> Value) {
        let response = self.step(what, action);
        assert_eq!(response["ok"], false, "{what}: {response}");
    }
    fn begin_geometry(&mut self, key: &str) {
        self.ok("begin geometry", |side| {
            let snapshot = side.snapshot();
            side.preview(PreviewRequest::BeginGeometry {
                session: "drag".into(),
                snapshot,
                key: key.into(),
                route: None,
            })
        });
    }
    fn begin_property(&mut self, key: &str, field: &str) {
        self.ok("begin property", |side| {
            let snapshot = side.snapshot();
            side.preview(PreviewRequest::Begin {
                session: "drag".into(),
                snapshot,
                key: key.into(),
                field: field.into(),
            })
        });
    }
    fn begin_whip(&mut self, index: usize, key: Option<&str>) {
        self.ok("begin whip", |side| {
            let snapshot = side.snapshot();
            side.preview(PreviewRequest::BeginWhip {
                session: "drag".into(),
                snapshot,
                index,
                key: key.map(Into::into),
            })
        });
    }
    fn update(&mut self, value: Value) -> Value {
        self.ok(&format!("update {value}"), |side| {
            side.update(value.clone())
        })
    }
    fn finish(&mut self, keep: bool) {
        self.ok(if keep { "OK" } else { "Cancel" }, |side| {
            side.preview(if keep {
                PreviewRequest::Accept {
                    session: "drag".into(),
                }
            } else {
                PreviewRequest::Cancel {
                    session: "drag".into(),
                }
            })
        });
    }
    fn undo(&mut self) {
        self.ok("Undo", |side| {
            let snapshot = side.snapshot();
            side.editor.undo(&mut side.drawing, &snapshot)
        });
    }
    fn key(&self, id: &str) -> String {
        self.kept.key(id)
    }
    fn moved_handle(&self, key: &str, dx: f64, dy: f64) -> Value {
        self.kept.moved_handle(key, dx, dy)
    }
}

const EXAMPLE: &str = include_str!("../../../example-drawing.knot");
const BEZIER: &str = include_str!("../../tests/fixtures/bezier.knot");

#[test]
fn a_bezier_drag_shows_the_same_scenes_with_a_kept_session() {
    KEPT.map(a_bezier_drag);
}
fn a_bezier_drag(scenes: Scenes) {
    let mut pair = Pair::new(BEZIER, scenes);
    let key = "0.0.0";
    assert_eq!(
        crate::find_node(&pair.kept.render().scene, key).unwrap()["kind"],
        "path"
    );
    pair.begin_geometry(key);
    for step in 1..=6 {
        pair.update(pair.moved_handle(key, f64::from(step), -0.5));
    }
    // A request the engine refuses leaves the last preview showing.
    pair.refused("malformed commands", |side| {
        side.update(json!({"commands": [["System.exec", 1, 2]]}))
    });
    pair.update(pair.moved_handle(key, 3.0, 2.0));
    pair.finish(true);
    pair.undo();
    pair.begin_geometry(key);
    pair.update(pair.moved_handle(key, -4.0, 1.0));
    pair.finish(false);
    assert_eq!(pair.kept.shown(&json!({}))["file"], BEZIER);
    pair.kept_every_render();
}

#[test]
fn drags_on_the_example_drawing_show_the_same_scenes_with_a_kept_session() {
    KEPT.map(drags_on_the_example_drawing);
}
fn drags_on_the_example_drawing(scenes: Scenes) {
    let mut pair = Pair::new(EXAMPLE, scenes);
    // A Bézier handle, cancelled.
    let curve = pair.key("snake-curve");
    pair.begin_geometry(&curve);
    for step in 1..=3 {
        pair.update(pair.moved_handle(&curve, 2.0 * f64::from(step), 1.0));
    }
    pair.finish(false);
    // The whole curve, which changes the number of sparkles, kept and undone.
    pair.begin_geometry(&curve);
    for _ in 1..=5 {
        let moved = pair.kept.transformed(&curve, 1.0, 1.5, 0.75);
        pair.update(moved);
    }
    pair.finish(true);
    pair.undo();
    // A property, with a refused value on the way, kept and undone.
    let ribbon = pair.key("snake-ribbon");
    pair.begin_property(&ribbon, "stroke.width");
    for width in [9.5, 10.0, 12.25] {
        pair.update(json!(width));
    }
    pair.refused("not a number", |side| side.update(json!("wide")));
    pair.update(json!(7.0));
    pair.finish(true);
    pair.undo();
    // The scale whip of the shapes on the curve, kept, and the density
    // slider, cancelled.
    let whips = pair.kept.render().whips.clone();
    let scale = whips.iter().position(|whip| whip.kind == "scale").unwrap();
    let owner = whips[scale].keys.as_ref().unwrap()[0].clone();
    pair.begin_whip(scale, Some(&owner));
    for factor in [1.1, 1.3, 0.8] {
        pair.update(json!(factor));
    }
    pair.refused("a negative scale", |side| side.update(json!(-1.0)));
    pair.finish(true);
    let slider = whips.iter().position(|whip| whip.kind == "slider").unwrap();
    pair.begin_whip(slider, Some(&pair.key("snake-curve")));
    for count in [65, 40] {
        pair.update(json!(count));
    }
    pair.finish(false);
    pair.undo();
    assert_eq!(pair.kept.shown(&json!({}))["file"], EXAMPLE);
    pair.kept_every_render();
    assert_eq!(pair.kept.render().timings.kept.fallbacks, 0);
}

#[test]
fn a_revision_that_fails_falls_back_and_the_next_one_keeps_values_again() {
    KEPT.map(a_revision_that_fails);
}
fn a_revision_that_fails(scenes: Scenes) {
    let source = |radius: &str| {
        format!("module Drawing where\nimport KnottyDrawings\nradius :: Float\nradius = {radius}\nprogram = svg 200 100 [circle 20 30 radius, rect 1 2 3 4]\n")
    };
    let mut pair = Pair::new(&source("12"), scenes);
    let save = |pair: &mut Pair, radius: &str| {
        let text = source(radius);
        pair.step(radius, |side| {
            let snapshot = side.snapshot();
            match side.drawing.save_source_profiled(&snapshot, &text) {
                Ok(timings) => json!({"ok": true, "timings": {"save": timings}}),
                Err(reason) => json!({"ok": false, "reason": reason}),
            }
        })
    };
    assert_eq!(save(&mut pair, "13")["ok"], true);
    // The scene is a lazy value, so the error appears while the app decodes
    // the circle, after the kept session returned the drawing's root.
    let failed = save(&mut pair, "error \"no radius\"");
    assert_eq!(failed["ok"], false, "{failed}");
    assert!(
        failed["reason"].as_str().unwrap().contains("no radius"),
        "{failed}"
    );
    for radius in ["14", "15"] {
        assert_eq!(save(&mut pair, radius)["ok"], true);
    }
    assert_eq!(pair.modes, ["kept", "new", "kept"]);
    let timings = &pair.kept.render().timings.kept;
    assert_eq!(timings.fallbacks, 1);
    assert!(timings.steps < timings.fresh_steps, "{timings:?}");
}

#[test]
fn a_long_drag_keeps_the_heap_of_the_kept_session_bounded() {
    KEPT.map(a_long_drag);
}
fn a_long_drag(scenes: Scenes) {
    let mut side = Side::new(BEZIER, scenes);
    let key = "0.0.0";
    let snapshot = side.snapshot();
    let begun = side.preview(PreviewRequest::BeginGeometry {
        session: "drag".into(),
        snapshot,
        key: key.into(),
        route: None,
    });
    assert_eq!(begun["ok"], true, "{begun}");
    let first = side.render().timings.kept.heap_entries;
    let commands =
        crate::find_node(&side.render().scene, key).unwrap()["props"]["commands"].clone();
    let mut largest = 0;
    for step in 1..=200 {
        let mut commands = commands.clone();
        commands[1][1] = json!(40.0 + f64::from(step) * 0.25);
        let response = side.update(json!({ "commands": commands }));
        assert_eq!(response["ok"], true, "{response}");
        let timings = &side.render().timings.kept;
        assert_eq!(timings.mode, "kept", "update {step}: {timings:?}");
        largest = largest.max(timings.heap_entries);
    }
    if scenes == Scenes::Fast {
        // A run of `twine::fast::Rerun` begins with at most twice the bytes
        // its last collection kept, or 1 MiB if that is more, and reports
        // 64 bytes as one entry.
        let timings = &side.render().timings.kept;
        assert!(largest <= (3 * first).max((1 << 20) / 64 + first), "{largest} entries after {first}");
        assert_eq!((timings.evaluator_restarts, timings.evaluator_fallbacks), (0, 0));
    } else {
        assert!(largest <= 3 * first, "{largest} entries after {first}");
    }
}

/// The two drags of `kept_scene_benchmark` that change the scene, 1,000
/// updates each, in one kept session of the fast evaluator. A drawing
/// without a kept session follows at every hundredth update and must show
/// the same scene.
#[test]
#[cfg_attr(debug_assertions, ignore = "takes minutes without optimisation")]
fn a_thousand_updates_of_a_drag_stay_in_one_fast_session_with_a_bounded_heap() {
    type Begin = fn(&mut Pair) -> String;
    type Next = fn(&Pair, &str, usize) -> Value;
    let drags: [(&str, Begin, Next); 2] = [
        (
            "Bézier handle",
            |pair| {
                let key = pair.key("snake-curve");
                pair.begin_geometry(&key);
                key
            },
            |pair, key, step| pair.moved_handle(key, if step % 2 == 0 { 0.5 } else { 0.25 }, 0.25),
        ),
        (
            "stroke.width",
            |pair| {
                let key = pair.key("snake-ribbon");
                pair.begin_property(&key, "stroke.width");
                key
            },
            |_, _, step| json!(9.0 + step as f64 * 0.05),
        ),
    ];
    for (name, begin, next) in drags {
        let mut pair = Pair::new(EXAMPLE, Scenes::Fast);
        let key = begin(&mut pair);
        let (mut largest, mut after_first) = (0, 0);
        for step in 1..=1000 {
            let value = next(&pair, &key, step);
            let response = pair.kept.update(value.clone());
            assert_eq!(response["ok"], true, "{name}: {response}");
            let kept = &pair.kept.render().timings.kept;
            assert_eq!(kept.mode, "kept", "{name}: update {step}: {kept:?}");
            largest = largest.max(kept.heap_entries);
            if step == 1 {
                after_first = kept.heap_entries;
            }
            if step % 100 == 0 {
                let response = pair.fresh.update(value);
                assert_eq!(response["ok"], true, "{name}: {response}");
                assert!(
                    pair.kept.render().scene == pair.fresh.render().scene,
                    "{name}: update {step}"
                );
                assert_eq!(pair.kept.render().svg, pair.fresh.render().svg, "{name}: update {step}");
            }
        }
        let kept = &pair.kept.render().timings.kept;
        println!("{name}: largest heap {largest} entries, {after_first} after the first update, {kept:?}");
        assert_eq!(
            (kept.evaluator_restarts, kept.evaluator_fallbacks, kept.fallbacks),
            (0, 0, 0),
            "{name}: {kept:?}"
        );
        assert!(kept.evaluator_collections > 0, "{name}: {kept:?}");
        // A run begins with at most twice what the last collection kept and
        // adds at most the cells of one evaluation of the scene.
        assert!(largest <= 3 * after_first, "{name}: {largest} entries, {after_first} after the first update");
    }
}

#[test]
fn an_update_chooses_the_evaluator_of_the_renders_that_follow() {
    let mut pair = Pair::new(BEZIER, Scenes::Kept);
    let key = "0.0.0";
    pair.begin_geometry(key);
    let evaluators = |pair: &mut Pair, fast: bool| {
        pair.kept.fast_evaluator = fast;
        (1..=3)
            .map(|step| {
                let moved = pair.moved_handle(key, f64::from(step), if fast { 1.0 } else { 2.0 });
                let kept = &pair.update(moved)["timings"]["save"]["render"]["kept"];
                format!("{} {}", kept["evaluator"].as_str().unwrap(), kept["mode"].as_str().unwrap())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(evaluators(&mut pair, false), ["twine kept", "twine kept", "twine kept"]);
    // The first render of the other evaluator has no values to keep.
    assert_eq!(evaluators(&mut pair, true), ["fast new", "fast kept", "fast kept"]);
    assert_eq!(evaluators(&mut pair, false), ["twine new", "twine kept", "twine kept"]);
    pair.finish(true);
    assert_eq!(pair.kept.render().timings.kept.evaluator, "twine");
}

/// The steps under which a session read only the bindings of the whips of
/// the example drawing. Finding the nodes of its anchors takes millions.
const VALUES_ONLY: u64 = 10_000;

#[test]
fn updates_of_a_drag_reuse_the_whip_anchors_and_its_end_resolves_them() {
    KEPT.map(updates_of_a_drag);
}
fn updates_of_a_drag(scenes: Scenes) {
    for keep in [true, false] {
        let mut side = Side::new(EXAMPLE, scenes);
        let loaded = side.render().timings.clone();
        assert_eq!(loaded.whip_anchors, "resolved");
        assert!(loaded.whips_steps > 100 * VALUES_ONLY, "{loaded:?}");
        let (at_start, curve) = (side.whips(), side.key("snake-curve"));
        side.begin_geometry(&curve);
        for step in 1..=4 {
            let moved = side.moved_handle(&curve, 3.0 * f64::from(step), 1.0);
            let (anchors, steps) = side.drag(moved);
            assert_eq!(anchors, "reused", "update {step}");
            assert!(steps < VALUES_ONLY, "update {step}: {steps} steps");
            assert_eq!(side.whips(), at_start, "update {step}");
        }
        let finished = side.finish(keep);
        // Cancel saves the source of the start, and that render resolves.
        assert_eq!(finished["whip_anchors_ms"].is_number(), keep, "{finished}");
        assert_eq!(side.render().timings.whip_anchors, "resolved");
        assert_eq!(finished["drawing"]["whips"], side.whips_of_the_file());
        assert_eq!(side.whips(), side.whips_of_the_file());
    }
}

#[test]
fn updates_resolve_the_whip_anchors_when_they_ask_for_live_anchors() {
    KEPT.map(updates_with_live_anchors);
}
fn updates_with_live_anchors(scenes: Scenes) {
    let mut side = Side::new(EXAMPLE, scenes);
    side.live_whip_anchors = true;
    let curve = side.key("snake-curve");
    side.begin_geometry(&curve);
    for step in 1..=2 {
        let moved = side.moved_handle(&curve, 3.0 * f64::from(step), 1.0);
        let (anchors, steps) = side.drag(moved);
        assert_eq!(anchors, "resolved", "update {step}");
        assert!(steps > 100 * VALUES_ONLY, "update {step}: {steps} steps");
        assert_eq!(side.whips(), side.whips_of_the_file(), "update {step}");
    }
    let finished = side.finish(true);
    assert!(finished["whip_anchors_ms"].is_null(), "{finished}");
    assert_eq!(side.whips(), side.whips_of_the_file());
}

#[test]
fn a_scale_whip_drag_keeps_its_owner_and_reads_its_value_in_every_update() {
    KEPT.map(a_scale_whip_drag);
}
fn a_scale_whip_drag(scenes: Scenes) {
    let mut side = Side::new(EXAMPLE, scenes);
    let whips = side.render().whips.clone();
    let scale = whips.iter().position(|whip| whip.kind == "scale").unwrap();
    let owner = whips[scale].keys.as_ref().unwrap()[0].clone();
    let shape = |side: &Side| crate::find_node(&side.render().scene, &owner).unwrap().clone();
    let mut shapes = vec![shape(&side)];
    side.begin_whip(scale, &owner);
    for factor in [1.5, 2.0, 0.5] {
        let (anchors, steps) = side.drag(json!(factor));
        assert_eq!(anchors, "reused", "factor {factor}");
        assert!(steps < VALUES_ONLY, "factor {factor}: {steps} steps");
        let whip = &side.whips()[scale];
        assert_eq!(whip["value"], json!(factor));
        assert!(whip["keys"].as_array().unwrap().contains(&json!(owner)));
        // The app measures the element of the owner against the box that
        // the drag asks for, so every update must show the owner at a new size.
        assert!(!shapes.contains(&shape(&side)), "factor {factor}");
        shapes.push(shape(&side));
    }
    side.finish(true);
    assert_eq!(side.whips(), side.whips_of_the_file());
}

#[test]
fn an_update_that_changes_the_nodes_resolves_the_whip_anchors() {
    KEPT.map(an_update_that_changes_the_nodes);
}
fn an_update_that_changes_the_nodes(scenes: Scenes) {
    for keep in [true, false] {
        let mut side = Side::new(EXAMPLE, scenes);
        let whips = side.render().whips.clone();
        let slider = whips.iter().position(|whip| whip.kind == "slider").unwrap();
        let scale = whips.iter().position(|whip| whip.kind == "scale").unwrap();
        let owners = |side: &Side| side.render().whips[scale].keys.as_ref().unwrap().len();
        let at_start = owners(&side);
        side.begin_whip(slider, &side.key("snake-curve"));
        for (count, change) in [(65, 1), (40, -24), (90, 26)] {
            let (anchors, steps) = side.drag(json!(count));
            assert_eq!(anchors, "resolved", "count {count}");
            assert!(steps > 100 * VALUES_ONLY, "count {count}: {steps} steps");
            assert_eq!(owners(&side) as i64 - at_start as i64, change, "count {count}");
            assert_eq!(side.whips(), side.whips_of_the_file(), "count {count}");
        }
        side.finish(keep);
        assert_eq!(owners(&side) as i64 - at_start as i64, if keep { 26 } else { 0 });
        assert_eq!(side.whips(), side.whips_of_the_file());
    }
}

/// The number of nodes in the group of sparkles of the example drawing. The
/// drawing leaves out every sparkle that falls outside the page, and no whip
/// anchors on a sparkle.
fn sparkles(side: &Side) -> usize {
    side.render().scene["children"][3]["children"].as_array().unwrap().len()
}

#[test]
fn a_drag_of_the_whole_curve_reuses_the_whip_anchors_while_the_sparkles_change() {
    KEPT.map(a_drag_of_the_whole_curve);
}
fn a_drag_of_the_whole_curve(scenes: Scenes) {
    for (scale, dx, dy) in [(1.0, 1.5, 0.75), (1.02, 0.0, 0.0)] {
        let mut side = Side::new(EXAMPLE, scenes);
        let (at_start, curve) = (side.whips(), side.key("snake-curve"));
        let mut counts = vec![sparkles(&side)];
        side.begin_geometry(&curve);
        for step in 1..=6 {
            let moved = side.transformed(&curve, scale, dx, dy);
            let (anchors, steps) = side.drag(moved);
            assert_eq!(anchors, "reused", "scale {scale}, update {step}");
            assert!(steps < VALUES_ONLY, "scale {scale}, update {step}: {steps} steps");
            assert_eq!(side.whips(), at_start, "scale {scale}, update {step}");
            // What a search in this update finds: the keys still fit.
            assert_eq!(side.whips(), side.whips_of_the_file(), "scale {scale}, update {step}");
            counts.push(sparkles(&side));
        }
        counts.dedup();
        assert!(counts.len() > 2, "the drag must add or remove sparkles: {counts:?}");
        let finished = side.finish(true);
        assert!(finished["whip_anchors_ms"].is_number(), "{finished}");
        assert_eq!(side.whips(), side.whips_of_the_file());
    }
}

#[test]
fn drags_that_keep_the_nodes_of_the_anchors_reuse_the_whip_anchors() {
    let example = Side::new(EXAMPLE, Scenes::Fast);
    let children = example.render().scene["children"].as_array().unwrap().clone();
    let key = |index: usize| children[index]["key"].as_str().unwrap().to_owned();
    let last = children.len() - 1;
    // The border and a caption moved and resized, the page moved, and the
    // ribbon moved and resized.
    let drags = [
        (key(2), 1.0), (key(2), 1.02), (key(last), 1.0), (key(last), 1.02),
        (key(0), 1.0), (example.key("snake-ribbon"), 1.0), (example.key("snake-ribbon"), 1.02),
    ];
    for (key, scale) in drags {
        let mut side = Side::new(EXAMPLE, Scenes::Fast);
        side.fast_evaluator = true;
        let at_start = side.whips();
        side.begin_geometry(&key);
        for step in 1..=3 {
            let moved = if scale == 1.0 {
                side.transformed(&key, 1.0, 1.5, 0.75)
            } else {
                side.transformed(&key, scale, 0.0, 0.0)
            };
            let (anchors, _) = side.drag(moved);
            assert_eq!(anchors, "reused", "{key} scaled by {scale}, update {step}");
            assert_eq!(side.whips(), at_start, "{key} scaled by {scale}, update {step}");
        }
        side.finish(true);
        assert_eq!(side.whips(), side.whips_of_the_file(), "{key} scaled by {scale}");
    }
}

#[test]
fn anchors_fit_scenes_that_differ_only_where_no_anchor_is() {
    use crate::whips::anchors_fit;
    let node = |key: &str, id: Value, children: Vec<Value>| {
        json!({ "key": key, "kind": if children.is_empty() { "circle" } else { "group" }, "id": id, "children": children })
    };
    let leaf = |key: &str| node(key, Value::Null, vec![]);
    let scene = |sparkles: Vec<Value>, shapes: Vec<Value>| {
        node("", Value::Null, vec![node("0", Value::Null, sparkles), node("1", Value::Null, shapes), leaf("2")])
    };
    let a = scene(vec![leaf("0/0"), leaf("0/1")], vec![leaf("1/0"), leaf("1/1")]);
    let anchored = ["1/0", "2"].into_iter().collect();
    let fits = |b: &Value| anchors_fit(&a, b, &anchored);
    assert!(fits(&a));
    // Children added to, removed from and replaced in the group without an anchor.
    assert!(fits(&scene(vec![leaf("0/0"), leaf("0/1"), leaf("0/2")], vec![leaf("1/0"), leaf("1/1")])));
    assert!(fits(&scene(vec![], vec![leaf("1/0"), leaf("1/1")])));
    assert!(fits(&scene(
        vec![leaf("0/0"), node("0/1", json!("named"), vec![])],
        vec![leaf("1/0"), leaf("1/1")]
    )));
    // Children added to, removed from and replaced in the group with an anchor.
    assert!(!fits(&scene(vec![leaf("0/0"), leaf("0/1")], vec![leaf("1/0"), leaf("1/1"), leaf("1/2")])));
    assert!(!fits(&scene(vec![leaf("0/0"), leaf("0/1")], vec![leaf("1/0")])));
    assert!(!fits(&scene(
        vec![leaf("0/0"), leaf("0/1")],
        vec![node("1/0", json!("named"), vec![]), leaf("1/1")]
    )));
    // A sibling of an anchored node removed, which moves the anchored node.
    let mut shorter = scene(vec![leaf("0/0"), leaf("0/1")], vec![leaf("1/0"), leaf("1/1")]);
    shorter["children"].as_array_mut().unwrap().remove(0);
    assert!(!fits(&shorter));
    // Without anchored keys every scene fits.
    assert!(anchors_fit(&a, &shorter, &Default::default()));
}

/// The median of `values`.
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[(values.len() - 1) / 2]
}

/// Print the medians of the `timings` of a drag with and without a kept
/// session. Each update runs on both drawings in turn, so both medians see
/// the same machine load. Run with
/// `cargo test --release kept_scene_benchmark -- --ignored --nocapture`.
/// `LIVE_WHIP_ANCHORS=1` makes every update find the nodes of the anchored
/// whips, as the "Update whip handles during a drag" option of the app does.
/// `FAST_EVALUATOR=1` gives the kept session the fast evaluator, as the
/// "Fast evaluator (experimental)" option does.
#[test]
#[ignore]
fn kept_scene_benchmark() {
    let updates: usize = std::env::var("UPDATES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(60);
    let live = std::env::var("LIVE_WHIP_ANCHORS").as_deref() == Ok("1");
    let fields: [(&str, &[&str]); 15] = [
        ("kept.compile ms", &["save", "render", "kept", "compile_ms"]),
        ("update total ms", &["total_ms"]),
        ("unravel.total ms", &["unravel", "total_ms"]),
        ("save.total ms", &["save", "total_ms"]),
        ("save.render.scene ms", &["save", "render", "scene_ms"]),
        ("save.render.reuse ms", &["save", "render", "reuse_ms"]),
        ("save.render.whips ms", &["save", "render", "whips_ms"]),
        ("whips steps", &["save", "render", "whips_steps"]),
        ("save.render.svg ms", &["save", "render", "svg_ms"]),
        ("save.publish ms", &["save", "publish_ms"]),
        (
            "kept.evaluate ms",
            &["save", "render", "kept", "evaluate_ms"],
        ),
        (
            "kept.bookkeeping ms",
            &["save", "render", "kept", "bookkeeping_ms"],
        ),
        ("kept.collect ms", &["save", "render", "kept", "collect_ms"]),
        ("scene steps", &["save", "render", "runtime_steps"]),
        (
            "heap entries",
            &["save", "render", "retained_runtime_entries"],
        ),
    ];
    type Begin = fn(&mut Pair) -> String;
    type Next = fn(&Pair, &str, usize) -> Value;
    let drags: [(&str, Begin, Next); 3] = [
        (
            "Bézier handle of snake-curve",
            |pair| {
                let key = pair.key("snake-curve");
                pair.begin_geometry(&key);
                key
            },
            |pair, key, step| pair.moved_handle(key, if step % 2 == 0 { 0.5 } else { 0.25 }, 0.25),
        ),
        (
            "stroke.width of snake-ribbon",
            |pair| {
                let key = pair.key("snake-ribbon");
                pair.begin_property(&key, "stroke.width");
                key
            },
            |_, _, step| json!(9.0 + step as f64 * 0.05),
        ),
        (
            "Shape scale whip",
            |pair| {
                let whips = &pair.kept.render().whips;
                let index = whips.iter().position(|whip| whip.kind == "scale").unwrap();
                let owner = whips[index].keys.as_ref().unwrap()[0].clone();
                pair.begin_whip(index, Some(&owner));
                owner
            },
            |_, _, step| json!(1.0 + step as f64 * 0.01),
        ),
    ];
    let scenes = if std::env::var("FAST_EVALUATOR").as_deref() == Ok("1") {
        Scenes::Fast
    } else {
        Scenes::Kept
    };
    for (name, begin, next) in drags {
        let mut pair = Pair::new(EXAMPLE, scenes);
        pair.kept.live_whip_anchors = live;
        pair.fresh.live_whip_anchors = live;
        let key = begin(&mut pair);
        let mut samples: Vec<[Vec<f64>; 2]> = fields.iter().map(|_| [vec![], vec![]]).collect();
        let (mut modes, mut heaps, mut largest) = (std::collections::BTreeMap::new(), vec![], 0);
        for step in 1..=updates {
            let value = next(&pair, &key, step);
            let responses = [pair.kept.update(value.clone()), pair.fresh.update(value)];
            assert!(
                pair.kept.render().scene == pair.fresh.render().scene,
                "{name}: update {step}"
            );
            assert_eq!(
                pair.kept.render().svg,
                pair.fresh.render().svg,
                "{name}: update {step}"
            );
            for (side, response) in responses.iter().enumerate() {
                assert_eq!(response["ok"], true, "{name}: {response}");
                for (field, (_, path)) in fields.iter().enumerate() {
                    let value = path
                        .iter()
                        .fold(&response["timings"], |value, part| &value[*part]);
                    samples[field][side].push(value.as_f64().unwrap());
                }
            }
            let kept = &pair.kept.render().timings.kept;
            *modes.entry(kept.mode).or_insert(0) += 1;
            largest = largest.max(kept.heap_entries);
            if step == 1 || step % 50 == 0 || step == updates {
                heaps.push((step, kept.heap_entries));
            }
        }
        let kept = &pair.kept.render().timings.kept;
        println!("\n## {name}, {updates} updates, {scenes:?} (median; without a kept session -> with one)");
        for ((label, _), [with, without]) in fields.iter().zip(samples) {
            println!(
                "{label:24} {:>12.2} -> {:>12.2}",
                median(without),
                median(with)
            );
        }
        println!(
            "modes {modes:?}; fallbacks {}; steps of a new kept session {}; affected globals {}/{}; row hits {}; evaluator {}, {} fallbacks, {} restarts, {} collections in {:.2} ms that freed {} entries; largest heap {} entries",
            kept.fallbacks, kept.fresh_steps, kept.affected_globals, kept.globals, kept.row_hits,
            kept.evaluator, kept.evaluator_fallbacks, kept.evaluator_restarts,
            kept.evaluator_collections, kept.evaluator_collect_ms_total, kept.evaluator_freed_entries,
            largest
        );
        println!("heap entries of the kept session at update: {heaps:?}");
    }
}

/// Print the medians of the `timings.unravel` of two drags of `snake-curve`
/// in the example drawing: a move of the whole curve and a drag of one
/// Bézier handle. Run with
/// `UPDATES=200 cargo test --release unravel_benchmark -- --ignored --nocapture`.
#[test]
#[ignore]
fn unravel_benchmark() {
    let updates: usize = std::env::var("UPDATES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(60);
    let fields = [
        "total_ms", "setup_ms", "route_ms", "candidate_check_ms", "validation_ms", "teardown_ms",
        "query_check_ms", "query_link_ms", "query_run_ms", "sites", "queries", "query_cache_hits",
        "query_checks", "query_links", "linked_route_hits",
    ];
    type Next = fn(&Side, &str, usize) -> Value;
    let drags: [(&str, Next); 2] = [
        ("move of snake-curve", |side, key, _| side.transformed(key, 1.0, 0.3, 0.2)),
        ("Bézier handle of snake-curve", |side, key, step| {
            side.moved_handle(key, if step % 2 == 0 { 0.5 } else { 0.25 }, 0.25)
        }),
    ];
    for (name, next) in drags {
        let mut side = Side::new(EXAMPLE, Scenes::Fast);
        let key = side.key("snake-curve");
        side.begin_geometry(&key);
        let mut samples = vec![vec![]; fields.len()];
        for step in 1..=updates {
            let response = side.update(next(&side, &key, step));
            assert_eq!(response["ok"], true, "{name}: {response}");
            // The first update fills the caches that the others read.
            if step > 1 {
                for (field, samples) in fields.iter().zip(&mut samples) {
                    samples.push(response["timings"]["unravel"][*field].as_f64().unwrap());
                }
            }
        }
        println!("\n## {name}, {updates} updates (median of timings.unravel)");
        for (field, samples) in fields.iter().zip(samples) {
            println!("{field:20} {:>10.3}", median(samples));
        }
    }
}
