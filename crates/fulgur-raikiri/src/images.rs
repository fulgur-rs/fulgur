//! Consumer-selected fallback for unavailable ordinary image resources.

use raikiri_traits::{
    IntrinsicBox, ReplacedResolver, ResolveDisposition, ResolvedIntrinsic, ResolverError,
    ResolverRequest,
};

use bytes::Bytes;
use yuba::ImageOrientation;

#[derive(Clone, Copy)]
pub(crate) struct NativeImage {
    pub id: yuba::ImageId,
    pub orientation: ImageOrientation,
}
impl NativeImage {
    pub fn draw(
        self,
        page: &mut yuba::Page<'_, impl Write>,
        bounds: yuba::PageBox,
    ) -> io::Result<()> {
        page.draw_image_oriented(self.id, bounds, self.orientation)
    }
}
use raikiri_traits::{
    DecodedImage, ImagePixelSource,
    net::{FetchOutcome, NetworkError, NetworkProvider, Request},
};
use std::{
    collections::HashMap,
    io::{self, Read, Seek, SeekFrom, Write},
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
struct Fetched {
    url: url::Url,
    bytes: Bytes,
    shared: bool,
}

#[derive(Default)]
pub(crate) struct Pending(Mutex<HashMap<ThreadId, Fetched>>);

pub(crate) struct Capture<'a>(pub &'a crate::bundle::Sandbox, pub &'a Pending);
impl NetworkProvider for Capture<'_> {
    fn fetch_one_hop(&self, request: Request) -> Result<FetchOutcome, NetworkError> {
        let (response, shared) = self.0.fetch_with_origin(request)?;
        if let FetchOutcome::Body(body) = &response
            && original_candidate(&body.bytes)
        {
            self.1.0.lock().unwrap().insert(
                thread::current().id(),
                Fetched {
                    url: body.final_url.clone(),
                    bytes: body.bytes.clone(),
                    shared,
                },
            );
        }
        Ok(response)
    }
}

