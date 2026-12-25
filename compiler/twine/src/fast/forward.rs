//! `Forward`: the evaluator of `crate::fast` behind the interface of a
//! `Provenance::ResultOnly` `crate::Session`.
use super::{Session, Stats, Unsupported};
use crate::machine::{self, Limits, Outcome, ValueHandle, ValueReader};
use crate::{HostLinkError, HostRegistry, NativeValue};
use knot_core::{GlobalName, Program};
use std::sync::Arc;

/// An evaluator of one program that returns what `crate::Session::forward`
/// returns: the same values, and for a program that fails the same
/// `Outcome`, origin and trace included.
///
/// `Forward` evaluates in a `fast::Session`. When that session reports an
/// error, runs out of budget or cannot run the program, `Forward` evaluates
/// the program again in a `crate::Session::forward` session and returns the
/// outcome of that session. `fallbacks` counts those runs. A program that
/// fails is therefore evaluated twice.
///
/// `Outcome::Cancelled` comes from whichever session was running.
pub struct Forward {
    program: Arc<Program>,
    limits: Limits,
    /// The registry given to `with_hosts`.
    hosts: Option<Arc<HostRegistry>>,
    fast: Option<Session>,
    /// The session that produced the latest result, when the fast session
    /// did not.
    machine: Option<machine::Session>,
    unsupported: Option<Unsupported>,
    fallbacks: u64,
}
impl Forward {
    pub fn new(program: Arc<Program>, limits: Limits) -> Self {
        let (fast, unsupported) = match Session::new(program.clone(), limits.clone()) {
            Ok(session) => (Some(session), None),
            Err(reason) => (None, Some(reason)),
        };
        Self {
            program,
            limits,
            hosts: None,
            fast,
            machine: None,
            unsupported,
            fallbacks: 0,
        }
    }
    /// Create an evaluator that calls the functions of `hosts` and returns
    /// what `crate::Session::forward_with_hosts` returns. Return an error
    /// if the program calls a function that `hosts` lacks or has with
    /// another signature.
    pub fn with_hosts(
        program: Arc<Program>,
        limits: Limits,
        hosts: Arc<HostRegistry>,
    ) -> Result<Self, HostLinkError> {
        let fast = Session::with_hosts(program.clone(), limits.clone(), hosts.clone())?;
        Ok(Self {
            program,
            limits,
            hosts: Some(hosts),
            fast: Some(fast),
            machine: None,
            unsupported: None,
            fallbacks: 0,
        })
    }
    /// A `crate::Session::forward` session with the registry of this
    /// evaluator.
    fn session(&self) -> machine::Session {
        match &self.hosts {
            Some(hosts) => machine::Session::forward_with_hosts(
                self.program.clone(),
                self.limits.clone(),
                hosts.clone(),
            )
            .expect("`with_hosts` linked the program"),
            None => machine::Session::forward(self.program.clone(), self.limits.clone()),
        }
    }
    /// The value of a host type that `handle` names, or `None` for a value
    /// of another kind.
    pub fn native_value(&self, handle: ValueHandle) -> Result<Option<&NativeValue>, Outcome> {
        match (&self.machine, &self.fast) {
            (Some(machine), _) => machine.native_value(handle),
            (None, Some(fast)) => fast.native_value(handle),
            (None, None) => Err(Outcome::ForeignValue),
        }
    }
    /// The reason the fast evaluator cannot run the program, if any.
    pub fn unsupported(&self) -> Option<&Unsupported> {
        self.unsupported.as_ref()
    }
    /// The number of `evaluate` calls that a `crate::Session` answered.
    pub fn fallbacks(&self) -> u64 {
        self.fallbacks
    }
    /// The counters of the fast session, or `None` if there is none.
    pub fn stats(&self) -> Option<Stats> {
        self.fast.as_ref().map(Session::stats)
    }
    /// Evaluate global `name` to weak head normal form. Read the value
    /// through `read_values`.
    pub fn evaluate(&mut self, name: &GlobalName) -> Result<ValueHandle, Outcome> {
        if self.machine.is_none() {
            if let Some(fast) = &mut self.fast {
                match fast.evaluate(name) {
                    Ok(value) => return Ok(value),
                    Err(Outcome::Cancelled) => return Err(Outcome::Cancelled),
                    Err(_) => {}
                }
            }
            self.fast = None;
            self.machine = Some(self.session());
        }
        self.fallbacks += 1;
        self.machine
            .as_mut()
            .expect("the session created above")
            .evaluate(name)
    }
    /// A reader of the session that answered the latest `evaluate`.
    pub fn read_values(&mut self) -> ValueReader<'_> {
        if self.machine.is_none() && self.fast.is_none() {
            self.machine = Some(self.session());
        }
        match &mut self.machine {
            Some(machine) => machine.read_values(),
            None => self
                .fast
                .as_mut()
                .expect("one of the two sessions")
                .read_values(),
        }
    }
}
