//! Calls of the functions of a `HostRegistry` from a `fast::Session`. A call
//! converts, checks and charges what `Session::host` in `machine.rs` does,
//! and reports the same errors.
use super::code::NodeId;
use super::eval::{Ctl, Fault, Frame, Step};
use super::heap::{Block, Cell, V};
use super::Session;
use crate::machine::RuntimeErrorKind;
use crate::{HostContext, HostError, HostValue};

impl Session {
    /// Call host function `host` of `Code::hosts` with the cells of `block`.
    /// The function takes the values of the cells, evaluated from the left:
    /// the first `at` are on `State::vals` already.
    pub(super) fn host_cells(&mut self, host: u32, block: Block, at: u32, node: NodeId) -> Step {
        let arity = self.code.hosts[host as usize].1;
        for index in at..arity {
            let cell = self.heap.field(block, index);
            match self.heap.cells[cell as usize] {
                Cell::Done(value) => self.machine.vals.push(value),
                _ => {
                    self.machine.stack.push(Frame::HostCells {
                        host,
                        at: index,
                        block,
                        node,
                    });
                    return self.enter(cell);
                }
            }
        }
        let start = self.machine.vals.len() - arity as usize;
        let values = self.machine.vals.split_off(start);
        self.host_call(host, &values, node)
    }
    /// Call host function `host` with evaluated arguments. Each call runs
    /// the callback: the cell that demanded the call keeps the result.
    pub(super) fn host_call(&mut self, host: u32, values: &[V], node: NodeId) -> Step {
        let registry = self.hosts.clone();
        let function = registry
            .function(&self.code.hosts[host as usize].0)
            .expect("the compiler found the function");
        let mut arguments = Vec::with_capacity(values.len());
        for (value, ty) in values.iter().zip(&function.signature.parameters) {
            let argument = match *value {
                V::Int(n) => HostValue::Int(n),
                V::Float(f) => HostValue::Float(f),
                V::Unit => HostValue::Unit,
                V::Str(s) => {
                    let text = self.heap.strs[s as usize].to_string();
                    self.charge(text.len())?;
                    HostValue::String(text)
                }
                V::Integer(n) => {
                    let n = self.heap.ints[n as usize].clone();
                    self.charge(n.bits().div_ceil(8) as usize)?;
                    HostValue::Integer(n)
                }
                V::Native(native) => HostValue::Native(self.heap.natives[native as usize].clone()),
                V::Ctor(ctor, 0) if ctor == self.code.prelude.true_ => HostValue::Bool(true),
                V::Ctor(ctor, 0) if ctor == self.code.prelude.false_ => HostValue::Bool(false),
                _ => return Err(self.invalid("invalid host argument", node)),
            };
            if !argument.matches(ty, &registry) {
                return Err(self.invalid("host argument type mismatch", node));
            }
            arguments.push(argument);
        }
        self.tick()?;
        self.stats.host_calls += 1;
        let mut context = HostContext::new(
            &registry,
            &self.limits.cancellation,
            self.limits.steps.saturating_sub(self.machine.steps()),
            self.limits.host_bytes.saturating_sub(self.stats.host_bytes),
        );
        // A callback that panics fails this call and leaves the session
        // usable.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (function.call)(&mut context, &arguments)
        }))
        .unwrap_or_else(|_| Err(HostError::Message("host callback panicked".into())));
        let _ = context.check_cancelled();
        let (work, bytes, stopped) = (context.work_used, context.bytes_used, context.stopped);
        // `HostContext::charge_work` has kept `work` within the steps left.
        self.charge_work(work)?;
        self.stats.host_bytes += bytes;
        let result = match stopped {
            Some(error) => Err(error),
            None => result,
        };
        let result = match result {
            Ok(value) => value,
            Err(HostError::Message(message)) => {
                return Err(self.fail(RuntimeErrorKind::Host(message), node))
            }
            Err(HostError::Cancelled) => return Err(Fault::Cancelled),
            Err(HostError::BudgetExhausted) => return Err(Fault::Budget),
        };
        if !result.matches(&function.signature.result, &registry) {
            return Err(self.fail(
                RuntimeErrorKind::Host("host result type mismatch".into()),
                node,
            ));
        }
        Ok(Ctl::Ret(match result {
            HostValue::Int(n) => V::Int(n),
            HostValue::Float(f) => V::Float(f),
            HostValue::Unit => V::Unit,
            HostValue::String(text) => {
                self.charge(text.len())?;
                self.heap.string(text.into())
            }
            HostValue::Integer(n) => {
                self.charge(n.bits().div_ceil(8) as usize)?;
                self.heap.integer(n)
            }
            HostValue::Bool(true) => V::Ctor(self.code.prelude.true_, 0),
            HostValue::Bool(false) => V::Ctor(self.code.prelude.false_, 0),
            HostValue::Native(native) => {
                self.heap.natives.push(native);
                V::Native(self.heap.natives.len() as u32 - 1)
            }
        }))
    }
}
