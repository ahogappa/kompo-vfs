//! The `DIR *` we have handed out.
//!
//! One of libc's points to something we know nothing about, so asking the memory
//! behind a pointer whose it is does not work: with an unlucky listing it looks
//! like ours, and the real directory reads as empty and is freed by the wrong
//! owner.

use std::collections::BTreeSet;
use std::sync::RwLock;

use kompo_tree::FsDir;

static HANDED_OUT: RwLock<BTreeSet<usize>> = RwLock::new(BTreeSet::new());

pub fn hand_out(dir: FsDir) -> *mut libc::DIR {
    let dir = Box::into_raw(Box::new(dir)) as *mut libc::DIR;
    HANDED_OUT.write().unwrap().insert(dir as usize);

    dir
}

/// The directory behind `dir` if it is one of ours. It stays the caller's until
/// `closedir`, and only one thread at a time may use it, as with `readdir(3)`.
pub fn get<'a>(dir: *mut libc::DIR) -> Option<&'a mut FsDir> {
    let is_ours = HANDED_OUT.read().unwrap().contains(&(dir as usize));

    is_ours.then(|| unsafe { &mut *(dir as *mut FsDir) })
}

pub fn take_back(dir: *mut libc::DIR) -> Option<Box<FsDir>> {
    // Forgotten before it is freed, as libc may get the same address next.
    let was_ours = HANDED_OUT.write().unwrap().remove(&(dir as usize));

    was_ours.then(|| unsafe { Box::from_raw(dir as *mut FsDir) })
}
