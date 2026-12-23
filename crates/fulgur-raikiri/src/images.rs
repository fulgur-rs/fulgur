//! Consumer-selected fallback for unavailable ordinary image resources.

use raikiri_traits::{
    IntrinsicBox, ReplacedResolver, ResolveDisposition, ResolvedIntrinsic, ResolverError,
    ResolverRequest,
};

pub(crate) struct OptionalImages<'a, R>(pub(crate) &'a R);

impl<R: ReplacedResolver> ReplacedResolver for OptionalImages<'_, R> {
    fn resolve(
        &self,
        request: ResolverRequest<'_>,
    ) -> std::result::Result<ResolvedIntrinsic, ResolverError> {
        match self.0.resolve(request) {
            Err(error) if limit_message(&error).is_some() => Err(error),
            // Missing and malformed optional resources still use the layout fallback.
            Err(error) => Ok(ResolvedIntrinsic::new(
                IntrinsicBox::new(0.0, 0.0),
                ResolveDisposition::Fallback {
                    reason: error.to_string(),
                },
            )),
            ok => ok,
        }
    }
}

// raikiri-net 0.0.18 reports its resource limits as untyped decode errors.
// Only propagate known messages, never arbitrary URL or decoder text.
fn limit_message(error: &ResolverError) -> Option<&str> {
    let ResolverError::Decode(message) = error else {
        return None;
    };
    let reason = message
        .strip_prefix("data URL image decode failed: ")
        .unwrap_or(message);
    match reason {
        "image cache resource limit exceeded"
        | "image input exceeds byte limit"
        | "decoded image dimensions overflow byte count"
        | "decoded image exceeds cache byte budget"
        | "decoding the image needs more than twice its byte budget" => Some(reason),
        _ => None,
    }
}

pub(crate) fn layout_error(error: raikiri_traits::RenderError) -> fulgur_core::Error {
    if let raikiri_traits::RenderError::Resolver(ref cause) = error
        && let Some(reason) = limit_message(cause)
    {
        return fulgur_core::Error::Layout(reason.into());
    }
    fulgur_core::Error::Layout(error.to_string())
}

/// CSS image preloads have a separate budget. Layout reports exhaustion
/// through warnings, even when no replaced-element resolver was invoked.
pub(crate) fn check_limits(warnings: &[raikiri_html::RenderWarning]) -> fulgur_core::Result<()> {
    for warning in warnings {
        if let raikiri_html::WarningKind::ResourceLimitExceeded {
            kind: raikiri_traits::ResourceKind::Image,
            limit,
            actual,
        } = warning.kind
        {
            return Err(fulgur_core::Error::Layout(format!(
                "image resource limit exceeded (limit {limit}, observed {actual})"
            )));
        }
    }
    Ok(())
}
