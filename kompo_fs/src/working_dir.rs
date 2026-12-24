//! The directory that relative paths start from.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Mutex, RwLock};

use crate::util;

/// Either a directory inside the image or the directory of the process.
pub struct WorkingDir {
    /// Absolute path inside the image, or `None` for the process's directory.
    in_image: RwLock<Option<Vec<u8>>>,

    /// Where the process was before we moved it, for a `WorkingDir` that has to
    /// put it back. The process has a single directory, so leaving the image
    /// moves everyone, also those who were never in it.
    process_was_in: Option<Mutex<Option<OwnedFd>>>,
}

impl WorkingDir {
    /// For the whole process, which goes where it is told and stays there.
    pub const fn of_process() -> Self {
        Self {
            in_image: RwLock::new(None),
            process_was_in: None,
        }
    }

    /// For a part of the program that starts at `path` inside the image and must
    /// not move the rest of it.
    pub fn starting_at(path: Vec<u8>) -> Self {
        Self {
            in_image: RwLock::new(Some(path)),
            process_was_in: Some(Mutex::new(None)),
        }
    }

    /// The directory, while it is inside the image.
    pub fn path(&self) -> Option<Vec<u8>> {
        self.in_image.read().unwrap().clone()
    }

    /// What a relative path means inside the image, while we are there.
    pub fn resolve(&self, relative: &[u8]) -> Option<Vec<u8>> {
        let in_image = self.in_image.read().ok()?;

        Some(util::join_normalized(in_image.as_deref()?, relative))
    }

    /// Move to `path` inside the image.
    pub fn enter(&self, path: Vec<u8>) {
        self.put_process_back();
        *self.in_image.write().unwrap() = Some(path);
    }

    /// Move to wherever `chdir` takes the process, unless it fails.
    pub fn leave(&self, chdir: impl FnOnce() -> libc::c_int) -> libc::c_int {
        let was_in = match &self.process_was_in {
            Some(_) if self.path().is_some() => open_process_dir(),
            _ => None,
        };

        let ret = chdir();
        if ret == 0 {
            *self.in_image.write().unwrap() = None;
            if let (Some(slot), Some(dir)) = (&self.process_was_in, was_in) {
                *slot.lock().unwrap() = Some(dir);
            }
        }

        ret
    }

    /// Undo what `leave` did to the rest of the process.
    pub fn put_process_back(&self) {
        let Some(slot) = &self.process_was_in else {
            return;
        };

        if let Some(dir) = slot.lock().unwrap().take() {
            unsafe { libc::fchdir(dir.as_raw_fd()) };
        }
    }

    /// Continue in the process's directory, without moving it.
    #[cfg(test)]
    pub fn use_process_dir(&self) {
        *self.in_image.write().unwrap() = None;
    }
}

fn open_process_dir() -> Option<OwnedFd> {
    const FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;

    // Not `open`, which is ours and would answer from the image.
    let fd = unsafe { kompo_wrap::OPEN_HANDLE(c".".as_ptr(), FLAGS) };

    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}
