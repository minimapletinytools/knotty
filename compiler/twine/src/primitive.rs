//! Runtime primitive registry. Unimplemented library
//! declarations produce an explicit Unsupported error if demanded.
use crate::machine::constructors::PRELUDE as ctor;
use crate::machine::{IoAction, PrimitiveArguments, RuntimeErrorKind as Error, ThunkId, Value};
use crate::{numeric, text};
use knot_core::{wrapping_int, Literal, Origin};
use num_bigint::BigInt;
use std::cmp::Ordering;

/// Declare `Prim`, the enum of runtime primitives. Each row gives a variant,
/// the primitive's name in the libraries, the number of arguments it takes,
/// and `true` if the machine forces every argument before it runs the
/// primitive.
macro_rules! primitives {
    ($($variant:ident = $name:literal, $arity:literal, $strict:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Prim {
            $($variant,)*
        }
        impl Prim {
            /// Return the primitive that the libraries declare as `name`.
            pub(crate) fn from_name(name: &str) -> Option<Self> {
                Some(match name {
                    $($name => Self::$variant,)*
                    _ => return None,
                })
            }
            pub(crate) fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
            pub(crate) fn arity(self) -> usize {
                match self {
                    $(Self::$variant => $arity,)*
                }
            }
            pub(crate) fn strict(self) -> bool {
                match self {
                    $(Self::$variant => $strict,)*
                }
            }
        }
    };
}
primitives! {
    IOPure = "primIOPure", 1, false;
    PutStrLn = "primPutStrLn", 1, false;
    IOBind = "primIOBind", 2, false;
    GetLine = "primGetLine", 0, false;
    Error = "error", 1, true;
    IntShow = "primIntShow", 1, true;
    IntToInteger = "primIntToInteger", 1, true;
    IntegerShow = "primIntegerShow", 1, true;
    IntegerToInt = "primIntegerToInt", 1, true;
    StringLength = "primStringLength", 1, true;
    IntEq = "primIntEq", 2, true;
    IntCompare = "primIntCompare", 2, true;
    IntAdd = "primIntAdd", 2, true;
    IntSub = "primIntSub", 2, true;
    IntMul = "primIntMul", 2, true;
    IntQuot = "primIntQuot", 2, true;
    IntRem = "primIntRem", 2, true;
    IntegerEq = "primIntegerEq", 2, true;
    IntegerCompare = "primIntegerCompare", 2, true;
    IntegerAdd = "primIntegerAdd", 2, true;
    IntegerSub = "primIntegerSub", 2, true;
    IntegerMul = "primIntegerMul", 2, true;
    IntegerQuot = "primIntegerQuot", 2, true;
    IntegerRem = "primIntegerRem", 2, true;
    StringEq = "primStringEq", 2, true;
    StringCompare = "primStringCompare", 2, true;
    StringAppend = "primStringAppend", 2, true;
    StringTake = "primStringTake", 2, true;
    StringDrop = "primStringDrop", 2, true;
    FloatNegate = "primFloatNegate", 1, true;
    FloatAbs = "primFloatAbs", 1, true;
    FloatSignum = "primFloatSignum", 1, true;
    FloatShow = "primFloatShow", 1, true;
    FloatToRational = "primFloatToRational", 1, true;
    RationalToFloat = "primRationalToFloat", 1, true;
    FloatTruncate = "primFloatTruncate", 1, true;
    FloatFloor = "primFloatFloor", 1, true;
    FloatCeiling = "primFloatCeiling", 1, true;
    FloatRound = "primFloatRound", 1, true;
    IntegerToFloat = "primIntegerToFloat", 1, true;
    FloatIsNaN = "primFloatIsNaN", 1, true;
    FloatIsInfinite = "primFloatIsInfinite", 1, true;
    FloatExp = "primFloatExp", 1, true;
    FloatLog = "primFloatLog", 1, true;
    FloatSqrt = "primFloatSqrt", 1, true;
    FloatSin = "primFloatSin", 1, true;
    FloatCos = "primFloatCos", 1, true;
    FloatTan = "primFloatTan", 1, true;
    FloatAsin = "primFloatAsin", 1, true;
    FloatAcos = "primFloatAcos", 1, true;
    FloatAtan = "primFloatAtan", 1, true;
    FloatSinh = "primFloatSinh", 1, true;
    FloatCosh = "primFloatCosh", 1, true;
    FloatTanh = "primFloatTanh", 1, true;
    FloatAsinh = "primFloatAsinh", 1, true;
    FloatAcosh = "primFloatAcosh", 1, true;
    FloatAtanh = "primFloatAtanh", 1, true;
    FloatEq = "primFloatEq", 2, true;
    FloatCompare = "primFloatCompare", 2, true;
    FloatLt = "primFloatLt", 2, true;
    FloatLe = "primFloatLe", 2, true;
    FloatGt = "primFloatGt", 2, true;
    FloatGe = "primFloatGe", 2, true;
    FloatAdd = "primFloatAdd", 2, true;
    FloatSub = "primFloatSub", 2, true;
    FloatMul = "primFloatMul", 2, true;
    FloatDiv = "primFloatDiv", 2, true;
    FloatPow = "primFloatPow", 2, true;
    FloatAtan2 = "primFloatAtan2", 2, true;
    StringChr = "primStringChr", 1, true;
    StringConcat = "primStringConcat", 1, true;
    StringIsAlpha = "primStringIsAlpha", 1, true;
    StringIsAlphaNum = "primStringIsAlphaNum", 1, true;
    StringIsLower = "primStringIsLower", 1, true;
    StringIsSpace = "primStringIsSpace", 1, true;
    StringIsUpper = "primStringIsUpper", 1, true;
    StringOrd = "primStringOrd", 1, true;
    StringShow = "primStringShow", 1, true;
    StringStrip = "primStringStrip", 1, true;
    StringToFloat = "primStringToFloat", 1, true;
    StringToInt = "primStringToInt", 1, true;
    StringToList = "primStringToList", 1, true;
    StringToLower = "primStringToLower", 1, true;
    StringToUpper = "primStringToUpper", 1, true;
    StringIsInfixOf = "primStringIsInfixOf", 2, true;
    StringIsPrefixOf = "primStringIsPrefixOf", 2, true;
    StringIsSuffixOf = "primStringIsSuffixOf", 2, true;
    StringSplitOn = "primStringSplitOn", 2, true;
    StringReplace = "primStringReplace", 3, true;
}
fn invalid() -> Error {
    Error::InvalidCore("primitive argument type".into())
}
pub(crate) fn int(v: &Value) -> Result<i64, Error> {
    if let Value::Lit(Literal::Int(n)) = v {
        Ok(*n)
    } else {
        Err(invalid())
    }
}
pub(crate) fn integer(v: &Value) -> Result<&BigInt, Error> {
    if let Value::Lit(Literal::Integer(n)) = v {
        Ok(n)
    } else {
        Err(invalid())
    }
}
pub(crate) fn string(v: &Value) -> Result<&str, Error> {
    if let Value::Lit(Literal::String(s)) = v {
        Ok(s)
    } else {
        Err(invalid())
    }
}
pub(crate) fn float(v: &Value) -> Result<f64, Error> {
    if let Value::Lit(Literal::Float(n)) = v {
        Ok(*n)
    } else {
        Err(invalid())
    }
}
/// Round `x` to an Integer the way `prim` does: `FloatFloor` toward negative
/// infinity, `FloatCeiling` toward positive infinity, `FloatRound` to the
/// nearest Integer and a tie to the even one, and `FloatTruncate` toward
/// zero. NaN and the infinities are an error.
pub(crate) fn round(prim: Prim, x: f64) -> Result<BigInt, Error> {
    // Round to a whole Float first: every whole Float converts exactly.
    let whole = match prim {
        Prim::FloatFloor => x.floor(),
        Prim::FloatCeiling => x.ceil(),
        Prim::FloatRound => x.round_ties_even(),
        _ => x,
    };
    numeric::truncate(whole)
}
fn bool_value(b: bool) -> Value {
    Value::Ctor(
        if b {
            ctor.true_.clone()
        } else {
            ctor.false_.clone()
        },
        vec![],
    )
}
fn ordering(o: Ordering) -> Value {
    Value::Ctor(
        match o {
            Ordering::Less => &ctor.lt,
            Ordering::Equal => &ctor.eq,
            Ordering::Greater => &ctor.gt,
        }
        .clone(),
        vec![],
    )
}
pub(crate) fn execute(
    prim: Prim,
    args: &[ThunkId],
    values: &PrimitiveArguments<'_>,
    origin: Origin,
) -> Result<Value, Error> {
    Ok(match prim {
        Prim::IOPure => Value::Io(IoAction::Pure(args[0]), origin),
        Prim::IOBind => Value::Io(IoAction::Bind(args[0], args[1]), origin),
        Prim::PutStrLn => Value::Io(IoAction::PutLine(args[0]), origin),
        Prim::GetLine => Value::Io(IoAction::GetLine, origin),
        Prim::Error => return Err(Error::Error(string(&values[0])?.into())),
        Prim::IntEq => bool_value(int(&values[0])? == int(&values[1])?),
        Prim::IntCompare => ordering(int(&values[0])?.cmp(&int(&values[1])?)),
        Prim::IntShow => Value::Lit(Literal::String(int(&values[0])?.to_string())),
        Prim::IntToInteger => Value::Lit(Literal::Integer(BigInt::from(int(&values[0])?))),
        Prim::IntegerToInt => Value::Lit(Literal::Int(wrapping_int(integer(&values[0])?))),
        Prim::IntAdd | Prim::IntSub | Prim::IntMul | Prim::IntQuot | Prim::IntRem => {
            let a = int(&values[0])?;
            let b = int(&values[1])?;
            let n = match prim {
                Prim::IntAdd => a.wrapping_add(b),
                Prim::IntSub => a.wrapping_sub(b),
                Prim::IntMul => a.wrapping_mul(b),
                _ if b == 0 => return Err(Error::DivideByZero),
                Prim::IntQuot => a.wrapping_div(b),
                _ => a.wrapping_rem(b),
            };
            Value::Lit(Literal::Int(n))
        }
        Prim::IntegerEq => bool_value(integer(&values[0])? == integer(&values[1])?),
        Prim::IntegerCompare => ordering(integer(&values[0])?.cmp(integer(&values[1])?)),
        Prim::IntegerShow => Value::Lit(Literal::String(integer(&values[0])?.to_string())),
        Prim::IntegerAdd | Prim::IntegerSub | Prim::IntegerMul | Prim::IntegerQuot
        | Prim::IntegerRem => {
            let a = integer(&values[0])?;
            let b = integer(&values[1])?;
            let n = match prim {
                Prim::IntegerAdd => a + b,
                Prim::IntegerSub => a - b,
                Prim::IntegerMul => a * b,
                _ if *b == BigInt::from(0) => return Err(Error::DivideByZero),
                Prim::IntegerQuot => a / b,
                _ => a % b,
            };
            Value::Lit(Literal::Integer(n))
        }
        Prim::IntegerToFloat => {
            let n = integer(&values[0])?;
            // Binary64 holds every integer below 2^53 exactly, so the
            // conversion needs no rounding and no BigInt division.
            let exact = i64::try_from(n)
                .ok()
                .filter(|n| n.unsigned_abs() < 1 << 53);
            Value::Lit(Literal::Float(match exact {
                Some(n) => n as f64,
                None => numeric::ratio_to_float(n, &1.into())?,
            }))
        }
        Prim::FloatShow => Value::Lit(Literal::String(numeric::show(float(&values[0])?))),
        Prim::FloatTruncate | Prim::FloatFloor | Prim::FloatCeiling | Prim::FloatRound => {
            Value::Lit(Literal::Integer(round(prim, float(&values[0])?)?))
        }
        Prim::FloatIsNaN => bool_value(float(&values[0])?.is_nan()),
        Prim::FloatIsInfinite => bool_value(float(&values[0])?.is_infinite()),
        Prim::FloatCompare => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            ordering(if a == b {
                Ordering::Equal
            } else if a < b {
                Ordering::Less
            } else {
                Ordering::Greater
            })
        }
        Prim::FloatEq => bool_value(float(&values[0])? == float(&values[1])?),
        Prim::FloatLt => bool_value(float(&values[0])? < float(&values[1])?),
        Prim::FloatLe => bool_value(float(&values[0])? <= float(&values[1])?),
        Prim::FloatGt => bool_value(float(&values[0])? > float(&values[1])?),
        Prim::FloatGe => bool_value(float(&values[0])? >= float(&values[1])?),
        Prim::FloatNegate => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(-a))
        }
        Prim::FloatAbs => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.abs()))
        }
        Prim::FloatSignum => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(if a == 0.0 || a.is_nan() {
                a
            } else {
                a.signum()
            }))
        }
        Prim::FloatExp => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.exp()))
        }
        Prim::FloatLog => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.ln()))
        }
        Prim::FloatSqrt => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.sqrt()))
        }
        Prim::FloatSin => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.sin()))
        }
        Prim::FloatCos => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.cos()))
        }
        Prim::FloatTan => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.tan()))
        }
        Prim::FloatAsin => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.asin()))
        }
        Prim::FloatAcos => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.acos()))
        }
        Prim::FloatAtan => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.atan()))
        }
        Prim::FloatSinh => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.sinh()))
        }
        Prim::FloatCosh => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.cosh()))
        }
        Prim::FloatTanh => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.tanh()))
        }
        Prim::FloatAsinh => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.asinh()))
        }
        Prim::FloatAcosh => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.acosh()))
        }
        Prim::FloatAtanh => {
            let a = float(&values[0])?;
            Value::Lit(Literal::Float(a.atanh()))
        }
        Prim::FloatAdd => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            Value::Lit(Literal::Float(a + b))
        }
        Prim::FloatSub => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            Value::Lit(Literal::Float(a - b))
        }
        Prim::FloatMul => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            Value::Lit(Literal::Float(a * b))
        }
        Prim::FloatDiv => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            Value::Lit(Literal::Float(a / b))
        }
        Prim::FloatPow => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            Value::Lit(Literal::Float(a.powf(b)))
        }
        Prim::FloatAtan2 => {
            let a = float(&values[0])?;
            let b = float(&values[1])?;
            Value::Lit(Literal::Float(a.atan2(b)))
        }
        Prim::StringShow => Value::Lit(Literal::String(text::show(string(&values[0])?))),
        Prim::StringStrip => Value::Lit(Literal::String(
            string(&values[0])?.trim_matches(text::space).into(),
        )),
        Prim::StringToUpper => Value::Lit(Literal::String(
            string(&values[0])?
                .chars()
                .flat_map(char::to_uppercase)
                .collect(),
        )),
        Prim::StringToLower => Value::Lit(Literal::String(
            string(&values[0])?
                .chars()
                .flat_map(char::to_lowercase)
                .collect(),
        )),
        Prim::StringIsPrefixOf => bool_value(string(&values[1])?.starts_with(string(&values[0])?)),
        Prim::StringIsSuffixOf => bool_value(string(&values[1])?.ends_with(string(&values[0])?)),
        Prim::StringIsInfixOf => bool_value(string(&values[1])?.contains(string(&values[0])?)),
        Prim::StringIsSpace
        | Prim::StringIsAlpha
        | Prim::StringIsAlphaNum
        | Prim::StringIsUpper
        | Prim::StringIsLower => bool_value(text::predicate(prim, string(&values[0])?)),
        Prim::StringOrd => {
            let mut chars = string(&values[0])?.chars();
            let c = chars
                .next()
                .filter(|_| chars.next().is_none())
                .ok_or_else(|| {
                    Error::Error("String.ord: expected one Unicode scalar value".into())
                })?;
            Value::Lit(Literal::Int(c as i64))
        }
        Prim::StringChr => {
            let c = u32::try_from(int(&values[0])?)
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| Error::Error("String.chr: invalid Unicode scalar value".into()))?;
            Value::Lit(Literal::String(c.to_string()))
        }
        Prim::StringReplace => Value::Lit(Literal::String(
            string(&values[2])?.replace(string(&values[0])?, string(&values[1])?),
        )),
        Prim::StringEq => bool_value(string(&values[0])? == string(&values[1])?),
        Prim::StringCompare => ordering(string(&values[0])?.cmp(string(&values[1])?)),
        Prim::StringAppend => {
            let (a, b) = (string(&values[0])?, string(&values[1])?);
            let mut joined = String::with_capacity(a.len() + b.len());
            joined.push_str(a);
            joined.push_str(b);
            Value::Lit(Literal::String(joined))
        }
        Prim::StringLength => Value::Lit(Literal::Int(string(&values[0])?.chars().count() as i64)),
        Prim::StringTake | Prim::StringDrop => {
            let n = int(&values[0])?.max(0) as usize;
            let s = string(&values[1])?;
            Value::Lit(Literal::String(if prim == Prim::StringTake {
                s.chars().take(n).collect()
            } else {
                s.chars().skip(n).collect()
            }))
        }
        _ => return Err(Error::Unsupported(format!("primitive {}", prim.name()))),
    })
}

