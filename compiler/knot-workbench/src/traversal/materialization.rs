//! Concrete candidates use a bounded value arena, not recursive decoded trees.
//! Deep values print as ordinary local bindings so parser/checker stack depth
//! does not grow with a collection's length. No collection names select policy.
use super::*;
use knot_canonical::ast::CModule;
use knot_checker::record::RecordTable;
use std::collections::HashMap;
use twine::{Session, ThunkHandle, ValueHandle, ValueView};
pub(super) struct Materialized {
    pub edit: String,
}
enum Shape {
    Literal(knot_core::Literal),
    Constructor(GlobalName),
    /// A Prelude list, whose children are its elements in order.
    List,
    Tuple,
    Record(Arc<records::RecordShape>),
}
struct Node {
    shape: Shape,
    children: Vec<usize>,
}
/// The deepest value written inline: the parser and the checker recurse once
/// for each level.
const INLINE_DEPTH: usize = 32;
/// The most values written inline, counting a shared value once for each
/// place it is written.
const INLINE_VALUES: usize = 4096;
enum Work {
    Value(ValueHandle),
    Force(ThunkHandle),
    Finish(ValueHandle, usize, usize),
}
pub(super) fn read(
    session: &mut Session,
    root: ValueHandle,
    module: &CModule,
    records: &records::RecordIndex,
    scope: &RecordTable,
    remaining: &mut usize,
    bytes: usize,
) -> Result<Materialized, EditError> {
    let mut nodes = Vec::<Node>::new();
    let mut known = HashMap::<ValueHandle, (usize, bool)>::new();
    let mut pending = vec![Work::Value(root)];
    let mut results = Vec::new();
    let mut order = Vec::new();
    let mut retained = 0usize;
    while let Some(work) = pending.pop() {
        match work {
            Work::Force(thunk) => pending.push(Work::Value(session.force(thunk)?)),
            Work::Value(value) => {
                if let Some((id, active)) = known.get(&value) {
                    if *active {
                        return unsupported("cyclic values need an explicit source recipe");
                    }
                    results.push(*id);
                    continue;
                }
                *remaining = remaining.checked_sub(1).ok_or_else(|| {
                    EditError::OutOfBudget(
                        "candidate materialization exceeded its value budget".into(),
                    )
                })?;
                let view = session.view(value)?;
                let storage = match &view {
                    ValueView::Literal(knot_core::Literal::String(s)) => s.len(),
                    ValueView::Literal(knot_core::Literal::Integer(n)) => {
                        n.bits().div_ceil(8) as usize
                    }
                    ValueView::Constructor(n, count) => n
                        .name
                        .len()
                        .saturating_add(n.module.iter().map(String::len).sum::<usize>())
                        .saturating_add(count.saturating_mul(std::mem::size_of::<usize>())),
                    ValueView::Tuple(count) => count.saturating_mul(std::mem::size_of::<usize>()),
                    _ => 16,
                };
                retained = retained.saturating_add(64).saturating_add(storage);
                if retained > bytes {
                    return Err(EditError::SourceTooLarge);
                }
                let (shape, count) = match view {
                    ValueView::Literal(l) => (Shape::Literal(l.clone()), 0),
                    ValueView::Constructor(n, count) => (
                        match records.of_ctor(n) {
                            // Print a record positionally if `module` can't name
                            // all of its fields.
                            Some(shape) if fields_in_scope(scope, n) => {
                                Shape::Record(shape.clone())
                            }
                            _ => Shape::Constructor(n.clone()),
                        },
                        count,
                    ),
                    ValueView::Tuple(count) => (Shape::Tuple, count),
                    _ => {
                        return unsupported(
                            "functions, native values and IO have no source materializer",
                        )
                    }
                };
                let id = nodes.len();
                nodes.push(Node {
                    shape,
                    children: vec![],
                });
                known.insert(value, (id, true));
                pending.push(Work::Finish(value, id, count));
                for child in session.children(value, 0, count)?.into_iter().rev() {
                    pending.push(Work::Force(child.handle));
                }
            }
            Work::Finish(value, id, count) => {
                let children = results.split_off(results.len() - count);
                nodes[id].children = children;
                known.insert(value, (id, false));
                results.push(id);
                order.push(id);
            }
        }
    }
    let root = results
        .pop()
        .ok_or_else(|| EditError::Internal("empty materialized graph".into()))?;
    let order = collapse_lists(&mut nodes, &order, root, bytes)?;
    let flat = !inline(&nodes, &order, root);
    Ok(Materialized {
        edit: render(&nodes, &order, root, flat, module, bytes)?,
    })
}
/// Turn each chain of `:` that `root` reaches into one `Shape::List` node.
/// Returns the nodes to write, which are those of `order` that `root` still
/// reaches: a cell in the middle of a chain is no longer a value of its own.
/// `order` lists every node after its children, and so does the result.
fn collapse_lists(
    nodes: &mut [Node],
    order: &[usize],
    root: usize,
    bytes: usize,
) -> Result<Vec<usize>, EditError> {
    let is = |node: &Node, name: &str| {
        matches!(&node.shape, Shape::Constructor(n) if n.module == ["Prelude"] && n.name == name)
    };
    // Read the chains before changing any: two lists can share a tail.
    let mut lists = HashMap::new();
    let mut reached = vec![false; nodes.len()];
    let mut pending = vec![root];
    let mut retained = 0usize;
    while let Some(id) = pending.pop() {
        if std::mem::replace(&mut reached[id], true) {
            continue;
        }
        if is(&nodes[id], ":") || is(&nodes[id], "[]") {
            let mut elements = vec![];
            let mut cell = id;
            while let [element, rest] = nodes[cell].children[..] {
                elements.push(element);
                cell = rest;
            }
            retained = retained.saturating_add(elements.len() * std::mem::size_of::<usize>());
            if retained > bytes {
                return Err(EditError::SourceTooLarge);
            }
            pending.extend(&elements);
            lists.insert(id, elements);
        } else {
            pending.extend(&nodes[id].children);
        }
    }
    for (id, elements) in lists {
        nodes[id].shape = Shape::List;
        nodes[id].children = elements;
    }
    Ok(order.iter().copied().filter(|id| reached[*id]).collect())
}
/// True if `root` is small and shallow enough to write as one expression.
fn inline(nodes: &[Node], order: &[usize], root: usize) -> bool {
    let mut sizes = vec![(0usize, 0usize); nodes.len()];
    for id in order {
        let (mut depth, mut values) = (0, 1usize);
        for child in &nodes[*id].children {
            depth = depth.max(sizes[*child].0);
            values = values.saturating_add(sizes[*child].1);
        }
        sizes[*id] = (depth + 1, values);
    }
    sizes[root].0 <= INLINE_DEPTH && sizes[root].1 <= INLINE_VALUES
}
fn fields_in_scope(scope: &RecordTable, constructor: &GlobalName) -> bool {
    scope
        .of_ctor(&Ref::Imported {
            module: constructor.module.clone(),
            name: constructor.name.clone(),
        })
        .is_none_or(|record| record.hidden.is_empty())
}
pub(super) fn constructor(name: &GlobalName, module: &CModule) -> Result<String, EditError> {
    if name.module == ["Prelude"] {
        return Ok(global_source(name));
    }
    if name.module == module.name {
        return Ok(name.name.clone());
    }
    knot_canonical::env::Env::for_module(&module.imports, None)
        .qualified_spelling(&module.imports, &name.module, &name.name)
        .ok_or_else(|| {
            EditError::Unsupported(format!("no imported constructor recipe for {name:?}"))
        })
}
fn append(out: &mut String, text: &str, limit: usize) -> Result<(), EditError> {
    if out.len().saturating_add(text.len()) > limit {
        return Err(EditError::SourceTooLarge);
    }
    out.push_str(text);
    Ok(())
}
fn node_source(
    node: &Node,
    child: impl Fn(usize) -> String,
    module: &CModule,
    bytes: usize,
) -> Result<String, EditError> {
    let mut out = String::new();
    match &node.shape {
        Shape::Literal(l) => append(&mut out, &Data::Literal(l.clone()).source()?, bytes)?,
        Shape::Constructor(name) => {
            append(&mut out, "(", bytes)?;
            append(&mut out, &constructor(name, module)?, bytes)?;
            for id in &node.children {
                append(&mut out, " ", bytes)?;
                append(&mut out, &child(*id), bytes)?;
            }
            append(&mut out, ")", bytes)?;
        }
        Shape::List | Shape::Tuple => {
            let (open, close) = match node.shape {
                Shape::List => ("[", "]"),
                _ => ("(", ")"),
            };
            append(&mut out, open, bytes)?;
            for (i, id) in node.children.iter().enumerate() {
                if i > 0 {
                    append(&mut out, ", ", bytes)?;
                }
                append(&mut out, &child(*id), bytes)?;
            }
            append(&mut out, close, bytes)?;
        }
        // Braces bind tighter than application, so this needs no parentheses.
        Shape::Record(shape) => {
            append(&mut out, &constructor(&shape.ctor, module)?, bytes)?;
            append(&mut out, " { ", bytes)?;
            for (i, (field, id)) in shape.fields.iter().zip(&node.children).enumerate() {
                if i > 0 {
                    append(&mut out, ", ", bytes)?;
                }
                append(&mut out, field, bytes)?;
                append(&mut out, " = ", bytes)?;
                append(&mut out, &child(*id), bytes)?;
            }
            append(&mut out, " }", bytes)?;
        }
    }
    Ok(out)
}
fn render(
    nodes: &[Node],
    order: &[usize],
    root: usize,
    flat: bool,
    module: &CModule,
    bytes: usize,
) -> Result<String, EditError> {
    if flat {
        let mut leaves = HashMap::new();
        for id in order {
            if nodes[*id].children.is_empty() {
                leaves.insert(
                    *id,
                    node_source(&nodes[*id], |_| unreachable!(), module, bytes)?,
                );
            }
        }
        let mut out = String::from("(let\n");
        for id in order {
            if leaves.contains_key(id) {
                continue;
            }
            let value = node_source(
                &nodes[*id],
                |id| {
                    leaves
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| format!("twineMaterial{id}"))
                },
                module,
                bytes,
            )?;
            append(&mut out, &format!("  twineMaterial{id} = {value}\n"), bytes)?;
        }
        append(&mut out, &format!("in twineMaterial{root})"), bytes)?;
        return Ok(out);
    }
    let mut sources = vec![String::new(); nodes.len()];
    let mut retained = 0usize;
    for id in order {
        let value = node_source(&nodes[*id], |id| sources[id].clone(), module, bytes)?;
        retained = retained.saturating_add(value.len());
        if retained > bytes {
            return Err(EditError::SourceTooLarge);
        }
        sources[*id] = value;
    }
    Ok(std::mem::take(&mut sources[root]))
}
pub(super) fn at_column(
    value: &str,
    source: &str,
    start: usize,
    bytes: usize,
) -> Result<String, EditError> {
    let before = &source[..start];
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count();
    let extra = value
        .bytes()
        .filter(|c| *c == b'\n')
        .count()
        .saturating_mul(column);
    if value.len().saturating_add(extra) > bytes {
        return Err(EditError::SourceTooLarge);
    }
    Ok(value.replace('\n', &format!("\n{}", " ".repeat(column))))
}
