//! Attachment payloads are consumed after page delivery. Bind each request
//! to the file opened at startup and reject size changes while streaming.
use fulgur::raikiri::{AssociationKind, Attachment};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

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

pub fn open(path: &Path) -> fulgur::Result<(Attachment<'_>, Payload)> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| fulgur::Error::Other("expected a UTF-8 attachment filename".into()))?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let reader = options.open(path)?;
    let meta = reader.metadata()?;
    if !meta.is_file() || meta.len() > i32::MAX as u64 {
        return Err(fulgur::Error::Other(format!(
            "--attach expects a regular file of at most {} bytes: {}",
            i32::MAX,
            path.display()
        )));
    }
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
    fn timestamp_rounds_down_before_epoch() {
        assert_eq!(
            timestamp(UNIX_EPOCH - std::time::Duration::from_nanos(1)).unwrap(),
            "1969-12-31T23:59:59Z"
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
