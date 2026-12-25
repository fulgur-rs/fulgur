//! Buffered PDF delivery to files and forward-only sinks.
use std::path::Path;

/// Buffer small PDF writes but honor explicit page flushes. On failure do
/// not let BufWriter retry a failed write in Drop.
///
/// # Errors
/// Returns rendering errors and failures to write or flush the destination.
pub fn buffered_output(
    dst: &mut dyn std::io::Write,
    render: impl FnOnce(&mut dyn std::io::Write) -> fulgur_core::Result<()>,
) -> fulgur_core::Result<()> {
    use std::io::{BufWriter, Write};
    let mut out = BufWriter::with_capacity(64 * 1024, dst);
    let result = render(&mut out).and_then(|()| out.flush().map_err(Into::into));
    let _ = out.into_parts();
    result
}

/// Ordinary overwrites historically follow links and preserve the inode.
/// Stage those bytes privately until rendering succeeds. New files can use
/// the same rename as incremental output, without a second copy.
/// Devices and pipes receive bytes immediately and may retain partial output.
/// An I/O error during the final copy can leave an existing file incomplete.
///
/// # Errors
/// Propagates rendering, temporary storage and destination errors.
pub fn layout_file_output(
    path: &Path,
    render: impl FnOnce(&mut dyn std::io::Write) -> fulgur_core::Result<()>,
) -> fulgur_core::Result<()> {
    use std::io::{Seek, Write};
    // Follow links when identifying a pipe. A dangling link still needs the
    // overwrite path so File::create opens its target after a successful render.
    match path.metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !path.is_symlink() {
                return stream_file_output(path, render);
            }
        }
        Err(error) => return Err(error.into()),
        Ok(meta) if !meta.is_file() => {
            let mut out = std::fs::OpenOptions::new().write(true).open(path)?;
            return buffered_output(&mut out, render);
        }
        Ok(_) => {}
    }
    let mut staged = tempfile::tempfile()?;
    buffered_output(&mut staged, render)?;
    staged.rewind()?;
    let mut dst = std::fs::File::create(path)?;
    std::io::copy(&mut staged, &mut dst)?;
    Ok(dst.flush()?)
}

/// A failed render must neither truncate an existing destination nor publish
/// a prefix. Never put an intermediate PDF through a second rendering pass.
/// Regular files are replaced by rename. Symbolic links are rejected.
/// Devices and pipes receive bytes immediately and may retain partial output.
///
/// # Errors
/// Propagates rendering, temporary storage and destination errors.
pub fn stream_file_output(
    path: &Path,
    render: impl FnOnce(&mut dyn std::io::Write) -> fulgur_core::Result<()>,
) -> fulgur_core::Result<()> {
    use std::io::Write;
    if let Ok(meta) = path.symlink_metadata() {
        if meta.is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "stream output must not replace a symbolic link",
            )
            .into());
        }
        if !meta.is_file() {
            let mut out = std::fs::OpenOptions::new().write(true).open(path)?;
            render(&mut out)?;
            return Ok(out.flush()?);
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    buffered_output(temp.as_file_mut(), render)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