fn original_candidate(data: &[u8]) -> bool {
    data.starts_with(&[0xff, 0xd8])
        || data.starts_with(b"GIF89a")
        || data.starts_with(b"GIF87a")
        || data.starts_with(b"\x89PNG\r\n\x1a\n")
        || (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"))
}

// GIF and WebP use the first frame in both layout and output. Keep APNG
// on the layout path since its default image can differ from frame one.
// Check actual chunks, since their compressed bodies can contain marker
// strings. Leave ordinary untagged PNG/WebP pixels in the layout cache.
fn original_orientation(data: &[u8], oversized: bool) -> Option<ImageOrientation> {
    if data.starts_with(b"GIF") {
        // Pass malformed extensions to Yuba so registration reports the error.
        return (!matches!(yuba::gif_icc_bytes(data), Ok(0)))
            .then_some(ImageOrientation::NoTransforms);
    }
    if data.starts_with(&[0xff, 0xd8]) {
        let meta = yuba::jpeg_metadata(data).ok()?;
        if !data.ends_with(&[0xff, 0xd9])
            || meta.has_other_app2
            || (oversized && meta.icc_bytes == 0)
        {
            return None;
        }
        return if meta.has_app1 {
            meta.orientation
        } else {
            Some(ImageOrientation::NoTransforms)
        };
    }
    let png = data.starts_with(b"\x89PNG\r\n\x1a\n");
    if !original_candidate(data) {
        return None;
    }
    let mut rest = &data[if png { 8 } else { 12 }..];
    let mut has_exif = false;
    let mut tagged = false;
    while let Some(header) = rest.first_chunk::<8>() {
        let (kind, size) = if png {
            let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            (&header[4..], n.saturating_add(4))
        } else {
            let n = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
            (&header[..4], n.saturating_add(n % 2))
        };
        let next = rest[8..].get(size..)?;
        match kind {
            b"EXIF" if !png => has_exif = true,
            b"eXIf" if png => {}
            b"ANIM" | b"ANMF" if png => return None,
            b"eXIf" | b"EXIF" | b"acTL" | b"fcTL" => return None,
            b"IHDR" if rest.get(16) != Some(&8) => return None,
            b"iCCP" if png => tagged = true,
            b"ICCP" if !png => tagged = true,
            _ => {}
        }
        rest = next;
    }
    if !tagged || !rest.is_empty() {
        return None;
    }
    // Layout uses image 0.25.6, which applies WebP Exif but ignores PNG eXIf.
    if has_exif {
        yuba::image_orientation(data).ok()?
    } else {
        Some(ImageOrientation::NoTransforms)
    }
}

struct Original {
    // Pin the allocation address, not the decoded buffer.
    _identity: Weak<DecodedImage>,
    // Cache negative results too for inline images. Otherwise every repeated
    // placement decodes the same data URL just to check for a profile.
    bytes: Option<(Payload, ImageOrientation)>,
}

enum Payload {
    Shared(Bytes),
    Stored { offset: u64, len: usize },
    Failed(Arc<io::Error>),
}

#[derive(Default)]
struct Cache {
    entries: HashMap<usize, Original>,
    // One private handle per document, opened only for oversized local
    // images. The PDF writer never seeks. A table replay may read again.
    spill: Option<std::fs::File>,
}

impl Cache {
    // Resolver errors can be treated as missing optional images. Preserve
    // the actual I/O failure for the writer when an image is used.
    fn store(&mut self, bytes: &[u8]) -> Payload {
        self.append(bytes)
            .unwrap_or_else(|e| Payload::Failed(Arc::new(e)))
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<Payload> {
        if self.spill.is_none() {
            self.spill = Some(tempfile::tempfile()?);
        }
        let file = self.spill.as_mut().unwrap();
        let offset = file.seek(SeekFrom::End(0))?;
        file.write_all(bytes)?;
        Ok(Payload::Stored {
            offset,
            len: bytes.len(),
        })
    }

    fn load(&mut self, identity: usize) -> io::Result<Option<(Bytes, ImageOrientation)>> {
        match self
            .entries
            .get(&identity)
            .and_then(|entry| entry.bytes.as_ref())
        {
            None => Ok(None),
            Some((Payload::Shared(bytes), orientation)) => Ok(Some((bytes.clone(), *orientation))),
            Some((Payload::Failed(err), _)) => Err(io::Error::new(err.kind(), err.clone())),
            Some((Payload::Stored { offset, len }, orientation)) => {
                let file = self
                    .spill
                    .as_mut()
                    .expect("stored image has a backing file");
                file.seek(SeekFrom::Start(*offset))?;
                let mut bytes = vec![0; *len];
                file.read_exact(&mut bytes)?;
                Ok(Some((bytes.into(), *orientation)))
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Originals(Mutex<Cache>);
impl Originals {
    pub fn get(&self, image: &Arc<DecodedImage>) -> io::Result<Option<(Bytes, ImageOrientation)>> {
        self.0.lock().unwrap().load(Arc::as_ptr(image) as usize)
    }

    fn remember(&self, source: &dyn ImagePixelSource, url: &url::Url, fetched: Option<Fetched>) {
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
        let (bytes, shared) = if let Some(fetched) = fetched {
            if &fetched.url != url {
                return;
            }
            (fetched.bytes, fetched.shared)
        } else {
            // Only data URLs reach this branch. Check the complete media
            // type before decoding, without scanning the encoded payload.
            let mime = url
                .path()
                .split([';', ','])
                .next()
                .unwrap_or_default()
                .trim_ascii();
            if !["image/jpeg", "image/png", "image/webp", "image/gif"]
                .iter()
                .any(|expected| mime.eq_ignore_ascii_case(expected))
            {
                return;
            }
            if self.0.lock().unwrap().entries.contains_key(&identity) {
                return;
            }
            let Ok(data) = data_url::DataUrl::process(url.as_str()) else {
                return;
            };
            // The resolver already charged the full data URL to its cache.
            // Decoding its body cannot produce more bytes than that key.
            let Ok((bytes, _)) = data.decode_to_vec() else {
                return;
            };
            (bytes.into(), false)
        };
        let oversized = bytes.len() > image.rgba.len();
        let orientation = original_orientation(&bytes, oversized);
        if !inline && orientation.is_none() {
            return;
        }
        let mut cache = self.0.lock().unwrap();
        let bytes = orientation.map(|orientation| {
            let payload = if oversized && !inline && !shared {
                cache.store(&bytes)
            } else {
                Payload::Shared(bytes)
            };
            (payload, orientation)
        });
        cache.entries.insert(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiled_animation_chunks_are_eligible_only_in_webp() {
        // The original-data filter only inspects chunk framing, not pixels or CRCs.
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\0iCCP\0\0\0\0";
        assert!(original_orientation(png, false).is_some());
        for kind in [b"acTL", b"fcTL", b"ANIM", b"ANMF"] {
            let mut bytes = png.to_vec();
            bytes.extend_from_slice(&[0; 4]);
            bytes.extend_from_slice(kind);
            bytes.extend_from_slice(&[0; 4]);
            assert!(original_orientation(&bytes, false).is_none());
        }
        let webp = b"RIFF\x1c\0\0\0WEBPICCP\0\0\0\0ANIM\0\0\0\0ANMF\0\0\0\0";
        assert!(original_orientation(webp, false).is_some());
    }

    #[test]
    fn stored_originals_survive_out_of_order_replay_and_report_io_errors() -> io::Result<()> {
        let mut cache = Cache::default();
        let insert = |cache: &mut Cache, id, bytes: &[u8]| {
            let payload = cache.store(bytes);
            cache.entries.insert(
                id,
                Original {
                    _identity: Weak::new(),
                    bytes: Some((payload, ImageOrientation::NoTransforms)),
                },
            );
        };
        insert(&mut cache, 1, b"first");
        insert(&mut cache, 2, b"second");
        assert_eq!(cache.load(1)?.unwrap().0.as_ref(), b"first");
        // Appending after a read must not overwrite another image.
        insert(&mut cache, 3, b"third");
        for (id, expected) in [(3, b"third".as_slice()), (2, b"second"), (1, b"first")] {
            assert_eq!(cache.load(id)?.unwrap().0.as_ref(), expected);
        }
        cache.spill.as_mut().unwrap().set_len(5)?;
        assert_eq!(
            cache.load(2).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let file = tempfile::NamedTempFile::new()?;
        cache.spill = Some(std::fs::File::open(file.path())?);
        insert(&mut cache, 4, b"read only");
        assert!(cache.load(4).is_err());
        Ok(())
    }

    #[test]
    fn only_actual_animation_chunks_disqualify_a_tagged_png() {
        // Exercise the chunk scanner; the decoder checks payloads and CRCs.
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(b"\0\0\0\x08iCCPacTLfcTL\0\0\0\0");
        assert_eq!(
            original_orientation(&png, false),
            Some(ImageOrientation::NoTransforms)
        );
        for chunk in [b"acTL", b"fcTL"] {
            let mut animated = png.clone();
            animated.extend_from_slice(&[0; 4]);
            animated.extend_from_slice(chunk);
            animated.extend_from_slice(&[0; 4]);
            assert!(original_orientation(&animated, false).is_none());
        }
        assert!(original_orientation(&png[..png.len() - 1], false).is_none());
        assert!(original_orientation(b"unknown", false).is_none());
    }

    struct Source(Option<Arc<DecodedImage>>);
    impl ImagePixelSource for Source {
        fn decoded_byte_len(&self, _: &url::Url) -> Option<u64> {
            Some(4)
        }
        fn get_decoded(&self, _: &url::Url) -> Option<Arc<DecodedImage>> {
            self.0.clone()
        }
    }

    #[test]
    fn inline_originals_require_a_supported_media_type_and_decodable_url() {
        let source = Source(Some(Arc::new(DecodedImage::new(1, 1, vec![0; 4]))));
        let cache = Originals::default();
        for raw in [
            "data:image/gif",
            "data:image/gif;base64,!",
            "data:image/svg+xml,GIF89a",
            "data:image/gif-other,GIF89a",
        ] {
            cache.remember(&source, &url::Url::parse(raw).unwrap(), None);
            assert!(cache.0.lock().unwrap().entries.is_empty(), "{raw}");
        }
        let url = url::Url::parse("data:IMAGE/GIF;name=icon;base64,R0lGODlh").unwrap();
        cache.remember(&source, &url, None);
        let image = source.0.as_ref().unwrap();
        assert_eq!(cache.get(image).unwrap().unwrap().0.as_ref(), b"GIF89a");
    }

    #[test]
    fn original_capture_requires_matching_url_and_cached_pixels() {
        let url = url::Url::parse("https://example.org/first.gif").unwrap();
        let fetched = || {
            Some(Fetched {
                url: url.clone(),
                // A malformed GIF is retained for Yuba to diagnose on use.
                bytes: Bytes::from_static(b"GIF89a"),
                shared: true,
            })
        };
        let cache = Originals::default();
        let pixels = Arc::new(DecodedImage::new(1, 1, vec![0; 4]));
        let source = Source(Some(pixels.clone()));
        cache.remember(&Source(None), &url, fetched());
        cache.remember(&source, &url.join("other.gif").unwrap(), fetched());
        assert!(cache.0.lock().unwrap().entries.is_empty());
        cache.remember(&source, &url, fetched());
        assert_eq!(cache.get(&pixels).unwrap().unwrap().0.as_ref(), b"GIF89a");
        drop(source);
        assert_eq!(Arc::strong_count(&pixels), 1);
    }
}
