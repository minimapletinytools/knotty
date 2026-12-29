//! Moving a whole group. A group has no position of its own, so a move is
//! one of three requests, tried in the order of `Route`.
use super::*;
use std::collections::BTreeMap;

/// The way that a move of a group is written in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// Change the `Translate` that the group's transform starts with.
    Translate,
    /// Ask every shape in the group for its new position.
    Data,
    /// Lash `add_transform (Translate dx dy)` onto the group.
    Lash,
}

/// The most shapes in a group whose positions a request names.
const MAX_SHAPES: usize = 200;
/// The name of the library's lasher for transforms and of its cleat at `group`.
const TRANSFORM: &str = "transform";

impl Route {
    pub(super) fn lashing(self) -> Lashing {
        match self {
            Self::Lash => Lashing {
                lashers: vec![TRANSFORM.into()],
                // An unnamed cleat is one that the drawing's author wrote, as
                // in `icon 30 |> cleat`.
                cleats: vec![String::new(), TRANSFORM.into()],
            },
            _ => Lashing::default(),
        }
    }
}

/// A group, with the frames that hold it, as the scene shows it before a move.
#[derive(Clone)]
pub(super) struct Group {
    pub key: Vec<usize>,
    pub node: Value,
    pub frames: Vec<Value>,
}

impl Group {
    /// The request that moves the group by `dx` and `dy`, in the coordinates
    /// of the container that holds it.
    pub fn request(&self, route: Route, dx: f64, dy: f64) -> Result<Request, String> {
        if self.key.is_empty() {
            return Err("This group is the whole drawing.".into());
        }
        let mut operations = operations(&self.node)?;
        let node = match route {
            Route::Translate => {
                let [name, x, y] = &mut operations
                    .first_mut()
                    .and_then(Value::as_array_mut)
                    .ok_or("This group has no Translate.")?[..]
                else {
                    return Err("This group has no Translate.".into());
                };
                if name != "translate" {
                    return Err("This group's transform does not start with a Translate.".into());
                }
                *x = json!(number(x)? + dx);
                *y = json!(number(y)? + dy);
                self.with_transform(operations)?
            }
            Route::Lash => {
                operations.insert(0, json!(["translate", dx, dy]));
                self.with_transform(operations)?
            }
            Route::Data => {
                if shapes(&self.node) > MAX_SHAPES {
                    return Err("This group has too many shapes to move one by one.".into());
                }
                shifted(&self.node, dx, dy)?
            }
        };
        properties::in_frames(&self.key, node, &self.frames)
    }

    /// The request for the group with the transform `operations`, and with
    /// its shapes where they are inside it.
    fn with_transform(&self, operations: Vec<Value>) -> Result<String, String> {
        let children = if shapes(&self.node) > MAX_SHAPES {
            None
        } else {
            Some(children(&self.node, 0.0, 0.0)?)
        };
        container(&json!(operations), children)
    }
}

fn number(value: &Value) -> Result<f64, String> {
    value.as_f64().ok_or_else(|| "Expected a number.".into())
}
fn operations(node: &Value) -> Result<Vec<Value>, String> {
    Ok(node["props"]["transform"].as_array().ok_or("Missing transform.")?.clone())
}
fn nodes(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}
fn shapes(node: &Value) -> usize {
    match node["kind"].as_str() {
        Some("svg" | "group") => nodes(node).iter().map(shapes).sum(),
        _ => 1,
    }
}

fn container(transform: &Value, children: Option<String>) -> Result<String, String> {
    let common = properties::updated(
        "Common",
        &[format!("transform = exactly ({})", decode_field("transform", transform)?.source())],
    );
    let children = children.map_or(String::new(), |c| format!(", children = Sensitivity.List ({c})"));
    Ok(format!(
        "Sensitivity.Types.Node.ContainerNode (Constrictions.anyContainer {{ common = ({common}){children} }})"
    ))
}

/// The request for the children of `node`, each moved by `dx` and `dy`.
fn children(node: &Value, dx: f64, dy: f64) -> Result<String, String> {
    let mut list = "AnyRemainder".to_string();
    for child in nodes(node).iter().rev() {
        list = format!("Prepend ({}) ({list})", shifted(child, dx, dy)?);
    }
    Ok(list)
}

