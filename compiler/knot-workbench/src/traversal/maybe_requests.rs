//! Requests of the Prelude's type `MaybeRequest s`, which an unravel can return
//! for any input. The engine recognises the type by its name, and never treats
//! another request type as one that can hold no request.
use super::*;

/// Returns the type `s` where `ty` is `MaybeRequest s`, and `None` otherwise.
pub(super) fn payload(ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::Named(name, args) if name == "MaybeRequest" && args.len() == 1 => Some(&args[0]),
        _ => None,
    }
}
impl Walker<'_> {
    /// Visits `site` with the request that a `JustRequest` holds, or checks a
    /// `NoRequest` and leaves the value unchanged. A request of any other type
    /// goes to `walk_one`.
    pub(super) fn run_maybe_request(
        &mut self,
        site: Site,
        request: TypedValue,
        ty: Ty,
    ) -> Result<(), EditError> {
        if let Some(inner) = payload(&ty) {
            let (constructor, arity) = self.probes.constructor_live(&request)?;
            if constructor.module == ["Prelude"] && constructor.name == "NoRequest" && arity == 0 {
                // Check the relation even for an unconstrained request. The
                // standard instance does not demand the source value.
                if !self.fits(&site, &request, &ty)? {
                    return Err(EditError::ValidationFailed);
                }
                return Ok(());
            }
            if constructor.module != ["Prelude"] || constructor.name != "JustRequest" || arity != 1
            {
                return Err(EditError::Internal(
                    "invalid MaybeRequest constructor".into(),
                ));
            }
            let request = self.held_request(request, inner)?;
            return self.schedule(site, request, inner.clone());
        }
        self.walk_one(site, request, ty)
    }
    /// The request of the type `inner` that `request`, a `JustRequest`, holds.
    pub(super) fn held_request(
        &mut self,
        request: TypedValue,
        inner: &Ty,
    ) -> Result<TypedValue, EditError> {
        self.probes.declarations.clear();
        self.probes.call_typed(
            "\\request -> case request of\n  JustRequest wanted -> wanted\n  NoRequest -> error \"NoRequest holds no request\"",
            &[request],
            inner,
        )
    }
}
