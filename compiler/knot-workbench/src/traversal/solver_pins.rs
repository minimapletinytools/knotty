//! The pins of one attempt. A pin belongs to a place in the source: a checked
//! source node, together with the call that reached it. A node that a pass
//! changed is one place for every call, unless its value depends on a parameter
//! of a function around it (`places.rs`).
//! Source spans locate metadata; they never identify a runtime activation.
use super::*;
use knot_checker::{
    ast::NodeId,
    program::{NodeKind, NodeRef},
};
use std::collections::{HashMap, HashSet};
/// The place that a pin belongs to, and the type of its value.
#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct Identity {
    node: NodeRef,
    /// The scope of the call that reached the node, or [`EVERY_CALL`] for a
    /// node with one pin for every call.
    activation: usize,
    projection: String,
    ty: String,
}
/// The scope outside every function body and every `let`.
const EVERY_CALL: usize = 0;
type ProjectedPin = (TypedValue, Vec<projections::Projection>);

#[derive(Default)]
pub(super) struct Pins {
    /// Source nodes under a request that already fitted during this pass.
    /// They are left alone until the pass ends. Keyed without the type.
    pub(super) held: HashSet<(NodeRef, usize, String)>,
    assignments: HashMap<Identity, TypedValue>,
    partial: HashSet<Identity>,
    /// The expressions of the entry module that have one value for every call.
    /// `decided_for_every_call` reads the module on its first use.
    places: std::cell::OnceCell<places::Places>,
}
/// The expression nodes of a program by the start and end of their spans. A
/// span that two expressions have is `None`: it does not identify a node.
pub(super) type ExpressionNodes = HashMap<(u32, u32), Option<NodeId>>;