/// Size preflight for outputs which can grow beyond their bounded operands.
pub(crate) fn text_output_bytes(
    prim: Prim,
    values: &PrimitiveArguments<'_>,
) -> Result<Option<usize>, Error> {
    Ok(Some(match prim {
        Prim::StringShow => text::show_len(string(&values[0])?),
        Prim::StringToUpper => string(&values[0])?
            .chars()
            .flat_map(char::to_uppercase)
            .map(char::len_utf8)
            .sum(),
        Prim::StringToLower => string(&values[0])?
            .chars()
            .flat_map(char::to_lowercase)
            .map(char::len_utf8)
            .sum(),
        Prim::StringReplace => {
            let needle = string(&values[0])?;
            if needle.is_empty() {
                return Err(Error::Error("String.replace: empty pattern".into()));
            }
            let replacement = string(&values[1])?;
            let haystack = string(&values[2])?;
            let count = haystack.matches(needle).count();
            (haystack.len() - count * needle.len())
                .saturating_add(count.saturating_mul(replacement.len()))
        }
        _ => return Ok(None),
    }))
}

/// Deliberate gaps in current runtime coverage. The inventory test requires every
/// library primitive to be implemented or listed here.
#[cfg(test)]
const DEFERRED: &[&str] = &[];

#[cfg(test)]
mod tests {
    use super::*;
    use knot_canonical::ast::{CDecl, CType};
    #[test]
    fn registry_matches_library_names_and_implemented_arities() {
        let implemented = [
            "primStringChr",
            "primStringConcat",
            "primStringIsAlpha",
            "primStringIsAlphaNum",
            "primStringIsLower",
            "primStringIsSpace",
            "primStringIsUpper",
            "primStringOrd",
            "primStringShow",
            "primStringStrip",
            "primStringToFloat",
            "primStringToInt",
            "primStringToList",
            "primStringToLower",
            "primStringToUpper",
            "primStringIsInfixOf",
            "primStringIsPrefixOf",
            "primStringIsSuffixOf",
            "primStringSplitOn",
            "primStringReplace",
            "primFloatNegate",
            "primFloatAbs",
            "primFloatSignum",
            "primFloatShow",
            "primFloatToRational",
            "primRationalToFloat",
            "primFloatTruncate",
            "primFloatFloor",
            "primFloatCeiling",
            "primFloatRound",
            "primIntegerToFloat",
            "primFloatIsNaN",
            "primFloatIsInfinite",
            "primFloatExp",
            "primFloatLog",
            "primFloatSqrt",
            "primFloatSin",
            "primFloatCos",
            "primFloatTan",
            "primFloatAsin",
            "primFloatAcos",
            "primFloatAtan",
            "primFloatSinh",
            "primFloatCosh",
            "primFloatTanh",
            "primFloatAsinh",
            "primFloatAcosh",
            "primFloatAtanh",
            "primFloatEq",
            "primFloatCompare",
            "primFloatLt",
            "primFloatLe",
            "primFloatGt",
            "primFloatGe",
            "primFloatAdd",
            "primFloatSub",
            "primFloatMul",
            "primFloatDiv",
            "primFloatPow",
            "primFloatAtan2",
            "error",
            "primGetLine",
            "primIOBind",
            "primIOPure",
            "primIntAdd",
            "primIntCompare",
            "primIntEq",
            "primIntMul",
            "primIntQuot",
            "primIntRem",
            "primIntShow",
            "primIntSub",
            "primIntToInteger",
            "primIntegerAdd",
            "primIntegerCompare",
            "primIntegerEq",
            "primIntegerMul",
            "primIntegerQuot",
            "primIntegerRem",
            "primIntegerShow",
            "primIntegerSub",
            "primIntegerToInt",
            "primPutStrLn",
            "primStringAppend",
            "primStringCompare",
            "primStringDrop",
            "primStringEq",
            "primStringLength",
            "primStringTake",
        ];
        let mut declared = std::collections::BTreeSet::new();
        for (name, _) in knot_canonical::prelude::LIBRARY {
            let module = knot_canonical::canonicalize_library(name).unwrap();
            for declaration in module.decls {
                if let CDecl::Primitive(name, sig) = declaration.node {
                    if name == ":" {
                        continue;
                    } // lowered as a constructor
                    assert!(declared.insert(name.clone()));
                    let mut ty = &sig.node.ty;
                    let mut arity = 0;
                    while let CType::Fn(_, result) = ty {
                        arity += 1;
                        ty = result;
                    }
                    match Prim::from_name(&name) {
                        Some(prim) => {
                            assert_eq!(prim.arity(), arity, "{name}");
                            assert_eq!(prim.name(), name);
                            assert!(!DEFERRED.contains(&name.as_str()));
                        }
                        None => assert!(
                            DEFERRED.contains(&name.as_str()),
                            "unclassified primitive {name}"
                        ),
                    }
                }
            }
        }
        let recorded: std::collections::BTreeSet<_> = implemented
            .iter()
            .chain(DEFERRED)
            .map(|s| s.to_string())
            .collect();
        assert_eq!(recorded, declared);
    }
}
