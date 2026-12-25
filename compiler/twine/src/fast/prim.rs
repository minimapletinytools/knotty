//! The primitives of `crate::primitive` on the values of a `fast::Session`.
//! Each computes what `crate::primitive::execute` computes and reports the
//! errors that `Session::primitive` in `machine.rs` reports.
use super::code::NodeId;
use super::eval::{Ctl, Fault, Step};
use super::heap::{Block, Cell, Io, Text, V};
use super::Session;
use crate::machine::RuntimeErrorKind;
use crate::primitive::Prim;
use crate::{numeric, text};
use knot_core::{wrapping_int, DecimalLiteral};
use num_bigint::BigInt;
use std::cmp::Ordering;
use std::sync::Arc;

fn decimal_bytes(literal: &DecimalLiteral) -> usize {
    (literal.significand().bits() + literal.exponent().bits()).div_ceil(8) as usize
}

impl Session {
    fn int(&mut self, value: V, node: NodeId) -> Result<i64, Fault> {
        match value {
            V::Int(n) => Ok(n),
            _ => Err(self.invalid("primitive argument type", node)),
        }
    }
    fn float(&mut self, value: V, node: NodeId) -> Result<f64, Fault> {
        match value {
            V::Float(f) => Ok(f),
            _ => Err(self.invalid("primitive argument type", node)),
        }
    }
    /// The index in `Heap::ints` of the `Integer` `value`.
    fn integer(&mut self, value: V, node: NodeId) -> Result<usize, Fault> {
        match value {
            V::Integer(n) => Ok(n as usize),
            _ => Err(self.invalid("primitive argument type", node)),
        }
    }
    /// The index in `Heap::strs` of the string `value`.
    fn string(&mut self, value: V, node: NodeId) -> Result<usize, Fault> {
        match value {
            V::Str(s) => Ok(s as usize),
            _ => Err(self.invalid("primitive argument type", node)),
        }
    }
    /// The bytes of `value` if it is a string or an `Integer`, else 0.
    fn payload(&self, value: V) -> usize {
        match value {
            V::Str(s) => self.heap.strs[s as usize].len(),
            V::Integer(n) => self.heap.ints[n as usize].bits().div_ceil(8) as usize,
            _ => 0,
        }
    }
    fn new_string(&mut self, text: String) -> Result<V, Fault> {
        self.charge(text.len())?;
        Ok(self.heap.string(text.into()))
    }
    fn new_integer(&mut self, n: BigInt) -> Result<V, Fault> {
        self.charge(n.bits().div_ceil(8) as usize)?;
        Ok(self.heap.integer(n))
    }
    fn raise<T>(&mut self, kind: RuntimeErrorKind, node: NodeId) -> Result<T, Fault> {
        Err(self.fail(kind, node))
    }

    /// Convert the constant `value` with `prim`, or return `None` if the
    /// conversion fails or `value` has another type.
    pub(super) fn fold(&mut self, prim: Prim, value: V) -> Option<V> {
        match (prim, value) {
            (Prim::IntegerToFloat, V::Integer(n)) => {
                integer_to_float(&self.heap.ints[n as usize]).ok().map(V::Float)
            }
            (Prim::IntegerToInt, V::Integer(n)) => {
                Some(V::Int(wrapping_int(&self.heap.ints[n as usize])))
            }
            (Prim::RationalToFloat, V::Decimal(decimal)) => Some(V::Float(
                self.heap.decimals[decimal as usize].literal.to_f64(),
            )),
            _ => None,
        }
    }

    /// Build the IO action of a primitive that does not force its arguments,
    /// the cells of `block`.
    pub(super) fn prim_lazy(&mut self, prim: Prim, block: Block, node: NodeId) -> Step {
        let field = |session: &Self, index| session.heap.field(block, index);
        let io = match prim {
            Prim::IOPure => Io::Pure(field(self, 0)),
            Prim::IOBind => Io::Bind(field(self, 0), field(self, 1)),
            Prim::PutStrLn => Io::PutLine(field(self, 0)),
            Prim::GetLine => Io::GetLine,
            _ => {
                return self.raise(
                    RuntimeErrorKind::Unsupported(format!("primitive {}", prim.name())),
                    node,
                )
            }
        };
        self.heap.ios.push((io, node));
        Ok(Ctl::Ret(V::Io(self.heap.ios.len() as u32 - 1)))
    }

