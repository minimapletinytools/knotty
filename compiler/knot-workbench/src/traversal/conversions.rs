//! The declared conversions of requests at a call (unravel-design.md §5,
//! "Conversions"). A call whose unravels do not take the type of its request
//! converts the request once, through an instance of `FromSensitivity` or
//! `ToSensitivity`, to a type that one of them takes. The checker chooses the
//! instance and the unravel (`knot_checker::annotation::unravel::select_converted`).
//! The request and the converted request are both obligations of the edit.
use super::*;
use knot_checker::annotation::unravel::Conversion;

/// The conversion that a call makes before its unravel: which class converts
/// the request, and the unravel that takes the result.
#[derive(Clone, Debug)]
pub(super) struct ConvertedCall {
    pub conversion: Conversion,
    /// The type of the converted request.
    pub request: Ty,
    /// The index of the unravel that takes the converted request.
    pub rule: usize,
    /// The type of the input requests that the unravel answers with.
    pub input: Ty,
}

/// What a call does when the conversion of its request answers `Nothing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unanswered {
    /// The call snags: a pin, a splice or a lash may still answer the
    /// request.
    Snag,
    /// The edit fails at the call, and nothing else is tried.
    #[allow(dead_code)]
    Fail,
}

/// The engine's choice of what a conversion that answers `Nothing` does.
/// unravel-design.md §2, "Unravel selection", says that it is a snag.
pub(super) const UNANSWERED: Unanswered = Unanswered::Snag;

impl Unanswered {
    /// End the unravel of the call at `site`, whose request did not convert.
    pub(super) fn refuse(self, walker: &mut Walker<'_>, site: &Site) -> Result<(), EditError> {
        match self {
            Unanswered::Snag => walker.snag(site),
            Unanswered::Fail => {
                unsupported("the conversion of the request at this call answered Nothing")
            }
        }
    }
}

impl Walker<'_> {
    /// Convert `request`, the request for the call at `site`, as `conversion`
    /// says, and record the converted request as an obligation on the value
    /// of the call. The caller has recorded `request` itself. Returns `None`
    /// when the conversion answers `Nothing`.
    pub(super) fn convert_request(
        &mut self,
        site: &Site,
        request: &TypedValue,
        conversion: &ConvertedCall,
    ) -> Result<Option<TypedValue>, EditError> {
        self.probes.declarations.clear();
        let answer = self.probes.call_typed(
            &format!("Prelude.{}", conversion.conversion.method()),
            &[request.clone()],
            &Ty::Named("Maybe".into(), vec![conversion.request.clone()]),
        )?;
        let Some(converted) = self.probes.maybe_payload(&answer, &conversion.request)? else {
            return Ok(None);
        };
        self.obligations
            .push((site.clone(), converted.clone(), conversion.request.clone()));
        Ok(Some(converted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The design says that a conversion that answers `Nothing` is a snag.
    #[test]
    fn a_conversion_that_answers_nothing_is_a_snag() {
        assert_eq!(UNANSWERED, Unanswered::Snag);
    }
}
