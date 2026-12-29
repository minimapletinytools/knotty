//! Drawing-wide and object-bound controls attached to checked entry-module bindings:
//! integer sliders, and scale handles that multiply a Float from the canvas.
use knot_canonical::ast::{CDecl, CExpr, Ref};
use knot_checker::program::TypedProgram;
use knot_workbench::operation::ValueType;
use std::{collections::HashSet, sync::Arc};
use twine::{Session, ValueView};

#[derive(Clone, serde::Serialize)]
pub struct Slider {
    /// "slider" edits an Int in the panel; "scale" multiplies a Float from a canvas handle.
    pub kind: &'static str,
    #[serde(skip)]
    pub binding: String,
    #[serde(skip)]
    anchor: Option<String>,
    /// The anchor is a `List Node`: the control belongs to every node in it.
    #[serde(skip)]
    anchor_list: bool,
    /// None is drawing-wide. A bound control has one key per occurrence in this snapshot.
    pub keys: Option<Vec<String>>,
    pub label: String,
    pub min: i32,
    pub max: i32,
    pub value: Option<serde_json::Number>,
}

#[derive(serde::Deserialize)]
pub struct WhipEdit {
    pub snapshot: String,
    pub index: usize,
    pub key: Option<String>,
    pub value: f64,
}

impl Slider {
    /// A selected-object control only answers to the objects it is anchored to.
    pub fn owned_by(&self, key: Option<&String>) -> Result<(), String> {
        match &self.keys {
            Some(keys) if !key.is_some_and(|key| keys.contains(key)) => {
                Err("Select the object that owns this control.".into())
            }
            _ => Ok(()),
        }
    }
    /// The request that sets this control's binding to `value`. A whip writes
    /// its binding directly; nothing is reversed through the drawing.
    pub fn request(&self, value: f64) -> Result<knot_workbench::traversal::Request, String> {
        use knot_workbench::traversal::Request;
        if self.kind == "scale" {
            if self.value.is_none() || !value.is_finite() || value <= 0.0 {
                return Err(format!("{} requires a positive number.", self.label));
            }
            return Ok(Request {
                expression: format!("Sensitivity.Float (Just ({value:?}))"),
                type_name: "Sensitivity Float".into(),
            });
        }
        if self.value.is_none()
            || value.fract() != 0.0
            || !(f64::from(self.min)..=f64::from(self.max)).contains(&value)
        {
            return Err(format!(
                "{} requires a value from {} to {}.",
                self.label, self.min, self.max
            ));
        }
        Ok(Request {
            expression: format!("Sensitivity.Int (Just ({}))", value as i64),
            type_name: "Sensitivity Int".into(),
        })
    }
}

