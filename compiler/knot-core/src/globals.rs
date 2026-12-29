//! Ordered, copy-on-write executable bindings. Small linked extensions copy
//! touched key ranges, while unchanged chunks also prove prefix preservation.
//! A copy of a key range shares the names of the range it copies.
//! Serialization retains the original flat ordered-map representation.
use crate::{ExprId, Global};
use serde::{ser::SerializeMap, Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeMap, iter::Peekable, ops::Index, sync::Arc};

const CHUNK: usize = 64;
/// The name of a binding. Every table that holds the binding, or a copy of
/// its chunk, shares one allocation of the name, so copying a chunk copies
/// no name and two copies compare a shared name by its address.
type Name = Arc<Global>;
type Bindings = BTreeMap<Name, ExprId>;

#[derive(Debug, Clone, Default)]
pub struct Globals {
    // Keys are inclusive lower bounds. Removing a binding need not change its
    // chunk's bound; every stored name still lies below the next chunk's bound.
    chunks: BTreeMap<Name, Arc<Bindings>>,
    len: usize,
}

impl Globals {
    pub fn get(&self, name: &Global) -> Option<&ExprId> {
        let chunk = self.chunks.range::<Global, _>(..=name).next_back()?.1;
        chunk.get(name)
    }
    /// The first binding, in the order of the names, whose name is not
    /// below `name`.
    pub fn first_from(&self, name: &Global) -> Option<(&Global, &ExprId)> {
        let chunk = self.chunks.range::<Global, _>(..=name).next_back();
        let found = chunk.and_then(|(_, chunk)| chunk.range::<Global, _>(name..).next());
        let found = found.or_else(|| {
            let later = self.chunks.range::<Global, _>(name..);
            let mut later = later.flat_map(|(_, chunk)| chunk.iter());
            later.find(|(bound, _)| ***bound >= *name)
        });
        found.map(|(name, id)| (&**name, id))
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn contains_key(&self, name: &Global) -> bool {
        self.get(name).is_some()
    }
    pub fn insert(&mut self, name: Global, id: ExprId) -> Option<ExprId> {
        let bound = match self.chunks.range::<Global, _>(..=&name).next_back() {
            Some((bound, _)) => bound.clone(),
            None => {
                // Extend the first range downwards, including for descending
                // insertion order, instead of creating singleton chunks.
                let first = self
                    .chunks
                    .pop_first()
                    .map(|(_, chunk)| chunk)
                    .unwrap_or_default();
                let bound = Name::new(name.clone());
                self.chunks.insert(bound.clone(), first);
                bound
            }
        };
        let chunk = Arc::make_mut(self.chunks.get_mut(&bound).unwrap());
        // A name that the chunk binds keeps the allocation that the other
        // copies of the chunk share.
        let previous = match chunk.get_mut(&name) {
            Some(bound) => Some(std::mem::replace(bound, id)),
            None => chunk.insert(Name::new(name), id),
        };
        if previous.is_none() {
            self.len += 1;
        }
        if chunk.len() > 2 * CHUNK {
            let middle = chunk.keys().nth(CHUNK).unwrap().clone();
            let right = chunk.split_off(&middle);
            self.chunks.insert(middle, Arc::new(right));
        }
        previous
    }
    pub fn remove(&mut self, name: &Global) -> Option<ExprId> {
        let (bound, chunk) = self.chunks.range::<Global, _>(..=name).next_back()?;
        if !chunk.contains_key(name) {
            return None;
        }
        let bound = bound.clone();
        let chunk = Arc::make_mut(self.chunks.get_mut(&bound).unwrap());
        let previous = chunk.remove(name);
        self.len -= 1;
        if chunk.is_empty() {
            self.chunks.remove(&bound);
        }
        previous
    }
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            chunks: self.chunks.values(),
            current: None,
        }
    }
    pub fn keys(&self) -> impl Iterator<Item = &Global> {
        self.iter().map(|(name, _)| name)
    }
    pub fn values(&self) -> impl Iterator<Item = &ExprId> {
        self.iter().map(|(_, id)| id)
    }
    /// New names in key order, only if every old binding remains unchanged.
    /// Shared chunks are immutable. A replaced chunk is read beside the chunk
    /// at its bound in the other table, in the order of the names. A name
    /// that chunk lacks, as after a split, falls back to exact lookup,
    /// including new aliases referring to old expression IDs.
    pub(crate) fn additions_since(&self, before: &Self) -> Option<Vec<(Global, ExprId)>> {
        for (bound, chunk) in &before.chunks {
            if self.shares(bound, chunk) {
                continue;
            }
            let mut kept = self.chunk_at(bound);
            let unchanged = |(name, id): (&Name, &ExprId)| {
                named(&mut kept, name).or_else(|| self.get(name)) == Some(id)
            };
            if !chunk.iter().all(unchanged) {
                return None;
            }
        }
        let mut added = Vec::new();
        for (bound, chunk) in &self.chunks {
            if before.shares(bound, chunk) {
                continue;
            }
            let mut old = before.chunk_at(bound);
            for (name, id) in chunk.iter() {
                if named(&mut old, name).is_none() && !before.contains_key(name) {
                    added.push((Global::clone(name), *id));
                }
            }
        }
        Some(added)
    }
    /// The bindings that `before` lacks or binds to another expression, in
    /// the order of the names. A chunk that the two tables share holds none,
    /// so a table that extends `before` is read only where it differs.
    pub(crate) fn changes_since(&self, before: &Self) -> Vec<(Global, ExprId)> {
        let mut changed = Vec::new();
        for (bound, chunk) in &self.chunks {
            if before.shares(bound, chunk) {
                continue;
            }
            let mut old = before.chunk_at(bound);
            for (name, id) in chunk.iter() {
                if named(&mut old, name).or_else(|| before.get(name)) != Some(id) {
                    changed.push((Global::clone(name), *id));
                }
            }
        }
        changed
    }
    /// True if `chunk` is the chunk of this table whose bound is `bound`.
    fn shares(&self, bound: &Name, chunk: &Arc<Bindings>) -> bool {
        let own = self.chunks.get(bound);
        own.is_some_and(|own| Arc::ptr_eq(own, chunk))
    }
    /// The bindings of the chunk whose bound is `bound`, in the order of the
    /// names, or none when no chunk has that bound.
    fn chunk_at(&self, bound: &Name) -> Peekable<impl Iterator<Item = (&Name, &ExprId)>> {
        let chunk = self.chunks.get(bound).map(|chunk| chunk.iter());
        chunk.into_iter().flatten().peekable()
    }
}

