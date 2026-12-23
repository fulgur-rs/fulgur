//! Consumer-selected fallback for unavailable ordinary image resources.

use raikiri_traits::{
    IntrinsicBox, ReplacedResolver, ResolveDisposition, ResolvedIntrinsic, ResolverError,
    ResolverRequest,
};

use bytes::Bytes;
use raikiri_traits::{
    DecodedImage, ImagePixelSource,
    net::{FetchOutcome, NetworkError, NetworkProvider, Request},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    thread::{self, ThreadId},
};

pub(crate) struct Resources<'a> {
    pub inner: raikiri_html::RenderResources<'a>,
    pub originals: &'a Originals,
    pub cmyk_profile: Option<&'a [u8]>,
}
impl<'a> std::ops::Deref for Resources<'a> {
    type Target = raikiri_html::RenderResources<'a>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

// Only the image resolver uses this provider. Never re-open a path after
// the sandbox and resource policy have authorized and decoded its contents.
#[derive(Default)]
pub(crate) struct Pending(Mutex<HashMap<ThreadId, (url::Url, Bytes)>>);

pub(crate) struct Capture<'a>(pub &'a crate::bundle::Sandbox, pub &'a Pending);
impl NetworkProvider for Capture<'_> {
    fn fetch_one_hop(&self, request: Request) -> Result<FetchOutcome, NetworkError> {
        let response = self.0.fetch_one_hop(request)?;
        if let FetchOutcome::Body(body) = &response
            && body.bytes.starts_with(&[0xff, 0xd8])
        {
            self.1.0.lock().unwrap().insert(
                thread::current().id(),
                (body.final_url.clone(), body.bytes.clone()),
            );
        }
        Ok(response)
    }
}

struct Original {
    // Pin the allocation address, not the decoded buffer.
    _identity: Weak<DecodedImage>,
    jpeg: Bytes,
}
#[derive(Default)]
pub(crate) struct Originals(Mutex<HashMap<usize, Original>>);
impl Originals {
    pub fn get(&self, image: &Arc<DecodedImage>) -> Option<Bytes> {
        self.0
            .lock()
            .unwrap()
            .get(&(Arc::as_ptr(image) as usize))
            .map(|r| r.jpeg.clone())
    }

    fn remember(
        &self,
        source: &dyn ImagePixelSource,
        url: &url::Url,
        fetched: Option<(url::Url, Bytes)>,
    ) {
        // The vector source can rasterize on demand. Only inspect pixels
        // the resolver has already decoded under its resource budget.
        if fetched.is_none() && url.scheme() != "data" {
            return;
        }
        if source.decoded_byte_len(url).is_none() {
            return;
        }
        let jpeg = if let Some((key, bytes)) = fetched {
            if &key != url {
                return;
            }
            bytes
        } else if url.scheme() == "data"
            && url
                .path()
                .get(..10)
                .is_some_and(|s| s.eq_ignore_ascii_case("image/jpeg"))
        {
            let Some(image) = source.get_decoded(url) else {
                return;
            };
            if self.get(&image).is_some() {
                return;
            }
            let Ok(data) = data_url::DataUrl::process(url.as_str()) else {
                return;
            };
            let Ok((bytes, _)) = data.decode_to_vec() else {
                return;
            };
            bytes.into()
        } else {
            return;
        };
        // Preserve Raikiri's orientation and embedded-profile conversions.
        // Conservative false positives in comments use the decoded pixels.
        if !jpeg.starts_with(&[0xff, 0xd8])
            || !jpeg.ends_with(&[0xff, 0xd9])
            || jpeg.windows(2).any(|p| matches!(p, [0xff, 0xe1 | 0xe2]))
        {
            return;
        }
        let Some(image) = source.get_decoded(url) else {
            return;
        };
        // Never retain more source bytes than the decoded cache charge.
        if jpeg.len() > image.rgba.len() {
            return;
        }
        self.0.lock().unwrap().insert(
            Arc::as_ptr(&image) as usize,
            Original {
                _identity: Arc::downgrade(&image),
                jpeg,
            },
        );
    }
}

pub(crate) struct OptionalImages<'a, R>(pub &'a R, pub &'a Pending, pub &'a Originals);

impl<R: ReplacedResolver + ImagePixelSource> ReplacedResolver for OptionalImages<'_, R> {
    fn resolve(
        &self,
        request: ResolverRequest<'_>,
    ) -> std::result::Result<ResolvedIntrinsic, ResolverError> {
        let url = request.url();
        let mut forwarded = ResolverRequest::new(url);
        if let Some(policy) = request.policy() {
            forwarded = forwarded.with_policy(policy);
        }
        let result = self.0.resolve(forwarded);
        let fetched = self.1.0.lock().unwrap().remove(&thread::current().id());
        if result.is_ok() {
            self.2.remember(self.0, url, fetched);
        }
        match result {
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
