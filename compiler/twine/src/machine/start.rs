//! The state that the sessions of one program share at their start: the
//! thunk of each global, by name and by the expressions that name it.
use super::*;
use std::ops::Index;

/// The start of every session of one program: the thunk of each global, the
/// thunk that each `Kind::Global` expression names and the expressions that
/// call a host function. `Start::new` reads the whole program once. A session
/// that starts from it compares no name: it allocates one thunk for each
/// global and copies one entry for each expression.
pub struct Start {
    program: Arc<Program>,
    /// The thunk of each global of `program`. The globals take the thunks of
    /// a new session in the order of their names.
    globals: Arc<BTreeMap<Global, ThunkId>>,
    /// For each expression of `program`, the thunk of the global it names.
    /// `None` for an expression of another kind and for a name that
    /// `program` does not bind, which fails when a session demands it.
    global_refs: Arc<[Option<ThunkId>]>,
    /// The `Kind::Host` expressions of `program`, in the order of their IDs.
    hosts: Arc<[ExprId]>,
}
impl Start {
    pub fn new(program: Arc<Program>) -> Self {
        let globals: BTreeMap<Global, ThunkId> = program
            .globals
            .keys()
            .cloned()
            .zip((0..).map(ThunkId))
            .collect();
        let global_refs = program
            .expressions
            .iter()
            .map(|expression| match &expression.kind {
                Kind::Global(name) => globals.get(name).copied(),
                _ => None,
            })
            .collect();
        let hosts = program
            .expressions
            .iter()
            .enumerate()
            .filter(|(_, expression)| matches!(expression.kind, Kind::Host(..)))
            .map(|(id, _)| ExprId(id))
            .collect();
        Self {
            program,
            globals: Arc::new(globals),
            global_refs,
            hosts,
        }
    }
    /// The program whose sessions start here.
    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }
    /// Return an error for the first host function that `program` calls and
    /// `hosts` lacks or declares with another signature.
    pub(super) fn link_hosts(&self, hosts: &HostRegistry) -> Result<(), HostLinkError> {
        for id in self.hosts.iter() {
            let Kind::Host(name, signature) = &self.program.expressions[id.0].kind else {
                continue;
            };
            let function = hosts
                .function(name)
                .ok_or_else(|| HostLinkError::MissingFunction(name.clone()))?;
            if function.signature != *signature {
                return Err(HostLinkError::SignatureMismatch(name.clone()));
            }
        }
        Ok(())
    }
}
impl Session {
    /// Create a session in the state of `start`: every global of the
    /// program pending in a thunk of its own.
    pub(super) fn create(start: &Start, limits: Limits, hosts: Arc<HostRegistry>) -> Self {
        let mut s = Self::empty(start.program.clone(), limits, hosts);
        for (name, expression) in start.program.globals.iter() {
            let thunk = s.delay_expression(*expression, 0);
            // `Start::new` numbers the globals from 0 in this order, and the
            // empty session holds no thunk before the first global.
            debug_assert_eq!(start.globals.get(name), Some(&thunk));
        }
        s.globals = GlobalThunks {
            start: start.globals.clone(),
            added: BTreeMap::new(),
        };
        s.global_refs = start.global_refs.iter().copied().collect();
        s
    }
}

/// The thunk of each global of a session, in two layers. `start` holds the
/// globals that the session started with; the sessions of one `Start` share
/// it. `added` holds the globals that the session has installed since. No
/// name is in both.
#[derive(Clone, Default)]
pub(super) struct GlobalThunks {
    start: Arc<BTreeMap<Global, ThunkId>>,
    added: BTreeMap<Global, ThunkId>,
}
// Each feature set of the crate calls only some of these methods.
#[allow(dead_code)]
impl GlobalThunks {
    pub fn get(&self, name: &Global) -> Option<&ThunkId> {
        self.start.get(name).or_else(|| self.added.get(name))
    }
    pub fn contains_key(&self, name: &Global) -> bool {
        self.get(name).is_some()
    }
    pub fn len(&self) -> usize {
        self.start.len() + self.added.len()
    }
    /// Bind `name` to `thunk` and return the thunk it was bound to. A name
    /// of `start` stays there: the session takes a copy of that layer.
    pub fn insert(&mut self, name: Global, thunk: ThunkId) -> Option<ThunkId> {
        if self.start.contains_key(&name) {
            Arc::make_mut(&mut self.start).insert(name, thunk)
        } else {
            self.added.insert(name, thunk)
        }
    }
    /// The bindings of both layers in the order of the names.
    pub fn iter(&self) -> impl Iterator<Item = (&Global, &ThunkId)> {
        let mut start = self.start.iter().peekable();
        let mut added = self.added.iter().peekable();
        std::iter::from_fn(move || match (start.peek(), added.peek()) {
            (Some((old, _)), Some((new, _))) if new < old => added.next(),
            (Some(_), _) => start.next(),
            (None, _) => added.next(),
        })
    }
    pub fn keys(&self) -> impl Iterator<Item = &Global> {
        self.iter().map(|(name, _)| name)
    }
    pub fn values(&self) -> impl Iterator<Item = &ThunkId> {
        self.iter().map(|(_, thunk)| thunk)
    }
    /// Replace the thunk of every global with `thunk` of it. The session
    /// takes a copy of `start` if another session shares it.
    pub fn remap(&mut self, mut thunk: impl FnMut(ThunkId) -> ThunkId) {
        let start = Arc::make_mut(&mut self.start).values_mut();
        start.chain(self.added.values_mut()).for_each(|t| *t = thunk(*t));
    }
    /// Drop the globals that `keep` rejects. The session takes a copy of
    /// `start` if another session shares it.
    pub fn retain(&mut self, mut keep: impl FnMut(&Global) -> bool) {
        Arc::make_mut(&mut self.start).retain(|name, _| keep(name));
        self.added.retain(|name, _| keep(name));
    }
}
impl Index<&Global> for GlobalThunks {
    type Output = ThunkId;
    fn index(&self, name: &Global) -> &ThunkId {
        self.get(name).expect("missing global")
    }
}
impl<'a> IntoIterator for &'a GlobalThunks {
    type Item = (&'a Global, &'a ThunkId);
    type IntoIter = Box<dyn Iterator<Item = Self::Item> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}