fn bound(e: &CExpr) -> Option<i32> {
    match e {
        CExpr::IntLit(n) => i32::try_from(n).ok(),
        CExpr::Negate(arg) => match &arg.node {
            CExpr::IntLit(n) => i32::try_from(-n).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn drawing_ctor(expr: &CExpr, expected: &str) -> bool {
    matches!(expr, CExpr::Ctor(Ref::Imported {module, name}) if module == &["KnottyDrawings"] && name == expected)
}

fn slider(e: &CExpr, binding: &str, program: &TypedProgram) -> Option<Slider> {
    let (mut control, mut anchor, mut anchor_list) = (e, None, false);
    if let CExpr::App(rest, inner) = e {
        if let CExpr::App(ctor, reference) = &rest.node {
            let many = drawing_ctor(&ctor.node, "OnNodes");
            if many || drawing_ctor(&ctor.node, "OnNode") {
                let CExpr::Var(Ref::TopLevel(name)) = &reference.node else {
                    return None;
                };
                let node = |ty: &ValueType| matches!(ty, ValueType::Named(n, args) if n.module == ["Types"] && n.name == "Node" && args.is_empty());
                let ty = ValueType::of_binding(program, name).ok()?;
                let fits = match &ty {
                    ValueType::Named(n, args) if many => {
                        *n == knot_core::prelude("List") && args.len() == 1 && node(&args[0])
                    }
                    ty => !many && node(ty),
                };
                if !fits {
                    return None;
                }
                anchor = Some(name.clone());
                anchor_list = many;
                control = &inner.node;
            }
        }
    }
    if let CExpr::App(ctor, label) = control {
        if drawing_ctor(&ctor.node, "ScaleHandle") {
            let CExpr::StringLit(label) = &label.node else {
                return None;
            };
            // A scale handle lives on the canvas, so it needs something to sit on.
            return anchor.is_some().then(|| Slider {
                kind: "scale",
                binding: binding.into(),
                keys: Some(Vec::new()),
                anchor,
                anchor_list,
                label: label.clone(),
                min: 0,
                max: 0,
                value: None,
            });
        }
    }
    let CExpr::App(rest, high) = control else {
        return None;
    };
    let CExpr::App(rest, low) = &rest.node else {
        return None;
    };
    let CExpr::App(ctor, label) = &rest.node else {
        return None;
    };
    if !drawing_ctor(&ctor.node, "IntSlider") {
        return None;
    }
    let CExpr::StringLit(label) = &label.node else {
        return None;
    };
    let (min, max) = (bound(&low.node)?, bound(&high.node)?);
    (min < max).then(|| Slider {
        kind: "slider",
        binding: binding.into(),
        keys: anchor.as_ref().map(|_| Vec::new()),
        anchor,
        anchor_list,
        label: label.clone(),
        min,
        max,
        value: None,
    })
}

pub fn declared(program: &TypedProgram) -> Vec<Slider> {
    let mut whips = Vec::new();
    for decl in &program.canonical.decls {
        let CDecl::Fn(f) = &decl.node else { continue };
        for a in f.annotations.iter().filter(|a| a.key == "whip") {
            if let Some(control) = slider(&a.value.node, &f.name, program) {
                let wanted = if control.kind == "scale" { "Float" } else { "Int" };
                if ValueType::of_binding(program, &f.name)
                    == Ok(ValueType::Named(knot_core::prelude(wanted), vec![]))
                {
                    whips.push(control);
                }
            }
        }
    }
    whips
}

/// Read the value of every whip of `whips` and return the steps the reading
/// took. With `resolve_anchors`, also set the keys of every anchored whip to
/// the nodes of `scene` that show its anchor, which evaluates `program` in a
/// session of this call. Without it the keys stay as they are and the session
/// evaluates only the bindings of the whips.
pub fn read_values(
    whips: &mut [Slider],
    core: &Arc<knot_core::Program>,
    module: &[String],
    scene: &serde_json::Value,
    source_root_key: &str,
    resolve_anchors: bool,
) -> u64 {
    if whips.is_empty() {
        return 0;
    }
    // Shared bindings retain their identity through lazy evaluation. Avoid merging
    // independent constructor applications through an optional application cache.
    let mut session = Session::new(
        core.clone(),
        twine::Limits {
            application_cache_entries: 0,
            ..Default::default()
        },
    );
    let global = |name: &str| knot_core::GlobalName {
        module: module.to_vec(),
        name: name.into(),
    };
    for whip in whips {
        if let Some(anchor) = whip.anchor.as_ref().filter(|_| resolve_anchors) {
            let mut keys = Vec::new();
            if let (Ok(target), Ok(root), Some(displayed)) = (
                session.evaluate(&global(anchor)),
                session.evaluate(&global("program")),
                crate::find_node(scene, source_root_key),
            ) {
                let find = if whip.anchor_list {
                    crate::drawing_value::anchor_list_keys
                } else {
                    crate::drawing_value::anchor_keys
                };
                if let Ok(found) = find(session.read_values(), root, target, displayed) {
                    keys = found;
                }
            }
            whip.keys = Some(keys);
        }
        if let Ok(handle) = session.evaluate(&global(&whip.binding)) {
            match session.read_values().view(handle) {
                Ok(ValueView::Literal(knot_core::Literal::Int(value))) if whip.kind == "slider" => {
                    whip.value = Some((*value).into());
                }
                Ok(ValueView::Literal(knot_core::Literal::Float(value))) if whip.kind == "scale" => {
                    whip.value = serde_json::Number::from_f64(*value);
                }
                _ => {}
            }
        }
    }
    session.stats().steps
}

/// Copy the keys of `previous` to `whips` and return true, when both declare
/// the same whips in the same order and `anchors_fit` says the keys of
/// `previous`, which belong to the scene `displayed`, also fit `scene`.
/// Otherwise change nothing and return false.
pub fn copy_anchors(
    whips: &mut [Slider],
    previous: &[Slider],
    displayed: &serde_json::Value,
    scene: &serde_json::Value,
) -> bool {
    let same = whips.len() == previous.len()
        && whips.iter().zip(previous).all(|(whip, old)| {
            whip.kind == old.kind
                && whip.binding == old.binding
                && whip.anchor == old.anchor
                && whip.anchor_list == old.anchor_list
        });
    let anchored: HashSet<&str> = previous
        .iter()
        .filter(|whip| whip.anchor.is_some())
        .flat_map(|whip| whip.keys.iter().flatten().map(String::as_str))
        .collect();
    if !same || !anchors_fit(displayed, scene, &anchored) {
        return false;
    }
    for (whip, old) in whips.iter_mut().zip(previous) {
        whip.keys.clone_from(&old.keys);
    }
    true
}

/// True if any whip of `whips` belongs to nodes of the drawing.
pub fn anchored(whips: &[Slider]) -> bool {
    whips.iter().any(|whip| whip.anchor.is_some())
}

/// True if the keys `anchored`, which name nodes of the scene `a`, name the
/// same nodes in the scene `b`. A key is a position, so this holds when the
/// two scenes differ only inside nodes that hold no key of `anchored`: `b`
/// may add, remove, reorder or replace children of such a node. Two nodes are
/// the same when their key, kind and id are equal.
///
/// A node of `b` that a whip would anchor to is missed when it appears
/// inside a node of `a` that held no anchored key.
pub fn anchors_fit(
    a: &serde_json::Value,
    b: &serde_json::Value,
    anchored: &HashSet<&str>,
) -> bool {
    fn children(node: &serde_json::Value) -> &[serde_json::Value] {
        node["children"].as_array().map_or(&[], Vec::as_slice)
    }
    fn holds_anchor(node: &serde_json::Value, anchored: &HashSet<&str>) -> bool {
        node["key"].as_str().is_some_and(|key| anchored.contains(key))
            || children(node).iter().any(|child| holds_anchor(child, anchored))
    }
    let (left, right) = (children(a), children(b));
    let same = a["key"] == b["key"]
        && a["kind"] == b["kind"]
        && a["id"] == b["id"]
        && left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| anchors_fit(a, b, anchored));
    same || !holds_anchor(a, anchored)
}
