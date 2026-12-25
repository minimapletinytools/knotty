//! Borrowed data fields for embedding decoders. No labels/states are copied and
//! no values are forced. The borrow prevents evaluation while a view is live;
//! copied handles keep the ordinary session validation and forcing rules.
use super::*;

/// One of two iterators with the same items.
enum Either<A, B> {
    Left(A),
    Right(B),
}
impl<T, A: Iterator<Item = T>, B: Iterator<Item = T>> Iterator for Either<A, B> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        match self {
            Self::Left(a) => a.next(),
            Self::Right(b) => b.next(),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Left(a) => a.size_hint(),
            Self::Right(b) => b.size_hint(),
        }
    }
}
impl<T, A: DoubleEndedIterator<Item = T>, B: DoubleEndedIterator<Item = T>> DoubleEndedIterator
    for Either<A, B>
{
    fn next_back(&mut self) -> Option<T> {
        match self {
            Self::Left(a) => a.next_back(),
            Self::Right(b) => b.next_back(),
        }
    }
}
impl<T, A: ExactSizeIterator<Item = T>, B: ExactSizeIterator<Item = T>> ExactSizeIterator
    for Either<A, B>
{
}

/// The fields of a record of a `Session`, or the sorted names and the cells
/// of a record of a `crate::fast` session.
enum Named<'a> {
    Machine(&'a BTreeMap<String, ThunkId>),
    Fast(&'a [String], &'a [u32]),
}
/// The fields of a constructor or tuple of a `Session` or of a `crate::fast`
/// session.
enum Indexed<'a> {
    Machine(&'a [ThunkId]),
    Fast(&'a [u32]),
}

/// Non-forcing view of a record's names and field handles.
pub struct RecordFields<'a> {
    session: u64,
    fields: Named<'a>,
}
impl RecordFields<'_> {
    pub fn len(&self) -> usize {
        match &self.fields {
            Named::Machine(fields) => fields.len(),
            Named::Fast(names, _) => names.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, name: &str) -> Option<ThunkHandle> {
        let thunk = match &self.fields {
            Named::Machine(fields) => fields.get(name)?.0,
            Named::Fast(names, cells) => {
                let index = names.binary_search_by(|n| n.as_str().cmp(name)).ok()?;
                cells[index] as usize
            }
        };
        Some(ThunkHandle {
            session: self.session,
            thunk,
        })
    }
    /// Fields in the same name order as `Session::children`.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, ThunkHandle)> + DoubleEndedIterator {
        let session = self.session;
        match &self.fields {
            Named::Machine(fields) => Either::Left(fields.iter().map(move |(name, t)| {
                (
                    name.as_str(),
                    ThunkHandle {
                        session,
                        thunk: t.0,
                    },
                )
            })),
            Named::Fast(names, cells) => {
                Either::Right(names.iter().zip(cells.iter()).map(move |(name, cell)| {
                    (
                        name.as_str(),
                        ThunkHandle {
                            session,
                            thunk: *cell as usize,
                        },
                    )
                }))
            }
        }
    }
}

/// Non-forcing view of constructor or tuple field handles.
pub struct IndexedFields<'a> {
    session: u64,
    fields: Indexed<'a>,
}
impl IndexedFields<'_> {
    pub fn len(&self) -> usize {
        match &self.fields {
            Indexed::Machine(fields) => fields.len(),
            Indexed::Fast(cells) => cells.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, index: usize) -> Option<ThunkHandle> {
        let thunk = match &self.fields {
            Indexed::Machine(fields) => fields.get(index)?.0,
            Indexed::Fast(cells) => *cells.get(index)? as usize,
        };
        Some(ThunkHandle {
            session: self.session,
            thunk,
        })
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = ThunkHandle> + DoubleEndedIterator + '_ {
        let session = self.session;
        match &self.fields {
            Indexed::Machine(fields) => Either::Left(fields.iter().map(move |t| ThunkHandle {
                session,
                thunk: t.0,
            })),
            Indexed::Fast(cells) => Either::Right(cells.iter().map(move |cell| ThunkHandle {
                session,
                thunk: *cell as usize,
            })),
        }
    }
}

impl ValueReader<'_> {
    /// Borrow an evaluated record's field handles without allocation or forcing.
    /// Other value kinds return None; foreign/abandoned sessions return an error.
    pub fn record_fields(&self, value: ValueHandle) -> Result<Option<RecordFields<'_>>, Outcome> {
        Ok(match &self.source {
            Source::Machine(session) => match session.read_value(value)? {
                Value::Record(fields) => Some(RecordFields {
                    session: session.id,
                    fields: Named::Machine(fields),
                }),
                _ => None,
            },
            Source::Fast(session) => {
                session
                    .record_cells(value)?
                    .map(|(session, names, cells)| RecordFields {
                        session,
                        fields: Named::Fast(names, cells),
                    })
            }
        })
    }
    /// Borrow constructor or tuple field handles in positional order. Literals,
    /// records, functions, dictionaries, native values and IO are opaque here.
    pub fn indexed_fields(&self, value: ValueHandle) -> Result<Option<IndexedFields<'_>>, Outcome> {
        Ok(match &self.source {
            Source::Machine(session) => match session.read_value(value)? {
                Value::Ctor(_, fields)
                | Value::DecimalRatio(_, _, fields)
                | Value::Tuple(fields) => Some(IndexedFields {
                    session: session.id,
                    fields: Indexed::Machine(fields),
                }),
                _ => None,
            },
            Source::Fast(session) => {
                session
                    .indexed_cells(value)?
                    .map(|(session, cells)| IndexedFields {
                        session,
                        fields: Indexed::Fast(cells),
                    })
            }
        })
    }
}
