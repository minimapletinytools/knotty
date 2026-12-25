//! The values and cells of a `fast::Session`, held in vectors and named by
//! index.
use crate::machine::RuntimeError;
use crate::NativeValue;
use knot_core::DecimalLiteral;
use num_bigint::BigInt;
use std::sync::Arc;

/// The index of a cell in `Heap::cells`. Cell 0 is never a real cell: a frame
/// slot that holds 0 is unbound.
pub(super) type CellId = u32;
/// The index in `Heap::words` of a frame: the parent frame, then one cell per
/// slot. The word before the frame holds the number of slots, which
/// `Session::collect` reads to copy the frame. Frame 0 is the frame of code
/// that binds no local: it has no slot and no word before it.
pub(super) type Env = u32;
/// The index in `Heap::words` of a block: a length, then that many cells.
/// Block 0 is the empty block.
pub(super) type Block = u32;

/// The error index of cell 0. The machine reports a read of an unbound slot
/// when it meets it.
pub(super) const UNBOUND: u32 = u32::MAX;

/// A value in weak head normal form. A payload other than a number is an
/// index into a vector of `Heap` or of `code::Code`.
#[derive(Clone, Copy, Debug)]
pub(super) enum V {
    Float(f64),
    Int(i64),
    Unit,
    /// An index into `Heap::strs`.
    Str(u32),
    /// An index into `Heap::ints`.
    Integer(u32),
    /// A constructor of `Code::ctors` and its fields.
    Ctor(u32, Block),
    /// A `Ratio Integer` written as a decimal literal: an index into
    /// `Heap::decimals`.
    Decimal(u32),
    Tuple(Block),
    /// A layout of `Code::layouts` and one cell per field of the layout.
    Record(u32, Block),
    /// A lambda of `Code::lams` and the frame it closes over.
    Closure(u32, Env),
    /// An index into `Heap::partials`.
    Partial(u32),
    Prim(crate::primitive::Prim),
    /// A constructor of `Code::ctors` that takes this many arguments.
    CtorFn(u32, u32),
    /// An index into `Heap::ios`.
    Io(u32),
    /// A host function of `Code::hosts`, which takes at least one argument.
    Host(u32),
    /// A value of a host type: an index into `Heap::natives`.
    Native(u32),
}

/// A lazy cell.
#[derive(Clone, Copy, Debug)]
pub(super) enum Cell {
    Done(V),
    /// A node of `Code::nodes` to evaluate in a frame.
    Delayed(u32, Env),
    /// The body of the global at this position, not compiled yet.
    Global(u32),
    /// The machine is evaluating this node for the cell.
    Evaluating(u32),
    /// An index into `Heap::errors`.
    Failed(u32),
    /// The numerator (part 0) or the denominator (part 1) of the decimal
    /// literal at this index of `Heap::decimals`.
    DecimalPart(u32, u8),
    /// A list of strings not produced yet: an index into `Heap::texts`.
    Text(u32),
}

/// A function with some of its arguments.
#[derive(Clone, Copy)]
pub(super) struct Partial {
    /// A `V::Closure`, `V::Prim`, `V::CtorFn` or `V::Host`.
    pub function: V,
    pub arguments: Block,
}

pub(super) struct Decimal {
    pub literal: Arc<DecimalLiteral>,
    /// A block of the two cells of the `Ratio` constructor.
    pub fields: Block,
}

/// The rest of a list of strings that `primStringToList` or
/// `primStringSplitOn` produces one element at a time.
pub(super) struct Text {
    pub source: Arc<str>,
    /// `None` for `primStringToList`, which splits between characters.
    pub separator: Option<Arc<str>>,
    /// The byte offset of the next element, or `None` after the last one.
    pub offset: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) enum Io {
    Pure(CellId),
    Bind(CellId, CellId),
    PutLine(CellId),
    GetLine,
}

