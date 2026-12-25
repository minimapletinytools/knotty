//! The runner of a drawing's kept scene session, for either evaluator.
use std::sync::Arc;
use twine::{Limits, Outcome, RerunReport, ValueHandle, ValueReader};

/// A `twine::Rerun`, or a `twine::fast::Rerun` for a drawing that uses the
/// fast evaluator. Both give every revision the values of a new session, and
/// the decoders read either through a `ValueReader`.
pub enum SceneRerun {
    Twine(twine::Rerun),
    Fast(twine::fast::Rerun),
}
impl SceneRerun {
    pub fn new(fast: bool, limits: Limits) -> Self {
        if fast {
            Self::Fast(twine::fast::Rerun::new(limits))
        } else {
            Self::Twine(twine::Rerun::new(limits))
        }
    }
    pub fn is_fast(&self) -> bool {
        matches!(self, Self::Fast(_))
    }
    pub fn evaluate(
        &mut self,
        program: &Arc<knot_core::Program>,
        name: &knot_core::GlobalName,
    ) -> Result<ValueHandle, Outcome> {
        match self {
            Self::Twine(rerun) => rerun.evaluate(program, name),
            Self::Fast(rerun) => rerun.evaluate(program, name),
        }
    }
    pub fn report(&self) -> RerunReport {
        match self {
            Self::Twine(rerun) => rerun.report(),
            Self::Fast(rerun) => rerun.report(),
        }
    }
    pub fn read_values(&mut self) -> Option<ValueReader<'_>> {
        match self {
            Self::Twine(rerun) => rerun.read_values(),
            Self::Fast(rerun) => rerun.read_values(),
        }
    }
    pub fn restart(&mut self) {
        match self {
            Self::Twine(rerun) => rerun.restart(),
            Self::Fast(rerun) => rerun.restart(),
        }
    }
    /// The counters of the fast runner, or `None` for a `twine::Rerun`.
    pub fn fast_stats(&self) -> Option<twine::fast::RerunStats> {
        match self {
            Self::Twine(_) => None,
            Self::Fast(rerun) => Some(rerun.stats()),
        }
    }
}