/// Read every expression of `program` once. A walk over a source value looks
/// up each literal in it, and a drawing can hold 100,000 of them.
fn expression_nodes(program: &knot_checker::program::TypedProgram) -> ExpressionNodes {
    let mut nodes = ExpressionNodes::new();
    for (node, info) in &program.nodes {
        if matches!(info.kind, NodeKind::Expression) {
            nodes
                .entry((info.span.start, info.span.end))
                .and_modify(|same| *same = None)
                .or_insert(Some(*node));
        }
    }
    nodes
}
impl Walker<'_> {
    pub(super) fn restart_attempt(
        &mut self,
        libraries: &knot_core::Program,
    ) -> Result<(), EditError> {
        self.probes
            .install_candidate(self.snapshot, self.snapshot, libraries)?;
        self.source_pins.restart_attempt();
        self.solver_pins = Pins::default();
        self.proposals.clear();
        self.scopes = vec![BTreeMap::new()];
        self.patches.clear();
        self.patch_via.clear();
        self.spliced.clear();
        self.spliced_calls.clear();
        self.replacements.clear();
        self.recipes.clear();
        self.patch_locations.clear();
        self.changed_spans.clear();
        self.pending.clear();
        self.obligations.clear();
        self.guards.clear();
        self.source_values = Default::default();
        Ok(())
    }
    /// Return the place that a pin at `site` belongs to.
    ///
    /// | Node | Pin |
    /// | --- | --- |
    /// | a pass changed it, and it reads no parameter | one for every call |
    /// | reads a parameter | one for each call: its value can differ between two calls |
    /// | no pass changed it | one for each call: a request can still change it, or a part of it |
    ///
    /// The last row covers a node whose request already fits. In
    /// `y i = if i == 0 then 10 else y (i - 1) + gap i`, a pin of the `1` for
    /// every call would pin each deeper `y (i - 1)`, and no request would reach
    /// the `10`.
    pub(super) fn source_identity(&self, site: &Site) -> Option<Identity> {
        let (root, construction) = if site.synthetic {
            let recipe = site.recipe.as_ref()?;
            (recipe.root.as_ref(), recipe.projection_identity())
        } else {
            (site, String::new())
        };
        let program = self
            .snapshot
            .graph
            .modules
            .iter()
            .map(|m| m.program.as_ref())
            .chain(self.bundled.iter())
            .find(|p| p.canonical.name == root.module)?;
        let node = if std::ptr::eq(program, self.snapshot.graph.entry().program.as_ref()) {
            let span = root.expr.span;
            let nodes = self.entry_nodes.get_or_init(|| expression_nodes(program));
            (*nodes.get(&(span.start, span.end))?)?
        } else {
            let mut matches = program.nodes.iter().filter(|(_, info)| {
                matches!(info.kind, NodeKind::Expression) && info.span == root.expr.span
            });
            let (node, _) = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            *node
        };
        let projection = projections::render("source".into(), &site.projections, None).ok()?;
        Some(Identity {
            node: program.node_ref(node),
            activation: if self.decided_for_every_call(root) {
                EVERY_CALL
            } else {
                root.scope
            },
            projection: format!("{construction}:{projection}"),
            ty: site.ty.as_ref().map(Ty::source).unwrap_or_default(),
        })
    }
    /// True if a pass changed the node at `site` and the node reads no
    /// parameter of a function around it.
    fn decided_for_every_call(&self, site: &Site) -> bool {
        let span = site.expr.span;
        self.patches.contains_key(&(span.start, span.end))
            && self.editable(site)
            && self
                .solver_pins
                .places
                .get_or_init(|| places::Places::of(&self.snapshot.graph.entry().program.canonical))
                .same_in_every_call(span)
    }
    fn assignment(&self, site: &Site, depth: usize) -> (Option<ProjectedPin>, bool) {
        if self.solver_pins.assignments.is_empty()
            && self.solver_pins.partial.is_empty()
        {
            return (None, false);
        }
        if depth >= 128 {
            self.walks.stop_too_deep();
            return (None, false);
        }
        let mut partial = false;
        if let Some(id) = self.source_identity(site) {
            if let Some(value) = self.solver_pins.assignments.get(&id) {
                return (Some((value.clone(), vec![])), false);
            }
            partial = self.solver_pins.partial.contains(&id);
        }
        if !site.projections.is_empty() {
            let mut base = site.clone();
            let path = std::mem::take(&mut base.projections);
            base.ty = path[0].input.clone();
            let (value, partial) = self.assignment(&base, depth + 1);
            if let Some((value, mut prefix)) = value {
                prefix.extend(path);
                return (Some((value, prefix)), false);
            }
            if partial {
                return (None, true);
            }
        }
        if let CExpr::FieldAccess(base, field) = &site.expr.node {
            let projected = site
                .child(base)
                .projected(ProjectionKind::Field(field.clone()), site.ty.clone());
            return self.assignment(&projected, depth + 1);
        }
        let mut aliased = (None, false);
        if site.projections.is_empty() {
            if let CExpr::Var(reference) = site.expr.node.without_type_arguments() {
                if let Ref::Local(name) = reference {
                    if let Some(value) = self.scopes[site.scope].get(name) {
                        aliased = self.assignment(value, depth + 1);
                    }
                } else {
                    let name = syntax::reference(reference, &site.module);
                    {
                        if let Some(f) = self.definition(&name) {
                            if f.params.is_empty() && self.own(&name, &f) {
                                aliased = self.assignment(
                                    &Site {
                                        expr: Arc::new(f.body),
                                        module: name.module,
                                        scope: 0,
                                        ..site.clone()
                                    },
                                    depth + 1,
                                );
                            }
                        }
                    }
                }
            }
        }
        if aliased.0.is_some() {
            aliased
        } else {
            (None, partial || aliased.1)
        }
    }
    pub(super) fn solver_pin_value(
        &mut self,
        site: &Site,
    ) -> Result<Option<TypedValue>, EditError> {
        let Some((value, path)) = self.assignment(site, 0).0 else {
            return Ok(None);
        };
        if path.is_empty() {
            return Ok(Some(value));
        }
        let reference = self.probes.reference(&value)?;
        let source = projections::render(reference, &path, None)?;
        self.probes.declarations.clear();
        let (value, _) = self.probes.evaluate_lazy(&source, site.ty.as_ref())?;
        Ok(Some(value))
    }
    pub(super) fn solver_pinned(&self, site: &Site) -> bool {
        self.assignment(site, 0).0.is_some()
    }
    /// True if a pass pinned this source value or holds it until the pass
    /// ends, whatever type the site carries. A site reached by walking
    /// syntax, not by unravelling, has no type yet.
    pub(super) fn source_value_pinned(&self, site: &Site) -> bool {
        let Some(id) = self.source_identity(site) else {
            return false;
        };
        self.solver_pins
            .held
            .contains(&(id.node.clone(), id.activation, id.projection.clone()))
            || self.solver_pins.assignments.keys().any(|key| {
                key.node == id.node
                    && key.activation == id.activation
                    && key.projection == id.projection
            })
    }
    /// Hold a source node for the rest of this pass.
    pub(super) fn hold_node(&mut self, site: &Site) {
        if let Some(id) = self.source_identity(site) {
            self.solver_pins
                .held
                .insert((id.node, id.activation, id.projection));
        }
    }
    pub(super) fn release_held(&mut self) {
        self.solver_pins.held.clear();
    }
    pub(super) fn is_held(&self, site: &Site) -> bool {
        self.source_identity(site).is_some_and(|id| {
            self.solver_pins
                .held
                .contains(&(id.node, id.activation, id.projection))
        })
    }
    pub(super) fn pin_source(&mut self, site: &Site, current: &str) -> Result<String, EditError> {
        if let Some(value) = self.solver_pin_value(site)? {
            self.probes.reference(&value)
        } else {
            Ok(current.into())
        }
    }
    pub(super) fn reject_partial_solver_pin(&self, site: &Site) -> Result<(), EditError> {
        if self.assignment(site, 0).1 {
            return unsupported("this rule requires a whole-value input state but the source has partial solver pins");
        }
        Ok(())
    }
    pub(super) fn pin_solutions(&mut self) -> Result<(), EditError> {
        for mut site in std::mem::take(&mut self.proposals) {
            let value = self.source_value(&site)?;
            let ty = Ty::from_value(value.value_type());
            site.ty = Some(ty);
            let identity = self.source_identity(&site).ok_or_else(|| {
                EditError::Unsupported(
                    "solver assignment needs an unambiguous checked source node and activation"
                        .into(),
                )
            })?;
            if self.solver_pins.assignments.contains_key(&identity) {
                continue;
            }
            if self.probes.has_structural_fields(&value)? && !self.materialized_assignment(&site) {
                // Structural routes keep independently chosen children fixed.
                // Do not turn a partial aggregate solution into a whole pin.
                self.solver_pins.partial.insert(identity);
                continue;
            }
            let (request, request_type) = self.exact_request(&value)?;
            // Refuse a value that does not equal itself, such as NaN. The pin
            // does not replace the capture provenance of the value.
            if !self.fits(&site, &request, &request_type)? {
                return Err(EditError::ValidationFailed);
            }
            self.obligations.push((site, request, request_type));
            self.solver_pins.assignments.insert(identity, value);
        }
        Ok(())
    }
}
