//! Deletion asks the parent's children for an arrangement that keeps every
//! child but one. The unravels on the way decide where that child is written.
use super::*;

#[derive(serde::Deserialize, Debug)]
pub struct DeleteRequest {
    pub snapshot: String,
    pub key: String,
}

impl Editor {
    /// Delete the node at `edit.key`. With `check_only`, prepare and validate
    /// the edit without saving it or adding an undo entry.
    ///
    /// The answer's `select` is the key to select afterwards: the node that
    /// takes the deleted one's place, else the one before it, else the parent.
    pub fn delete_node(
        &mut self,
        drawing: &mut Drawing,
        edit: &DeleteRequest,
        check_only: bool,
    ) -> Value {
        let result = (|| -> Result<String, String> {
            if self.active_preview.is_some() {
                return Err("Finish the current property edit first.".into());
            }
            if self.preview {
                return Err("Preview mode does not apply source edits.".into());
            }
            drawing.refresh();
            let render = drawing.check_snapshot(&edit.snapshot)?;
            let key = render.source_key(&edit.key)?;
            let Some((&index, parent_key)) = key.split_last() else {
                return Err("The drawing's root cannot be deleted.".into());
            };
            let (parent_shown, _) = edit
                .key
                .rsplit_once('.')
                .unwrap_or(("", edit.key.as_str()));
            let parent = crate::find_node(&render.scene, parent_shown).ok_or("Unknown node.")?;
            let count = parent["children"]
                .as_array()
                .ok_or("Missing children.")?
                .len();
            if index >= count {
                return Err("Unknown node.".into());
            }
            if key.len() > 32 || key.iter().any(|&i| i > 1000) || count > 1000 {
                return Err("The node is outside the bounded edit traversal.".into());
            }
            // A scene key is the path of child indices in the drawing the
            // program produced, so its last part is the child's old index.
            let kept = (0..count)
                .filter(|&i| i != index)
                .map(|i| format!("From {i} Constrictions.AnyNode"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut container = format!(
                "Constrictions.anyContainer {{ children = Arranged [{kept}] ThenEnd }}"
            );
            for index in parent_key.iter().rev() {
                let mut children =
                    format!("Prepend (Constrictions.ContainerNodeRequest ({container})) AnyRemainder");
                for _ in 0..*index {
                    children = format!("Prepend Constrictions.AnyNode ({children})");
                }
                container = format!(
                    "Constrictions.anyContainer {{ children = Positional ({children}) }}"
                );
            }
            let request = Request {
                expression: container,
                type_name: "Constrictions.ContainerConstriction".into(),
            };
            if self.engine.is_none() {
                self.engine = Some(new_engine().map_err(|e| e.to_string())?);
            }
            self.engine.as_mut().unwrap().set_lashing(Lashing::default());
            let before = render.snapshot.sources()[render.snapshot.entry_path()].clone();
            let prepared = self
                .engine
                .as_ref()
                .unwrap()
                .prepare(
                    &render.snapshot,
                    "program",
                    &request,
                    drawing.roots(),
                    EditLimits::default(),
                )
                .map_err(|e| match e {
                    EditError::RuleFailed => "This shape cannot be deleted on its own: no list in the source has an element for this shape alone. It comes from a computed list, or from a function or a callback that draws it for several values.".to_string(),
                    e => edit_error(e),
                })?;
            if !check_only {
                let previous = drawing.revision();
                drawing.save_prepared_profiled(prepared.snapshot(), &prepared)?;
                self.record_undo(previous, drawing.revision(), before);
            }
            let sibling = |i: usize| {
                if parent_shown.is_empty() {
                    i.to_string()
                } else {
                    format!("{parent_shown}.{i}")
                }
            };
            Ok(if index + 1 < count {
                sibling(index)
            } else if index > 0 {
                sibling(index - 1)
            } else {
                parent_shown.to_string()
            })
        })();
        match result {
            Ok(select) => json!({"ok":true,"select":select,"snapshot":edit.snapshot}),
            Err(reason) => json!({"ok":false,"reason":reason}),
        }
    }
}