/// A function that returns the binding of `name` in `rest`, the bindings of
/// a chunk that an earlier call has not passed, and passes every binding
/// whose name is below `name`. Calls with ascending names compare each
/// binding of the chunk a bounded number of times, and compare a name that
/// the two chunks share by its address alone.
fn named<'a>(
    rest: &mut Peekable<impl Iterator<Item = (&'a Name, &'a ExprId)>>,
    name: &Name,
) -> Option<&'a ExprId> {
    let same = |other: &Name| Arc::ptr_eq(other, name);
    while rest.next_if(|(other, _)| !same(other) && *other < name).is_some() {}
    let found = rest.peek().filter(|(other, _)| same(other) || *other == name);
    found.map(|(_, id)| *id)
}

pub struct Iter<'a> {
    chunks: std::collections::btree_map::Values<'a, Name, Arc<Bindings>>,
    current: Option<std::collections::btree_map::Iter<'a, Name, ExprId>>,
}
impl<'a> Iterator for Iter<'a> {
    type Item = (&'a Global, &'a ExprId);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((name, id)) = self.current.as_mut().and_then(Iterator::next) {
                return Some((name, id));
            }
            self.current = Some(self.chunks.next()?.iter());
        }
    }
}
impl<'a> IntoIterator for &'a Globals {
    type Item = (&'a Global, &'a ExprId);
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl Index<&Global> for Globals {
    type Output = ExprId;
    fn index(&self, name: &Global) -> &ExprId {
        self.get(name).expect("missing global")
    }
}
impl Serialize for Globals {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len))?;
        for (name, id) in self {
            map.serialize_entry(name, id)?;
        }
        map.end()
    }
}
impl<'de> Deserialize<'de> for Globals {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut globals = Self::default();
        for (name, id) in BTreeMap::<Global, ExprId>::deserialize(deserializer)? {
            globals.insert(name, id);
        }
        Ok(globals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn name(i: usize) -> Global {
        Global::Value(crate::prelude(&format!("value{i:05}")))
    }

    #[test]
    fn mutations_and_order_match_a_flat_map_across_splits_and_empty_ranges() {
        let mut map = Globals::default();
        let mut flat = BTreeMap::new();
        for i in (0..700).rev() {
            assert_eq!(
                map.insert(name(i), ExprId(i)),
                flat.insert(name(i), ExprId(i))
            );
        }
        let saved = map.clone();
        for i in (0..700).step_by(3) {
            assert_eq!(map.remove(&name(i)), flat.remove(&name(i)));
            assert_eq!(map.remove(&name(i)), None);
        }
        for i in 0..900 {
            assert_eq!(map.get(&name(i)), flat.get(&name(i)));
            if i % 5 == 0 {
                assert_eq!(
                    map.insert(name(i), ExprId(0)),
                    flat.insert(name(i), ExprId(0))
                );
            }
        }
        assert_eq!(
            map.iter().collect::<Vec<_>>(),
            flat.iter().collect::<Vec<_>>()
        );
        assert_eq!(map.len, flat.len());
        assert_eq!(saved.get(&name(0)), Some(&ExprId(0)));
        assert_eq!(saved.get(&name(5)), Some(&ExprId(5)));
        for key in flat.keys() {
            map.remove(key);
        }
        assert_eq!(map.len, 0);
        assert!(map.chunks.is_empty());
    }

    #[test]
    fn append_proof_accepts_aliases_and_splits_but_rejects_changed_or_missing_bindings() {
        let mut base = Globals::default();
        for i in (2..600).step_by(2) {
            base.insert(name(i), ExprId(i));
        }
        let mut next = base.clone();
        let additions = (1..700)
            .step_by(2)
            .map(|i| (name(i), ExprId(2)))
            .collect::<Vec<_>>();
        for (name, id) in &additions {
            next.insert(name.clone(), *id);
        }
        assert_eq!(next.additions_since(&base), Some(additions));
        assert_eq!(base.additions_since(&base), Some(vec![]));
        assert_eq!(base.additions_since(&next), None);
        for i in [2, 128, 598] {
            let mut changed = next.clone();
            changed.insert(name(i), ExprId(0));
            assert_eq!(changed.additions_since(&base), None);
            let mut removed = next.clone();
            removed.remove(&name(i));
            assert_eq!(removed.additions_since(&base), None);
        }
        let mut tail = base.clone();
        tail.insert(name(900), ExprId(2));
        let first = base.chunks.first_key_value().unwrap();
        assert!(Arc::ptr_eq(first.1, &tail.chunks[first.0]));
        assert_eq!(
            tail.additions_since(&base),
            Some(vec![(name(900), ExprId(2))])
        );
    }

    #[test]
    fn a_copy_of_a_chunk_shares_its_names_and_separate_tables_compare_by_value() {
        let mut base = Globals::default();
        for i in (0..300).step_by(2) {
            base.insert(name(i), ExprId(i));
        }
        let names = |map: &Globals| map.chunks.values().flat_map(|c| c.keys().cloned()).collect::<Vec<_>>();
        let shared = |a: &Globals, b: &Globals| {
            let (a, b) = (names(a), names(b));
            a.iter().filter(|x| b.iter().any(|y| Arc::ptr_eq(x, y))).count()
        };
        // An added name, a split chunk and a rebound name leave every name
        // of the base in the allocation of the base.
        let mut next = base.clone();
        for i in (1..300).step_by(2) {
            next.insert(name(i), ExprId(i));
        }
        assert_eq!(next.insert(name(4), ExprId(0)), Some(ExprId(4)));
        assert!(next.chunks.len() > base.chunks.len());
        assert_eq!(shared(&base, &next), base.len());
        assert_eq!(next.additions_since(&base), None);
        next.insert(name(4), ExprId(4));
        assert_eq!(next.additions_since(&base).map(|added| added.len()), Some(150));
        // Two tables that share no allocation hold equal names.
        let rebuilt = |map: &Globals| {
            let mut copy = Globals::default();
            for (name, id) in map.iter().collect::<Vec<_>>().into_iter().rev() {
                copy.insert(name.clone(), *id);
            }
            copy
        };
        let (old, new) = (rebuilt(&base), rebuilt(&next));
        assert_eq!(shared(&old, &base) + shared(&new, &next) + shared(&old, &new), 0);
        assert_eq!(new.additions_since(&old), next.additions_since(&base));
        assert_eq!(old.additions_since(&base), Some(vec![]));
        assert_eq!(new.additions_since(&base), next.additions_since(&base));
        assert_eq!(old.additions_since(&new), None);
        assert_eq!(new.iter().collect::<Vec<_>>(), next.iter().collect::<Vec<_>>());
        assert_eq!(new.first_from(&name(5)), next.first_from(&name(5)));
        assert_eq!(new.first_from(&name(299)).map(|(n, _)| n.clone()), Some(name(299)));
        assert_eq!(new.first_from(&name(300)), None);
    }

    #[test]
    fn the_changes_since_a_table_are_those_of_a_scan_of_every_binding() {
        let scan = |next: &Globals, before: &Globals| {
            let changed = next.iter().filter(|(name, id)| before.get(name) != Some(*id));
            changed.map(|(name, id)| (name.clone(), *id)).collect::<Vec<_>>()
        };
        let mut base = Globals::default();
        for i in (0..600).step_by(2) {
            base.insert(name(i), ExprId(i));
        }
        assert_eq!(base.changes_since(&base), vec![]);
        // New names that split a chunk, rebound names, a name rebound to its
        // old expression and removed names.
        let mut next = base.clone();
        for i in (1..200).step_by(2) {
            next.insert(name(i), ExprId(i));
        }
        for i in [0, 128, 300, 598] {
            next.insert(name(i), ExprId(7));
        }
        next.insert(name(300), ExprId(300));
        next.remove(&name(400));
        next.insert(name(900), ExprId(300));
        let changed = next.changes_since(&base);
        assert_eq!(changed, scan(&next, &base));
        assert_eq!(changed.len(), 100 + 3 + 1);
        assert_eq!(base.changes_since(&next), scan(&base, &next));
        // A chunk that the tables share is not read: an untouched table
        // answers from the shared chunks alone.
        let first = base.chunks.first_key_value().unwrap();
        let mut tail = base.clone();
        tail.insert(name(900), ExprId(2));
        assert!(tail.shares(first.0, first.1));
        assert_eq!(tail.changes_since(&base), vec![(name(900), ExprId(2))]);
        // Tables that share no chunk compare every binding.
        let mut rebuilt = Globals::default();
        for (name, id) in next.iter() {
            rebuilt.insert(name.clone(), *id);
        }
        assert_eq!(rebuilt.changes_since(&base), changed);
        assert_eq!(rebuilt.changes_since(&next), vec![]);
    }
}
