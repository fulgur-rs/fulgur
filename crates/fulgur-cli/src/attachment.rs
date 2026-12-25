//! Attachment payloads are consumed after page delivery. Bind each request
//! to the file opened at startup and reject size changes while streaming.
use fulgur::{AssociationKind, Attachment};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(clap::Args)]
pub struct Attachments {
    /// Embed a data file in PDF/A-3 or PDF/A-4f. Repeat for multiple files.
    #[arg(long, requires = "pdf_a", value_name = "FILE")]
    pub attach: Vec<PathBuf>,

    /// Maximum combined size of all attachment files in bytes.
    #[arg(long, requires = "attach", value_name = "N")]
    max_attachment_bytes: Option<u64>,
}

impl Attachments {
    pub fn open_all(&self) -> fulgur::Result<Vec<(Attachment<'_>, Payload)>> {
        let mut files = Vec::new();
        let mut remaining = self.max_attachment_bytes;
        let mut names = std::collections::HashSet::new();
        for path in &self.attach {
            let (file, reader) = open(path)?;
            if !names.insert(file.name) {
                return Err(fulgur::Error::Other(format!(
                    "duplicate attachment filename {}",
                    file.name
                )));
            }
            if let Some(left) = &mut remaining {
                *left = left.checked_sub(reader.length).ok_or_else(|| {
                    fulgur::Error::Other("attachments exceed --max-attachment-bytes".into())
                })?;
            }
            files.push((file, reader));
        }
        Ok(files)
    }
}

pub struct Payload {
    reader: io::Take<File>,
    modified: SystemTime,
    length: u64,
}

fn timestamp(time: SystemTime) -> io::Result<String> {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    let date = i64::try_from(nanos.div_euclid(1_000_000_000))
        .ok()
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .ok_or_else(|| io::Error::other("attachment modification time out of range"))?;
    Ok(date.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

fn open(path: &Path) -> fulgur::Result<(Attachment<'_>, Payload)> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| fulgur::Error::Other("expected a UTF-8 attachment filename".into()))?;
    let (reader, meta) = crate::regular_pdf_resource(path, "--attach")?;
    let modified = meta.modified()?;
    let mut file = Attachment::new(name);
    file.description = Some(name);
    file.mime_type = Some("application/octet-stream");
    file.relationship = Some(AssociationKind::Data);
    file.modified = Some(timestamp(modified)?.parse()?);
    Ok((
        file,
        Payload {
            reader: reader.take(meta.len()),
            modified,
            length: meta.len(),
        },
    ))
}

impl Read for Payload {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.reader.read(buf)?;
        if n == 0 {
            let current = self.reader.get_ref().metadata()?;
            if self.reader.limit() != 0
                || current.len() != self.length
                || current.modified()? != self.modified
            {
                return Err(io::Error::other("attachment changed during rendering"));
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamp_rounds_down_across_epoch() {
        use std::time::Duration;
        // Windows SystemTime stores 100 ns ticks. A 1 ns subtraction
        // there leaves the input at the epoch before timestamp sees it.
        let tick = Duration::from_nanos(100);
        let second = Duration::from_secs(1);
        for (time, expected) in [
            (UNIX_EPOCH - second - tick, "1969-12-31T23:59:58Z"),
            (UNIX_EPOCH - second, "1969-12-31T23:59:59Z"),
            (UNIX_EPOCH - tick, "1969-12-31T23:59:59Z"),
            (UNIX_EPOCH, "1970-01-01T00:00:00Z"),
            (UNIX_EPOCH + second - tick, "1970-01-01T00:00:00Z"),
            (UNIX_EPOCH + second, "1970-01-01T00:00:01Z"),
        ] {
            assert_eq!(timestamp(time).unwrap(), expected, "{time:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_attachment_names_before_opening_the_file() {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"invoice-\xff.xml");
        let Err(err) = open(Path::new(name)) else {
            panic!("unexpected file")
        };
        assert!(err.to_string().contains("UTF-8 attachment filename"));
    }

    #[test]
    fn empty_read_does_not_consume_payload_or_check_for_eof() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"data").unwrap();
        let (_, mut payload) = open(file.path()).unwrap();
        assert_eq!(payload.read(&mut []).unwrap(), 0);
        let mut bytes = Vec::new();
        payload.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"data");
    }

    #[cfg(all(unix, target_pointer_width = "64"))]
    #[test]
    fn rejects_attachment_dates_outside_the_calendar_range() {
        let beyond_calendar = chrono::DateTime::<chrono::Utc>::MAX_UTC.timestamp() as u64 + 1;
        let time = UNIX_EPOCH + std::time::Duration::from_secs(beyond_calendar);
        assert!(
            timestamp(time)
                .unwrap_err()
                .to_string()
                .contains("out of range")
        );
    }

    #[test]
    fn growth_is_not_followed() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(4).unwrap();
        let (_, mut payload) = open(file.path()).unwrap();
        file.as_file().set_len(2048).unwrap();
        let mut bytes = Vec::new();
        assert!(payload.read_to_end(&mut bytes).is_err());
        assert_eq!(bytes.len(), 4);
    }

    #[test]
    fn truncated_input_is_an_error() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(8).unwrap();
        let (_, mut payload) = open(file.path()).unwrap();
        file.as_file().set_len(1).unwrap();
        assert!(io::copy(&mut payload, &mut io::sink()).is_err());
    }
}
