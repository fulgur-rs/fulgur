#![cfg(not(target_arch = "wasm32"))]

use fulgur_core::Error;
use fulgur_pdf::output::{buffered_output, layout_file_output, stream_file_output};
use std::io::{self, ErrorKind, Write};

#[test]
fn failed_page_flush_never_retries_a_partial_write_on_drop() {
    #[derive(Default)]
    struct Pipe(Vec<u8>, usize);

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.1 += 1;
            if self.1 == 2 {
                return Err(ErrorKind::BrokenPipe.into());
            }
            let n = bytes.len().min(2);
            self.0.extend_from_slice(&bytes[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut pipe = Pipe::default();
    let result = buffered_output(&mut pipe, |out| {
        out.write_all(b"page")?;
        out.flush()?;
        panic!("a failed page must stop rendering");
    });
    assert!(matches!(result, Err(Error::Io(e)) if e.kind() == ErrorKind::BrokenPipe));
    assert_eq!(pipe.0, b"pa");
    assert_eq!(pipe.1, 2);
}

#[cfg(unix)]
#[test]
fn stream_rejects_existing_and_dangling_links_before_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("output");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    for exists in [false, true] {
        if exists {
            std::fs::write(&target, b"original").unwrap();
        }
        let result = stream_file_output(&link, |_| panic!("unexpected render"));
        assert!(matches!(result, Err(Error::Io(e)) if e.kind() == ErrorKind::InvalidInput));
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        assert_eq!(target.exists(), exists);
    }
    assert_eq!(std::fs::read(target).unwrap(), b"original");
}

#[cfg(unix)]
#[test]
fn layout_propagates_metadata_errors_before_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"original").unwrap();
    let result = layout_file_output(&file.join("child"), |_| panic!("unexpected render"));
    assert!(matches!(result, Err(Error::Io(e)) if e.kind() == ErrorKind::NotADirectory));
    assert_eq!(std::fs::read(file).unwrap(), b"original");
}

#[cfg(target_os = "linux")]
#[test]
fn stream_delivers_to_devices_directly_and_propagates_write_errors() {
    use std::path::Path;
    stream_file_output(Path::new("/dev/null"), |out| {
        out.write_all(b"page")?;
        Ok(())
    })
    .unwrap();
    let result = stream_file_output(Path::new("/dev/full"), |out| {
        out.write_all(b"page")?;
        panic!("the device must report a full disk immediately");
    });
    assert!(matches!(result, Err(Error::Io(e)) if e.kind() == ErrorKind::StorageFull));
}