/// The request for `node` moved by `dx` and `dy` in the coordinates outside
/// its own transform. A leading `Translate` takes the move. Otherwise the
/// transform is fixed and the shapes inside it move.
fn shifted(node: &Value, dx: f64, dy: f64) -> Result<String, String> {
    let kind = node["kind"].as_str().unwrap_or("");
    let mut transform = operations(node)?;
    let (mut x, mut y) = (dx, dy);
    if (dx, dy) != (0.0, 0.0) {
        if let Some([name, tx, ty]) = transform.first_mut().and_then(Value::as_array_mut).map(|op| &mut op[..]) {
            if name == "translate" {
                *tx = json!(number(tx)? + dx);
                *ty = json!(number(ty)? + dy);
                (x, y) = (0.0, 0.0);
            }
        }
    }
    if (x, y) != (0.0, 0.0) {
        (x, y) = inside(&transform, x, y)?;
    }
    let transform = json!(transform);
    match kind {
        "group" => container(&transform, Some(children(node, x, y)?)),
        "svg" if (x, y) == (0.0, 0.0) => container(&transform, None),
        "svg" => Err("A nested drawing has no position to change.".into()),
        _ => {
            let mut values = BTreeMap::from([("transform".to_string(), decode_field("transform", &transform)?)]);
            for field in geometry::fields(kind).ok_or("This group holds a shape that cannot be moved.")? {
                match decode_field(field, &moved(field, &node["props"][field], x, y)?) {
                    Ok(value) => {
                        values.insert(field.to_string(), value);
                    }
                    // A list too long for a request. Leave it open if it stays as it is.
                    Err(_) if (x, y) == (0.0, 0.0) => {}
                    Err(error) => return Err(error),
                }
            }
            properties::node_request(kind, &values)
        }
    }
}

/// The value of the geometry field `field` after a move by `x` and `y`.
fn moved(field: &str, value: &Value, x: f64, y: f64) -> Result<Value, String> {
    let row = |row: &Value, skip: usize| -> Result<Value, String> {
        let row = row.as_array().ok_or("Expected coordinates.")?;
        let mut out = row[..skip.min(row.len())].to_vec();
        for (i, n) in row.iter().skip(skip).enumerate() {
            out.push(json!(number(n)? + if i % 2 == 0 { x } else { y }));
        }
        Ok(json!(out))
    };
    let rows = |skip| -> Result<Value, String> {
        let rows = value.as_array().ok_or("Expected coordinates.")?;
        Ok(json!(rows.iter().map(|r| row(r, skip)).collect::<Result<Vec<_>, _>>()?))
    };
    Ok(match field {
        "x" | "cx" | "x1" | "x2" => json!(number(value)? + x),
        "y" | "cy" | "y1" | "y2" => json!(number(value)? + y),
        "points" => rows(0)?,
        "commands" => rows(1)?,
        _ => value.clone(),
    })
}

/// The move by `x` and `y` outside `transform`, in the coordinates inside it.
fn inside(transform: &[Value], x: f64, y: f64) -> Result<(f64, f64), String> {
    let [mut a, mut b, mut c, mut d] = [1.0, 0.0, 0.0, 1.0];
    for operation in transform {
        let argument = |i: usize| number(&operation[i]);
        let [e, f, g, h] = match operation[0].as_str() {
            Some("scale") => [argument(1)?, 0.0, 0.0, argument(2)?],
            Some("rotate") => {
                let (sin, cos) = argument(1)?.to_radians().sin_cos();
                [cos, sin, -sin, cos]
            }
            Some("skewX") => [1.0, 0.0, argument(1)?.to_radians().tan(), 1.0],
            Some("skewY") => [1.0, argument(1)?.to_radians().tan(), 0.0, 1.0],
            _ => [1.0, 0.0, 0.0, 1.0],
        };
        [a, b, c, d] = [a * e + c * f, b * e + d * f, a * g + c * h, b * g + d * h];
    }
    let area = a * d - b * c;
    if area.abs() < 1e-9 {
        return Err("This group's transform has no area.".into());
    }
    Ok(((d * x - c * y) / area, (a * y - b * x) / area))
}

/// Evaluate the scene of a candidate edit.
fn scene(edit: &knot_workbench::traversal::SourceEdit) -> Result<Value, String> {
    let mut run = crate::scene_rerun::SceneRerun::new(false, crate::drawing::render_limits());
    let name = knot_core::GlobalName {
        module: edit.candidate_snapshot().graph.entry().program.canonical.name.clone(),
        name: "program".into(),
    };
    let root = run
        .evaluate(edit.candidate_program(), &name)
        .map_err(|_| "The moved drawing does not evaluate.")?;
    let reader = run.read_values().ok_or("The moved drawing does not evaluate.")?;
    crate::drawing_value::decode(reader, root, None)
}

