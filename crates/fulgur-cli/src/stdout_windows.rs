//! Keep parser diagnostics off the binary PDF pipe on Windows.
use std::{
    fs::File,
    io::{self, Write},
    os::windows::io::{BorrowedHandle, RawHandle},
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle},
};

pub(crate) struct StdoutIsolator {
    original: RawHandle,
    output: File,
}

impl StdoutIsolator {
    pub(crate) fn install() -> Option<Self> {
        io::stdout().flush().ok()?;
        // SAFETY: the CLI owns the standard handle table during rendering.
        // GetStdHandle returns borrowed handles, neither of which we close.
        let (original, stderr) = unsafe {
            (
                GetStdHandle(STD_OUTPUT_HANDLE),
                GetStdHandle(STD_ERROR_HANDLE),
            )
        };
        if [original, stderr]
            .iter()
            .any(|&h| h.is_null() || h == INVALID_HANDLE_VALUE)
        {
            return None;
        }
        // SAFETY: the original is valid until the table is changed below.
        // Only the duplicate is owned by File, so Drop can restore the original.
        let output = File::from(
            unsafe { BorrowedHandle::borrow_raw(original) }
                .try_clone_to_owned()
                .ok()?,
        );
        // SAFETY: stderr stays open for the duration of the render.
        if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, stderr) } == 0 {
            return None;
        }
        Some(Self { original, output })
    }
}

impl Write for &StdoutIsolator {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&self.output).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.output).flush()
    }
}

impl Drop for StdoutIsolator {
    fn drop(&mut self) {
        let _ = io::stdout().flush();
        // SAFETY: SetStdHandle did not close the original process handle.
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, self.original);
        }
    }
}
