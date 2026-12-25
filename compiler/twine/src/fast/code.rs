//! The compiled form of Core that `fast::Session` evaluates.
use super::heap::{CellId, V};
use crate::machine::RuntimeErrorKind;
use crate::primitive::Prim;
use knot_core::{Field, GlobalName, Literal};
use std::sync::Arc;

/// The index of a node in `Code::nodes`.
pub(super) type NodeId = u32;
/// The index of a pattern in `Code::pats`.
pub(super) type PatId = u32;

/// One compiled expression. A field named `args`, `bindings`, `arms` or
/// `updates` is the start of a run of `len` entries in the vector of `Code`
/// with that role.
#[derive(Clone, Copy, Debug)]
pub(super) enum Node {
    /// An entry of `Code::consts`.
    Const(u32),
    /// The slot `slot` of the frame `depth` parents above the current one.
    Local { depth: u32, slot: u32 },
    /// A cell that exists for the whole session: the cell of a global or of
    /// a closed expression.
    Cell(CellId),
    /// An entry of `Code::lams`.
    Lam(u32),
    /// A call of `function` with the nodes `Code::lists[args..][..len]`.
    App { function: NodeId, args: u32, len: u32 },
    /// A strict primitive on evaluated arguments.
    Prim1 { prim: Prim, a: NodeId },
    Prim2 { prim: Prim, a: NodeId, b: NodeId },
    PrimN { prim: Prim, args: u32, len: u32 },
    /// A primitive that takes no argument.
    Prim0(Prim),
    /// A call of a host function of `Code::hosts` that takes no argument.
    Host0(u32),
    /// A constructor of `Code::ctors` with all its fields.
    Construct { ctor: u32, args: u32, len: u32 },
    Tuple { args: u32, len: u32 },
    /// A record or dictionary of layout `layout`, one node per field in the
    /// order of the layout.
    Record { layout: u32, args: u32 },
    /// `Code::updates[updates..][..len]` gives each replaced field.
    RecordUpdate { base: NodeId, updates: u32, len: u32 },
    /// `Code::lets[bindings..][..len]` gives each slot and its node.
    Let { bindings: u32, len: u32, body: NodeId },
    /// `Code::arms[arms..][..len]` gives each pattern and its body. `strict`
    /// is true if the first pattern needs the value of the scrutinee.
    Case { scrutinee: NodeId, arms: u32, len: u16, strict: bool },
    /// Field `field` of `Code::fields`. `site` is the entry of
    /// `eval::State::sites` that remembers where the field was last found.
    Select { base: NodeId, field: u32, site: u32 },
    /// Field `index` of a tuple.
    SelectIndex { base: NodeId, index: u32 },
    /// Field `field` of the value of a session cell. `cache` is the entry of
    /// `eval::State::caches` that holds the cell of the field once known.
    SelectCell { cell: CellId, field: u32, cache: u32 },
    /// A row site of `Code::rows`. The compiler emits it only where the
    /// machine delays a node.
    Row(u32),
    /// Raise the error `Code::fails[_]`.
    Fail(u32),
}

/// A chain of lambdas compiled as one function.
#[derive(Clone, Copy)]
pub(super) struct Lam {
    /// The number of parameters, which take the first slots of the frame.
    pub arity: u32,
    /// The number of slots of the frame: the parameters and every local
    /// that a `let` or a pattern of the body binds.
    pub slots: u32,
    pub body: NodeId,
}

#[derive(Clone, Copy)]
pub(super) enum Pat {
    Wild,
    /// Bind the matched cell to a slot.
    Bind(u32),
    As(u32, PatId),
    /// An entry of `Code::literals`.
    Lit(u32),
    /// A constructor of `Code::ctors` and `Code::pat_lists[args..][..len]`.
    Ctor { ctor: u32, args: u32, len: u32 },
    Tuple { args: u32, len: u32 },
    /// `Code::pat_fields[fields..][..len]` gives each field and its slot.
    Record { fields: u32, len: u32 },
}

/// The fields of a record or dictionary, in the order of `Field`. A record
/// holds only `Field::Named` fields, so its order is the order of the names.
pub(super) struct Layout {
    /// Indexes into `Code::fields`.
    pub fields: Vec<u32>,
    /// The names of a record's fields. Empty for a dictionary.
    pub names: Vec<String>,
    pub dictionary: bool,
}
impl Layout {
    pub fn find(&self, field: u32) -> Option<u32> {
        self.fields.iter().position(|f| *f == field).map(|i| i as u32)
    }
}

/// A row site: see `Session::share_rows`.
#[derive(Clone, Copy)]
pub(super) struct Row {
    /// The call to evaluate.
    pub node: NodeId,
    /// The depth and slot of each local the call reads.
    pub free: [(u32, u32); 4],
    pub len: u8,
}

#[derive(Default)]
pub(super) struct Code {
    pub nodes: Vec<Node>,
    /// The expression each node was compiled from. An error that a node
    /// raises has the origin of that expression.
    pub exprs: Vec<u32>,
    pub lists: Vec<NodeId>,
    pub lets: Vec<(u32, NodeId)>,
    pub updates: Vec<(u32, NodeId)>,
    pub arms: Vec<(PatId, NodeId)>,
    pub pats: Vec<Pat>,
    pub pat_lists: Vec<PatId>,
    pub pat_fields: Vec<(u32, u32)>,
    pub literals: Vec<Literal>,
    pub lams: Vec<Lam>,
    /// Each constant with a cell that holds it.
    pub consts: Vec<(V, CellId)>,
    pub layouts: Vec<Layout>,
    pub ctors: Vec<Arc<GlobalName>>,
    pub fields: Vec<Field>,
    pub fails: Vec<RuntimeErrorKind>,
    /// Each host function the code calls, with the number of its parameters.
    pub hosts: Vec<(GlobalName, u32)>,
    pub rows: Vec<Row>,
    /// The constructors that primitives build.
    pub prelude: Prelude,
}

/// Indexes into `Code::ctors`.
#[derive(Default, Clone, Copy)]
pub(super) struct Prelude {
    pub true_: u32,
    pub false_: u32,
    pub lt: u32,
    pub eq: u32,
    pub gt: u32,
    pub nil: u32,
    pub cons: u32,
    pub ratio: u32,
    pub nothing: u32,
    pub just: u32,
}
