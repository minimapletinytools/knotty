//! Free the heap entries of a session that nothing can reach any more.
//!
//! A session only appends to its thunks, values and environments. After
//! `Session::advance` replaces the thunks of the affected globals, the values
//! they had stay in the heap with nothing pointing at them. `Session::collect`
//! marks every entry that the session's roots reach, moves the marked entries
//! to the front of each table in their old order, and rewrites every ID the
//! session holds.
//!
//! The roots are the root environment, the thunks of the globals, the shared
//! cells of closed expressions and every cell and value in the memo. A row of
//! the row table (`rows.rs`) is not a root: `collect` keeps it only when its
//! key cells are reachable without it, because no lookup can find it
//! otherwise.
use super::*;

/// What `Session::collect` did.
#[derive(Debug, Default, Clone, Copy)]
pub struct Collected {
    /// The number of heap entries the session holds after the collection.
    pub kept: usize,
    /// The number of heap entries the collection freed.
    pub freed: usize,
}

/// The mark of an entry that no root reaches. After `compact`, a table of
/// marks holds the new index of every kept entry and `DEAD` for the others.
const DEAD: u32 = u32::MAX;
const UNMARKED: u32 = 0;
const MARKED: u32 = 1;

enum Item {
    Thunk(usize),
    Value(usize),
    Env(usize),
}

/// One mark per thunk, value and environment, and the marked entries whose
/// contents `trace` has not visited yet.
struct Marks {
    thunks: Vec<u32>,
    values: Vec<u32>,
    envs: Vec<u32>,
    todo: Vec<Item>,
}
impl Marks {
    fn thunk(&mut self, id: usize) {
        if std::mem::replace(&mut self.thunks[id], MARKED) == UNMARKED {
            self.todo.push(Item::Thunk(id));
        }
    }
    fn value(&mut self, id: usize) {
        if std::mem::replace(&mut self.values[id], MARKED) == UNMARKED {
            self.todo.push(Item::Value(id));
        }
    }
    fn env(&mut self, id: usize) {
        if std::mem::replace(&mut self.envs[id], MARKED) == UNMARKED {
            self.todo.push(Item::Env(id));
        }
    }
}

impl Session {
    /// Free every heap entry that the session's roots do not reach, and
    /// return the counts. Returns `None` and changes nothing when the session
    /// is abandoned, is inside an inspection, tracks dependencies, or holds
    /// more entries than a 32-bit index can number.
    ///
    /// Every `ValueHandle` and `ThunkHandle` taken before the call belongs to
    /// no session afterwards: the readers answer `Outcome::ForeignValue`.
    ///
    /// The time is proportional to the number of entries before the call.
    pub fn collect(&mut self) -> Option<Collected> {
        let before = self.heap_entries();
        if self.abandoned
            || self.inspection.is_some()
            || self.tracking.is_some()
            || before >= DEAD as usize
        {
            return None;
        }
        let mut marks = Marks {
            thunks: vec![UNMARKED; self.thunks.len()],
            values: vec![UNMARKED; self.values.len()],
            envs: vec![UNMARKED; self.envs.len()],
            todo: vec![],
        };
        marks.env(0);
        for thunk in self.globals.values() {
            marks.thunk(thunk.0);
        }
        for cell in self.closed.cells() {
            marks.thunk(cell.0);
        }
        self.memo.ids(
            &mut |cell, marks: &mut Marks| marks.thunk(cell.0),
            &mut |value, marks: &mut Marks| marks.value(value),
            &mut marks,
        );
        self.trace(&mut marks);
        // A row whose key cells are all marked can still be found. Marking
        // its cell can make the key cells of another row reachable, so repeat
        // until a pass marks nothing.
        let mut rows = self.rows.entries();
        loop {
            let waiting = rows.len();
            rows.retain(|(key, cell)| {
                if key.cells().all(|c| marks.thunks[c.0] != UNMARKED) {
                    marks.thunk(cell.0);
                    false
                } else {
                    true
                }
            });
            if rows.len() == waiting {
                break;
            }
            self.trace(&mut marks);
        }

        compact(&mut self.thunks, &mut marks.thunks);
        compact(&mut self.values, &mut marks.values);
        compact(&mut self.envs, &mut marks.envs);
        let thunk = |id: ThunkId| {
            debug_assert_ne!(marks.thunks[id.0], DEAD);
            ThunkId(marks.thunks[id.0] as usize)
        };
        let value = |id: ValueId| {
            debug_assert_ne!(marks.values[id], DEAD);
            marks.values[id] as usize
        };
        let env = |id: EnvId| {
            debug_assert_ne!(marks.envs[id], DEAD);
            marks.envs[id] as usize
        };
        for entry in self.thunks.iter_mut() {
            match &mut entry.state {
                ThunkState::Shared(cell) => *cell = CellId(thunk(cell.owner()).0),
                ThunkState::Pending(Pending::Expr(_, scope) | Pending::DecimalParts(_, scope)) => {
                    *scope = env(*scope)
                }
                ThunkState::Pending(Pending::Apply(function, argument)) => {
                    *function = thunk(*function);
                    *argument = thunk(*argument);
                }
                ThunkState::Pending(Pending::Projection(parts, _)) => *parts = thunk(*parts),
                ThunkState::Pending(Pending::TextList { .. }) | ThunkState::Evaluating(_) => {}
                ThunkState::Done(Ok(done)) => done.value = value(done.value),
                ThunkState::Done(Err(_)) => {}
            }
        }
        for entry in self.values.iter_mut() {
            match entry {
                Value::Lit(_) | Value::Native(_) => {}
                Value::Ctor(_, fields)
                | Value::DecimalRatio(_, _, fields)
                | Value::Tuple(fields)
                | Value::Partial(_, fields) => fields.iter_mut().for_each(|f| *f = thunk(*f)),
                Value::Record(fields) => fields.values_mut().for_each(|f| *f = thunk(*f)),
                Value::Dict(fields) => fields.values_mut().for_each(|f| *f = thunk(*f)),
                Value::Closure(_, _, capture) => capture.scope = env(capture.scope),
                Value::Io(action, _) => match action {
                    IoAction::Pure(a) | IoAction::PutLine(a) => *a = thunk(*a),
                    IoAction::Bind(a, b) => {
                        *a = thunk(*a);
                        *b = thunk(*b);
                    }
                    IoAction::GetLine => {}
                },
            }
        }
        for entry in self.envs.iter_mut() {
            entry.parent = entry.parent.map(env);
            entry.bindings.for_each_mut(|t| *t = thunk(*t));
        }
        self.globals.values_mut().for_each(|t| *t = thunk(*t));
        self.global_refs
            .iter_mut()
            .for_each(|t| *t = t.map(thunk));
        self.closed.remap(thunk);
        self.memo.remap(|cell| CellId(thunk(cell.owner()).0), value);
        self.rows.retain_moved(|cell| {
            let new = marks.thunks[cell];
            (new != DEAD).then_some(new as usize)
        });
        // The handles the session gave out hold IDs from before the move.
        self.id = fresh_session_id();
        let kept = self.heap_entries();
        Some(Collected {
            kept,
            freed: before - kept,
        })
    }