/// True if `a` and `b` show the same, apart from the node at `key`.
fn same_elsewhere(a: &Value, b: &Value, key: &str) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            if x.contains_key("kind") && a["key"] == key && b["key"] == key {
                return true;
            }
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same_elsewhere(v, w, key)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| same_elsewhere(v, w, key))
        }
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap_or(f64::NAN), y.as_f64().unwrap_or(f64::NAN));
            x == y || (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0)
        }
        _ => a == b,
    }
}

const MOVES_OTHERS: &str = "Moving this group would also move other parts of the drawing. \
    Write |> cleat after the use of this group to let it move on its own.";

/// What `plan` answers for one direction.
type Answer = Result<(), String>;

/// Choose the route for a move of `group`, the node `key` of `before`, and
/// say in which directions it can move. `probes` has the move to try for
/// each direction. `attempt` prepares the edit for a request.
///
/// | Order | Route | Condition |
/// | --- | --- | --- |
/// | 1 | `Translate` | The group's transform starts with a `Translate` that can change. |
/// | 2 | `Data` | The edit changes nothing written inside the group's own expression, and nothing else in the drawing moves. |
/// | 3 | `Lash` | Nothing else in the drawing moves. |
/// | 4 | `Data` | Nothing else in the drawing moves. |
///
/// A route that can move the group in both directions goes before one that
/// can move it in one.
pub(super) fn plan(
    group: &Group,
    before: &Value,
    key: &str,
    probes: &BTreeMap<String, (f64, f64)>,
    mut attempt: impl FnMut(Route, Request) -> Result<knot_workbench::traversal::SourceEdit, String>,
) -> (Option<Route>, BTreeMap<String, Answer>) {
    let mut try_route = |route: Route, alone: bool| -> BTreeMap<String, Result<_, String>> {
        probes
            .iter()
            .map(|(name, (dx, dy))| {
                let edit = group.request(route, *dx, *dy).and_then(|request| attempt(route, request));
                let edit = edit.and_then(|edit| {
                    if alone && !same_elsewhere(before, &scene(&edit)?, key) {
                        return Err(MOVES_OTHERS.to_string());
                    }
                    Ok(edit)
                });
                (name.clone(), edit)
            })
            .collect()
    };
    let count = |answers: &BTreeMap<String, Result<knot_workbench::traversal::SourceEdit, String>>| {
        answers.values().filter(|a| a.is_ok()).count()
    };
    let translate = try_route(Route::Translate, false);
    let mut routes = vec![];
    if count(&translate) == probes.len() {
        routes.push((Route::Translate, translate));
    } else {
        let data = try_route(Route::Data, true);
        let lash = try_route(Route::Lash, true);
        // A lash is one patch over the group's expression, which keeps the
        // expression and adds the call after it.
        let own = lash.values().flatten().flat_map(|edit| edit.patches()).find_map(|patch| {
            (patch.replacement.len() > patch.before.len() && patch.replacement.starts_with(&patch.before))
                .then_some(patch.span)
        });
        let typed_inside = own.is_some_and(|own| {
            data.values().flatten().flat_map(|edit| edit.patches()).any(|patch| {
                own.start <= patch.span.start && patch.span.end <= own.end
            })
        });
        routes.push((Route::Translate, translate));
        if typed_inside {
            routes.extend([(Route::Lash, lash), (Route::Data, data)]);
        } else {
            routes.extend([(Route::Data, data), (Route::Lash, lash)]);
        }
    }
    let best = routes.iter().map(|(_, answers)| count(answers)).max().unwrap_or(0);
    let reason = |answers: BTreeMap<String, Result<_, String>>| {
        answers.into_iter().map(|(name, answer)| (name, answer.map(|_| ()))).collect()
    };
    if best == 0 {
        // Report the reason that says what to do, if a route gave it.
        let shared = routes.iter().any(|(_, answers)| {
            answers.values().any(|a| a.as_ref().is_err_and(|reason| reason == MOVES_OTHERS))
        });
        let (_, answers) = routes.into_iter().nth(1).unwrap();
        let mut answers: BTreeMap<String, Answer> = reason(answers);
        if shared {
            answers.values_mut().for_each(|a| *a = Err(MOVES_OTHERS.into()));
        }
        return (None, answers);
    }
    let (route, answers) = routes.into_iter().find(|(_, answers)| count(answers) == best).unwrap();
    (Some(route), reason(answers))
}