    /// Run the strict primitive `prim` on its evaluated arguments, the first
    /// `prim.arity()` values of `a`.
    pub(super) fn prim_exec(&mut self, prim: Prim, a: [V; 3], node: NodeId) -> Step {
        use Prim::*;
        let prelude = self.code.prelude;
        if prim == RationalToFloat {
            return match a[0] {
                V::Decimal(decimal) => {
                    let literal = self.heap.decimals[decimal as usize].literal.clone();
                    let bytes = decimal_bytes(&literal).saturating_mul(4);
                    self.charge(bytes.saturating_add(256))?;
                    self.charge_work((bytes as u64).saturating_mul(bytes as u64))?;
                    Ok(Ctl::Ret(V::Float(literal.to_f64())))
                }
                V::Ctor(ctor, block) if ctor == prelude.ratio && self.heap.len(block) == 2 => {
                    self.ratio_to_float(block, node)
                }
                _ => Err(self.invalid("rational conversion argument", node)),
            };
        }
        if prim == FloatToRational {
            let f = self.float(a[0], node)?;
            self.charge(256)?;
            let (n, d) = match numeric::float_to_ratio(f) {
                Ok(parts) => parts,
                Err(kind) => return self.raise(kind, node),
            };
            let (n, d) = (self.heap.integer(n), self.heap.integer(d));
            let cells = [self.heap.cell(Cell::Done(n)), self.heap.cell(Cell::Done(d))];
            let block = self.heap.block_of(&cells);
            return Ok(Ctl::Ret(V::Ctor(prelude.ratio, block)));
        }
        let bytes: usize = a.iter().map(|value| self.payload(*value)).sum();
        if bytes > 0 {
            self.charge(bytes)?;
        }
        let value = match prim {
            Error => {
                let message = self.string(a[0], node)?;
                let message = self.heap.strs[message].to_string();
                return self.raise(RuntimeErrorKind::Error(message), node);
            }
            IntEq => {
                let (x, y) = (self.int(a[0], node)?, self.int(a[1], node)?);
                self.boolean(x == y)
            }
            IntCompare => {
                let (x, y) = (self.int(a[0], node)?, self.int(a[1], node)?);
                self.ordering(x.cmp(&y))
            }
            IntShow => {
                let n = self.int(a[0], node)?;
                self.new_string(n.to_string())?
            }
            IntToInteger => {
                let n = self.int(a[0], node)?;
                self.new_integer(BigInt::from(n))?
            }
            IntegerToInt => {
                let n = self.integer(a[0], node)?;
                V::Int(wrapping_int(&self.heap.ints[n]))
            }
            IntAdd | IntSub | IntMul | IntQuot | IntRem => {
                let (x, y) = (self.int(a[0], node)?, self.int(a[1], node)?);
                V::Int(match prim {
                    IntAdd => x.wrapping_add(y),
                    IntSub => x.wrapping_sub(y),
                    IntMul => x.wrapping_mul(y),
                    _ if y == 0 => return self.raise(RuntimeErrorKind::DivideByZero, node),
                    IntQuot => x.wrapping_div(y),
                    _ => x.wrapping_rem(y),
                })
            }
            IntegerEq => {
                let (x, y) = (self.integer(a[0], node)?, self.integer(a[1], node)?);
                self.boolean(self.heap.ints[x] == self.heap.ints[y])
            }
            IntegerCompare => {
                let (x, y) = (self.integer(a[0], node)?, self.integer(a[1], node)?);
                self.ordering(self.heap.ints[x].cmp(&self.heap.ints[y]))
            }
            IntegerShow => {
                let n = self.integer(a[0], node)?;
                self.new_string(self.heap.ints[n].to_string())?
            }
            IntegerAdd | IntegerSub | IntegerMul | IntegerQuot | IntegerRem => {
                let (x, y) = (self.integer(a[0], node)?, self.integer(a[1], node)?);
                if matches!(prim, IntegerMul | IntegerQuot | IntegerRem) {
                    // A bound on the work of one operation that the machine
                    // cannot interrupt.
                    self.charge_work((bytes as u64).saturating_mul(bytes as u64))?;
                }
                let (x, y) = (&self.heap.ints[x], &self.heap.ints[y]);
                let n = match prim {
                    IntegerAdd => x + y,
                    IntegerSub => x - y,
                    IntegerMul => x * y,
                    _ if *y == BigInt::from(0) => {
                        return self.raise(RuntimeErrorKind::DivideByZero, node)
                    }
                    IntegerQuot => x / y,
                    _ => x % y,
                };
                self.new_integer(n)?
            }
            IntegerToFloat => {
                let n = self.integer(a[0], node)?;
                self.charge(bytes.saturating_add(256))?;
                self.charge_work((bytes as u64).saturating_mul(bytes as u64))?;
                match integer_to_float(&self.heap.ints[n]) {
                    Ok(f) => V::Float(f),
                    Err(kind) => return self.raise(kind, node),
                }
            }
            FloatShow => {
                let f = self.float(a[0], node)?;
                self.charge(1024)?;
                self.new_string(numeric::show(f))?
            }
            FloatTruncate | FloatFloor | FloatCeiling | FloatRound => {
                let f = self.float(a[0], node)?;
                self.charge(128)?;
                match crate::primitive::round(prim, f) {
                    Ok(n) => self.new_integer(n)?,
                    Err(kind) => return self.raise(kind, node),
                }
            }
            FloatIsNaN => {
                let x = self.float(a[0], node)?;
                self.boolean(x.is_nan())
            }
            FloatIsInfinite => {
                let x = self.float(a[0], node)?;
                self.boolean(x.is_infinite())
            }
            FloatCompare => {
                let (x, y) = (self.float(a[0], node)?, self.float(a[1], node)?);
                self.ordering(if x == y {
                    Ordering::Equal
                } else if x < y {
                    Ordering::Less
                } else {
                    Ordering::Greater
                })
            }
            FloatEq | FloatLt | FloatLe | FloatGt | FloatGe => {
                let (x, y) = (self.float(a[0], node)?, self.float(a[1], node)?);
                self.boolean(match prim {
                    FloatEq => x == y,
                    FloatLt => x < y,
                    FloatLe => x <= y,
                    FloatGt => x > y,
                    _ => x >= y,
                })
            }
            FloatNegate | FloatAbs | FloatSignum | FloatExp | FloatLog | FloatSqrt | FloatSin
            | FloatCos | FloatTan | FloatAsin | FloatAcos | FloatAtan | FloatSinh | FloatCosh
            | FloatTanh | FloatAsinh | FloatAcosh | FloatAtanh => {
                let x = self.float(a[0], node)?;
                V::Float(match prim {
                    FloatNegate => -x,
                    FloatAbs => x.abs(),
                    FloatSignum => {
                        if x == 0.0 || x.is_nan() {
                            x
                        } else {
                            x.signum()
                        }
                    }
                    FloatExp => x.exp(),
                    FloatLog => x.ln(),
                    FloatSqrt => x.sqrt(),
                    FloatSin => x.sin(),
                    FloatCos => x.cos(),
                    FloatTan => x.tan(),
                    FloatAsin => x.asin(),
                    FloatAcos => x.acos(),
                    FloatAtan => x.atan(),
                    FloatSinh => x.sinh(),
                    FloatCosh => x.cosh(),
                    FloatTanh => x.tanh(),
                    FloatAsinh => x.asinh(),
                    FloatAcosh => x.acosh(),
                    _ => x.atanh(),
                })
            }
            FloatAdd | FloatSub | FloatMul | FloatDiv | FloatPow | FloatAtan2 => {
                let (x, y) = (self.float(a[0], node)?, self.float(a[1], node)?);
                V::Float(match prim {
                    FloatAdd => x + y,
                    FloatSub => x - y,
                    FloatMul => x * y,
                    FloatDiv => x / y,
                    FloatPow => x.powf(y),
                    _ => x.atan2(y),
                })
            }
            StringShow => {
                let s = self.string(a[0], node)?;
                self.charge(text::show_len(&self.heap.strs[s]))?;
                self.new_string(text::show(&self.heap.strs[s]))?
            }
            StringStrip => {
                let s = self.string(a[0], node)?;
                self.new_string(self.heap.strs[s].trim_matches(text::space).into())?
            }
            StringToUpper | StringToLower => {
                let s = self.string(a[0], node)?;
                let upper = prim == StringToUpper;
                let len: usize = if upper {
                    let cased = self.heap.strs[s].chars().flat_map(char::to_uppercase);
                    cased.map(char::len_utf8).sum()
                } else {
                    let cased = self.heap.strs[s].chars().flat_map(char::to_lowercase);
                    cased.map(char::len_utf8).sum()
                };
                self.charge(len)?;
                let cased: String = if upper {
                    self.heap.strs[s].chars().flat_map(char::to_uppercase).collect()
                } else {
                    self.heap.strs[s].chars().flat_map(char::to_lowercase).collect()
                };
                self.new_string(cased)?
            }
            StringIsPrefixOf | StringIsSuffixOf | StringIsInfixOf => {
                let (part, whole) = (self.string(a[0], node)?, self.string(a[1], node)?);
                let (part, whole) = (&*self.heap.strs[part], &*self.heap.strs[whole]);
                self.boolean(match prim {
                    StringIsPrefixOf => whole.starts_with(part),
                    StringIsSuffixOf => whole.ends_with(part),
                    _ => whole.contains(part),
                })
            }
            StringIsSpace | StringIsAlpha | StringIsAlphaNum | StringIsUpper | StringIsLower => {
                let s = self.string(a[0], node)?;
                self.boolean(text::predicate(prim, &self.heap.strs[s]))
            }
            StringOrd => {
                let s = self.string(a[0], node)?;
                let mut chars = self.heap.strs[s].chars();
                match chars.next().filter(|_| chars.next().is_none()) {
                    Some(c) => V::Int(c as i64),
                    None => {
                        return self.raise(
                            RuntimeErrorKind::Error(
                                "String.ord: expected one Unicode scalar value".into(),
                            ),
                            node,
                        )
                    }
                }
            }
            StringChr => {
                let n = self.int(a[0], node)?;
                match u32::try_from(n).ok().and_then(char::from_u32) {
                    Some(c) => self.new_string(c.to_string())?,
                    None => {
                        return self.raise(
                            RuntimeErrorKind::Error(
                                "String.chr: invalid Unicode scalar value".into(),
                            ),
                            node,
                        )
                    }
                }
            }
            StringReplace => {
                let needle = self.string(a[0], node)?;
                if self.heap.strs[needle].is_empty() {
                    return self.raise(
                        RuntimeErrorKind::Error("String.replace: empty pattern".into()),
                        node,
                    );
                }
                let (replacement, haystack) = (self.string(a[1], node)?, self.string(a[2], node)?);
                let strs = &self.heap.strs;
                let count = strs[haystack].matches(&*strs[needle]).count();
                let len = (strs[haystack].len() - count * strs[needle].len())
                    .saturating_add(count.saturating_mul(strs[replacement].len()));
                self.charge(len)?;
                let strs = &self.heap.strs;
                let replaced = strs[haystack].replace(&*strs[needle], &strs[replacement]);
                self.new_string(replaced)?
            }
            StringEq => {
                let (x, y) = (self.string(a[0], node)?, self.string(a[1], node)?);
                self.boolean(self.heap.strs[x] == self.heap.strs[y])
            }
            StringCompare => {
                let (x, y) = (self.string(a[0], node)?, self.string(a[1], node)?);
                self.ordering(self.heap.strs[x].cmp(&self.heap.strs[y]))
            }
            StringAppend => {
                let (x, y) = (self.string(a[0], node)?, self.string(a[1], node)?);
                let (x, y) = (&*self.heap.strs[x], &*self.heap.strs[y]);
                let mut joined = String::with_capacity(x.len() + y.len());
                joined.push_str(x);
                joined.push_str(y);
                self.new_string(joined)?
            }
            StringLength => {
                let s = self.string(a[0], node)?;
                V::Int(self.heap.strs[s].chars().count() as i64)
            }
            StringTake | StringDrop => {
                let n = self.int(a[0], node)?.max(0) as usize;
                let s = self.string(a[1], node)?;
                let s = &*self.heap.strs[s];
                let part: String = if prim == StringTake {
                    s.chars().take(n).collect()
                } else {
                    s.chars().skip(n).collect()
                };
                self.new_string(part)?
            }
            StringToList | StringSplitOn => {
                let separator = if prim == StringSplitOn {
                    let separator = self.string(a[0], node)?;
                    if self.heap.strs[separator].is_empty() {
                        return self.raise(
                            RuntimeErrorKind::Error("String.splitOn: empty separator".into()),
                            node,
                        );
                    }
                    Some(Arc::from(&*self.heap.strs[separator]))
                } else {
                    None
                };
                let source = self.string(a[prim.arity() - 1], node)?;
                self.heap.texts.push(Text {
                    source: Arc::from(&*self.heap.strs[source]),
                    separator,
                    offset: Some(0),
                });
                self.text_list(self.heap.texts.len() as u32 - 1)?
            }
            StringConcat => {
                self.machine.buffers.push(String::new());
                return self.concat(a[0], node);
            }
            StringToInt | StringToFloat => {
                let s = self.string(a[0], node)?;
                let parsed = if prim == StringToInt {
                    text::integer(&self.heap.strs[s]).map(V::Int)
                } else {
                    text::float(&self.heap.strs[s]).map(V::Float)
                };
                match parsed {
                    None => V::Ctor(prelude.nothing, 0),
                    Some(value) => {
                        let cell = self.heap.cell(Cell::Done(value));
                        let block = self.heap.block_of(&[cell]);
                        V::Ctor(prelude.just, block)
                    }
                }
            }
            IOPure | PutStrLn | IOBind | GetLine | RationalToFloat | FloatToRational => {
                return self.raise(
                    RuntimeErrorKind::Unsupported(format!("primitive {}", prim.name())),
                    node,
                )
            }
        };
        Ok(Ctl::Ret(value))
    }
}

fn integer_to_float(n: &BigInt) -> Result<f64, RuntimeErrorKind> {
    // Binary64 holds every integer below 2^53 exactly, so the conversion
    // needs no rounding and no BigInt division.
    match i64::try_from(n).ok().filter(|n| n.unsigned_abs() < 1 << 53) {
        Some(n) => Ok(n as f64),
        None => numeric::ratio_to_float(n, &1.into()),
    }
}