    /// Mark everything that the entries in `marks.todo` reach.
    fn trace(&self, marks: &mut Marks) {
        while let Some(item) = marks.todo.pop() {
            match item {
                Item::Thunk(id) => match &self.thunks[id].state {
                    ThunkState::Shared(cell) => marks.thunk(cell.0),
                    ThunkState::Pending(
                        Pending::Expr(_, scope) | Pending::DecimalParts(_, scope),
                    ) => marks.env(*scope),
                    ThunkState::Pending(Pending::Apply(function, argument)) => {
                        marks.thunk(function.0);
                        marks.thunk(argument.0);
                    }
                    ThunkState::Pending(Pending::Projection(parts, _)) => marks.thunk(parts.0),
                    ThunkState::Pending(Pending::TextList { .. })
                    | ThunkState::Evaluating(_)
                    | ThunkState::Done(Err(_)) => {}
                    ThunkState::Done(Ok(done)) => marks.value(done.value),
                },
                Item::Value(id) => match &self.values[id] {
                    Value::Lit(_) | Value::Native(_) => {}
                    Value::Ctor(_, fields)
                    | Value::DecimalRatio(_, _, fields)
                    | Value::Tuple(fields)
                    | Value::Partial(_, fields) => fields.iter().for_each(|f| marks.thunk(f.0)),
                    Value::Record(fields) => fields.values().for_each(|f| marks.thunk(f.0)),
                    Value::Dict(fields) => fields.values().for_each(|f| marks.thunk(f.0)),
                    Value::Closure(_, _, capture) => marks.env(capture.scope),
                    Value::Io(action, _) => match action {
                        IoAction::Pure(a) | IoAction::PutLine(a) => marks.thunk(a.0),
                        IoAction::Bind(a, b) => {
                            marks.thunk(a.0);
                            marks.thunk(b.0);
                        }
                        IoAction::GetLine => {}
                    },
                },
                Item::Env(id) => {
                    let env = &self.envs[id];
                    if let Some(parent) = env.parent {
                        marks.env(parent);
                    }
                    env.bindings.iter().for_each(|(_, t)| marks.thunk(t.0));
                }
            }
        }
    }
}

/// Move the marked entries of `items` to the front in their old order, drop
/// the others, and replace each mark with the new index of its entry or with
/// `DEAD`.
fn compact<T>(items: &mut Vec<T>, marks: &mut [u32]) {
    let mut next = 0;
    for old in 0..items.len() {
        if marks[old] == UNMARKED {
            marks[old] = DEAD;
        } else {
            marks[old] = next as u32;
            items.swap(next, old);
            next += 1;
        }
    }
    items.truncate(next);
}