pub(super) struct Heap {
    pub cells: Vec<Cell>,
    pub words: Vec<u32>,
    pub strs: Vec<Box<str>>,
    pub ints: Vec<BigInt>,
    pub partials: Vec<Partial>,
    pub decimals: Vec<Decimal>,
    pub texts: Vec<Text>,
    /// Each action with the node that built it.
    pub ios: Vec<(Io, u32)>,
    pub errors: Vec<RuntimeError>,
    pub natives: Vec<NativeValue>,
    /// The bytes of the strings and integers in `strs` and `ints`.
    payload: usize,
}

impl Heap {
    pub fn new() -> Self {
        Self {
            cells: vec![Cell::Failed(UNBOUND)],
            words: vec![0],
            strs: vec![],
            ints: vec![],
            partials: vec![],
            decimals: vec![],
            texts: vec![],
            ios: vec![],
            errors: vec![],
            natives: vec![],
            payload: 0,
        }
    }
    /// The bytes the heap holds, without the capacity its vectors reserve.
    pub fn bytes(&self) -> usize {
        self.cells.len() * std::mem::size_of::<Cell>()
            + self.words.len() * 4
            + self.partials.len() * std::mem::size_of::<Partial>()
            + (self.strs.len() + self.ints.len()) * 16
            + self.texts.len() * std::mem::size_of::<Text>()
            + self.natives.len() * std::mem::size_of::<NativeValue>()
            + self.payload
    }
    #[inline(always)]
    pub fn cell(&mut self, cell: Cell) -> CellId {
        let id = self.cells.len() as CellId;
        self.cells.push(cell);
        id
    }
    pub fn string(&mut self, text: Box<str>) -> V {
        self.payload += text.len();
        self.strs.push(text);
        V::Str(self.strs.len() as u32 - 1)
    }
    pub fn integer(&mut self, n: BigInt) -> V {
        self.payload += (n.bits() / 8) as usize;
        self.ints.push(n);
        V::Integer(self.ints.len() as u32 - 1)
    }
    /// Allocate a frame with `slots` unbound slots.
    #[inline(always)]
    pub fn frame(&mut self, parent: Env, slots: u32) -> Env {
        let env = self.words.len() + 1;
        self.words.resize(env + 1 + slots as usize, 0);
        self.words[env - 1] = slots;
        self.words[env] = parent;
        env as Env
    }
    /// Allocate a block of `len` cells that the caller fills in.
    #[inline(always)]
    pub fn block(&mut self, len: u32) -> Block {
        if len == 0 {
            return 0;
        }
        let block = self.words.len();
        self.words.resize(block + 1 + len as usize, 0);
        self.words[block] = len;
        block as Block
    }
    pub fn block_of(&mut self, cells: &[CellId]) -> Block {
        let block = self.block(cells.len() as u32);
        self.words[block as usize + 1..][..cells.len()].copy_from_slice(cells);
        block
    }
    /// The number of slots of frame `env`.
    pub fn slots(&self, env: Env) -> u32 {
        match env {
            0 => 0,
            env => self.words[env as usize - 1],
        }
    }
    #[inline(always)]
    pub fn len(&self, block: Block) -> u32 {
        self.words[block as usize]
    }
    /// The cells of `block`.
    #[inline(always)]
    pub fn fields(&self, block: Block) -> &[CellId] {
        let len = self.words[block as usize] as usize;
        &self.words[block as usize + 1..][..len]
    }
    #[inline(always)]
    pub fn field(&self, block: Block, index: u32) -> CellId {
        self.words[(block + 1 + index) as usize]
    }
    #[inline(always)]
    pub fn slot(&self, mut env: Env, depth: u32, slot: u32) -> CellId {
        for _ in 0..depth {
            env = self.words[env as usize];
        }
        self.words[(env + 1 + slot) as usize]
    }
    #[inline(always)]
    pub fn set_slot(&mut self, env: Env, slot: u32, cell: CellId) {
        self.words[(env + 1 + slot) as usize] = cell;
    }
}
