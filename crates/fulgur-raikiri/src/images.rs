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
            && original_candidate(&body.bytes)
        {
            self.1.0.lock().unwrap().insert(
                thread::current().id(),
                (body.final_url.clone(), body.bytes.clone()),
            );
        }
        Ok(response)
    }
}

fn original_candidate(data: &[u8]) -> bool {
    data.starts_with(&[0xff, 0xd8])
        || data.starts_with(b"\x89PNG\r\n\x1a\n")
        || (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"))
}

// Only reuse still images whose stored orientation matches the layout.
// Check actual chunks, since their compressed bodies can contain marker
// strings. Leave ordinary untagged PNG/WebP pixels in the layout cache.
fn keep_original(data: &[u8]) -> bool {
    if data.starts_with(&[0xff, 0xd8]) {
        return data.ends_with(&[0xff, 0xd9])
            && yuba::jpeg_metadata(data).is_ok_and(|meta| !meta.has_app1 && !meta.has_other_app2);
    }
    let png = data.starts_with(b"\x89PNG\r\n\x1a\n");
    if !original_candidate(data) {
        return false;
    }
    let mut rest = &data[if png { 8 } else { 12 }..];
    let mut tagged = false;
    while let Some(header) = rest.first_chunk::<8>() {
        let (kind, size) = if png {
            let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            (&header[4..], n.saturating_add(4))
        } else {
            let n = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
            (&header[..4], n.saturating_add(n % 2))
        };
        let Some(next) = rest[8..].get(size..) else {
            return false;
        };
        match kind {
            b"eXIf" | b"EXIF" | b"ANIM" | b"ANMF" | b"acTL" | b"fcTL" => return false,
            b"IHDR" if rest.get(16) != Some(&8) => return false,
            b"iCCP" if png => tagged = true,
            b"ICCP" if !png => tagged = true,
            _ => {}
        }
        rest = next;
    }
    tagged && rest.is_empty()
}

struct Original {
    // Pin the allocation address, not the decoded buffer.
    _identity: Weak<DecodedImage>,
    // Cache negative results too for inline images. Otherwise every repeated
    // placement decodes the same data URL just to check for a profile.
    bytes: Option<Bytes>,
}
#[derive(Default)]
pub(crate) struct Originals(Mutex<HashMap<usize, Original>>);
impl Originals {
    pub fn get(&self, image: &Arc<DecodedImage>) -> Option<Bytes> {
        self.0
            .lock()
            .unwrap()
            .get(&(Arc::as_ptr(image) as usize))
            .and_then(|r| r.bytes.clone())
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
        let Some(image) = source.get_decoded(url) else {
            return;
        };
        let identity = Arc::as_ptr(&image) as usize;
        let inline = fetched.is_none();
        let bytes = if let Some((key, bytes)) = fetched {
            if &key != url {
                return;
            }
            bytes
        } else if url.scheme() == "data"
            && ["image/jpeg", "image/png", "image/webp"]
                .iter()
                .any(|mime| {
                    url.path()
                        .get(..mime.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(mime))
                })
        {
            if self.0.lock().unwrap().contains_key(&identity) {
                return;
            }
            let Ok(data) = data_url::DataUrl::process(url.as_str()) else {
                return;
            };
            // Stop at the decoded cache charge even for a tiny image with
            // very large metadata. Cache the decision on repeated placements.
            let mut bytes = Vec::new();
            let decoded = data.decode(|chunk| {
                if chunk.len() > image.rgba.len() - bytes.len() {
                    return Err(());
                }
                bytes.extend_from_slice(chunk);
                Ok(())
            });
            if decoded.is_ok() {
                bytes.into()
            } else {
                Bytes::new()
            }
        } else {
            return;
        };
        // Never retain more source bytes than the decoded cache charge.
        let bytes = (bytes.len() <= image.rgba.len() && keep_original(&bytes)).then_some(bytes);
        if !inline && bytes.is_none() {
            return;
        }
        self.0.lock().unwrap().insert(
            identity,
            Original {
                _identity: Arc::downgrade(&image),
                bytes,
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
