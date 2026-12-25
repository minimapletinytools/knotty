//! Reading the values of a `fast::Session` through the handles and views of
//! `crate::machine`.
use super::heap::{Cell, CellId, V};
use super::Session;
use crate::machine::{
    Child, Inspection, Outcome, ThunkHandle, ValueHandle, ValueReader, ValueView,
};
use crate::NativeValue;
use knot_core::{Field, Literal};

/// A value that a `ValueHandle` names.
pub(super) struct Export {
    value: V,
    /// The value as a `Literal`, if it is one, for `ValueView::Literal`.
    literal: Option<Literal>,
}

impl Session {
    /// Return a handle to `value`.
    pub(super) fn export(&mut self, value: V) -> ValueHandle {
        let literal = match value {
            V::Float(f) => Some(Literal::Float(f)),
            V::Int(n) => Some(Literal::Int(n)),
            V::Unit => Some(Literal::Unit),
            V::Str(s) => Some(Literal::String(self.heap.strs[s as usize].to_string())),
            V::Integer(n) => Some(Literal::Integer(self.heap.ints[n as usize].clone())),
            _ => None,
        };
        self.exports.push(Export { value, literal });
        ValueHandle::new(self.id, self.exports.len() - 1)
    }
    /// Forget every handle. A handle taken before the call names no value
    /// of this session afterwards.
    pub(super) fn forget_handles(&mut self) {
        self.id = crate::machine::fresh_session_id();
        self.exports.clear();
    }
    fn exported(&self, handle: ValueHandle) -> Result<&Export, Outcome> {
        if self.abandoned {
            return Err(Outcome::Abandoned);
        }
        if handle.session() != self.id {
            return Err(Outcome::ForeignValue);
        }
        Ok(&self.exports[handle.value()])
    }
    fn thunk(&self, cell: CellId) -> ThunkHandle {
        ThunkHandle::new(self.id, cell as usize)
    }
    /// A reader of the values of this session.
    pub fn read_values(&mut self) -> ValueReader<'_> {
        ValueReader::fast(self)
    }
    pub fn view(&self, handle: ValueHandle) -> Result<ValueView<'_>, Outcome> {
        let export = self.exported(handle)?;
        Ok(match export.value {
            V::Float(_) | V::Int(_) | V::Unit | V::Str(_) | V::Integer(_) => {
                ValueView::Literal(export.literal.as_ref().expect("a literal value"))
            }
            V::Ctor(ctor, fields) => {
                ValueView::Constructor(&self.code.ctors[ctor as usize], self.heap.len(fields) as usize)
            }
            V::Decimal(_) => ValueView::Constructor(
                &self.code.ctors[self.code.prelude.ratio as usize],
                2,
            ),
            V::Tuple(fields) => ValueView::Tuple(self.heap.len(fields) as usize),
            V::Record(layout, _) => {
                let layout = &self.code.layouts[layout as usize];
                if layout.dictionary {
                    ValueView::Dictionary
                } else {
                    ValueView::Record(layout.names.iter().map(String::as_str).collect())
                }
            }
            V::Closure(..) | V::Partial(_) | V::Prim(_) | V::CtorFn(..) | V::Host(_) => {
                ValueView::Function
            }
            V::Native(native) => ValueView::Native(self.heap.natives[native as usize].type_name()),
            V::Io(_) => ValueView::Io,
        })
    }
    /// The value of a host type that `handle` names, or `None` for a value
    /// of another kind. A clone of the `NativeValue` outlives the session.
    pub fn native_value(&self, handle: ValueHandle) -> Result<Option<&NativeValue>, Outcome> {
        Ok(match self.exported(handle)?.value {
            V::Native(native) => Some(&self.heap.natives[native as usize]),
            _ => None,
        })
    }
    /// Force the cell of `handle` to weak head normal form.
    pub fn force(&mut self, handle: ThunkHandle) -> Result<ValueHandle, Outcome> {
        if self.abandoned {
            return Err(Outcome::Abandoned);
        }
        if handle.session() != self.id {
            return Err(Outcome::ForeignValue);
        }
        let value = self.force_cell(handle.thunk() as CellId)?;
        Ok(self.export(value))
    }
    /// The names and cells of the record `handle`, or `None` for a value of
    /// another kind.
    pub(crate) fn record_cells(
        &self,
        handle: ValueHandle,
    ) -> Result<Option<(u64, &[String], &[CellId])>, Outcome> {
        Ok(match self.exported(handle)?.value {
            V::Record(layout, fields) if !self.code.layouts[layout as usize].dictionary => Some((
                self.id,
                &self.code.layouts[layout as usize].names,
                self.heap.fields(fields),
            )),
            _ => None,
        })
    }
    /// The cells of the constructor or tuple `handle`, or `None` for a value
    /// of another kind.
    pub(crate) fn indexed_cells(
        &self,
        handle: ValueHandle,
    ) -> Result<Option<(u64, &[CellId])>, Outcome> {
        Ok(match self.exported(handle)?.value {
            V::Ctor(_, fields) | V::Tuple(fields) => Some((self.id, self.heap.fields(fields))),
            V::Decimal(decimal) => Some((
                self.id,
                self.heap.fields(self.heap.decimals[decimal as usize].fields),
            )),
            _ => None,
        })
    }
    /// The handles of the fields of `value`, `count` of them from `offset`
    /// on. `Child::state` is `Inspection::Failed` for a field whose
    /// evaluation failed and `Inspection::Unevaluated` for every other
    /// field, evaluated or not: `force` returns the value of an evaluated
    /// field without running code.
    pub fn children(
        &self,
        value: ValueHandle,
        offset: usize,
        count: usize,
    ) -> Result<Vec<Child>, Outcome> {
        let child = |field, cell: &CellId| Child {
            field,
            handle: self.thunk(*cell),
            state: match self.heap.cells[*cell as usize] {
                Cell::Failed(error) => Inspection::Failed(self.heap.errors[error as usize].clone()),
                _ => Inspection::Unevaluated,
            },
        };
        if let Some((_, names, cells)) = self.record_cells(value)? {
            return Ok(names
                .iter()
                .zip(cells)
                .skip(offset)
                .take(count)
                .map(|(name, cell)| child(Field::Named(name.clone()), cell))
                .collect());
        }
        Ok(match self.indexed_cells(value)? {
            Some((_, cells)) => cells
                .iter()
                .enumerate()
                .skip(offset)
                .take(count)
                .map(|(index, cell)| child(Field::Index(index), cell))
                .collect(),
            None => vec![],
        })
    }
}
