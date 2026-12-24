//! Interposed libc entry points.
//!
//! Each one decides whether the path belongs to the packed image and either
//! answers it from [`crate::fs`] or hands the original arguments to the real
//! libc function.
//!
//! Paths are handled as bytes throughout. The previous version went through
//! `CStr::to_str()`, which validates UTF-8 on every intercepted call and panics
//! on a filename that is not valid UTF-8 -- a Latin-1 name inside a gem is
//! enough, since nothing validates encoding when the image is built.

use std::borrow::Cow;
use std::ffi::CString;

use crate::{context, dirs, fs, util};

fn fail(errno: i32) -> i32 {
    errno::set_errno(errno::Errno(errno));
    -1
}

fn enoent() -> i32 {
    fail(libc::ENOENT)
}

#[unsafe(no_mangle)]
pub extern "C" fn mmap_from_fs(
    addr: *mut libc::c_void,
    length: libc::size_t,
    prot: libc::c_int,
    flags: libc::c_int,
    fd: libc::c_int,
    offset: libc::off_t,
) -> *mut libc::c_void {
    if fd == -1 || !util::is_fd_exists_in_kompo(fd) {
        return unsafe { kompo_wrap::MMAP_HANDLE(addr, length, prot, flags, fd, offset) };
    }

    let mm = unsafe {
        kompo_wrap::MMAP_HANDLE(
            addr,
            length,
            libc::PROT_READ | libc::PROT_WRITE, // write by read_from_fs()
            libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
            -1,
            offset,
        )
    };

    if mm == libc::MAP_FAILED {
        return mm;
    }

    if read_from_fs(fd, mm, length) >= 0 {
        mm
    } else {
        errno::set_errno(errno::Errno(libc::EBADF));
        libc::MAP_FAILED
    }
}

fn open_resolved(path: &[u8], oflag: libc::c_int) -> i32 {
    let fs = fs();
    let Some(node) = fs.lookup(path) else {
        return enoent();
    };

    if oflag & libc::O_DIRECTORY == libc::O_DIRECTORY && !fs.is_dir(node) {
        errno::set_errno(errno::Errno(libc::ENOTDIR));
        return -1;
    }

    fs.open_node(node).unwrap_or_else(enoent)
}

#[unsafe(no_mangle)]
pub extern "C" fn open_from_fs(
    path: *const libc::c_char,
    oflag: libc::c_int,
    mode: libc::mode_t,
) -> i32 {
    let raw = unsafe { util::path_bytes(path) };

    match util::kompo_path(raw) {
        Some(resolved) => open_resolved(&resolved, oflag),
        None => unsafe { kompo_wrap::OPEN_HANDLE(path, oflag, mode as libc::c_uint) },
    }
}

/// # Safety
/// `pathname` must be a valid pointer to a null-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn openat_from_fs(
    dirfd: libc::c_int,
    pathname: *const libc::c_char,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> libc::c_int {
    if kompo_wrap::creates_file(flags) {
        return unsafe { kompo_wrap::OPENAT_HANDLE(dirfd, pathname, flags, mode as libc::c_uint) };
    }

    let raw = unsafe { util::path_bytes(pathname) };

    match util::kompo_path_at(dirfd, raw) {
        Some(resolved) => open_resolved(&resolved, flags),
        None => unsafe { kompo_wrap::OPENAT_HANDLE(dirfd, pathname, flags, mode as libc::c_uint) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn close_from_fs(fd: i32) -> i32 {
    if util::is_fd_exists_in_kompo(fd) {
        fs().close(fd);
    }

    unsafe { kompo_wrap::CLOSE_HANDLE(fd) } // the inner fd is a real one, so close it
}

fn stat_resolved(path: &[u8], stat: *mut libc::stat) -> i32 {
    if stat.is_null() {
        errno::set_errno(errno::Errno(libc::EFAULT));
        return -1;
    }

    match fs().stat(path, unsafe { &mut *stat }) {
        Some(_) => 0,
        None => enoent(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn stat_from_fs(path: *const libc::c_char, stat: *mut libc::stat) -> i32 {
    let raw = unsafe { util::path_bytes(path) };

    match util::kompo_path(raw) {
        Some(resolved) => stat_resolved(&resolved, stat),
        None => unsafe { kompo_wrap::STAT_HANDLE(path, stat) },
    }
}

/// The image holds no symlinks, so this is `stat`.
#[unsafe(no_mangle)]
pub extern "C" fn lstat_from_fs(path: *const libc::c_char, stat: *mut libc::stat) -> i32 {
    let raw = unsafe { util::path_bytes(path) };

    match util::kompo_path(raw) {
        Some(resolved) => stat_resolved(&resolved, stat),
        None => unsafe { kompo_wrap::LSTAT_HANDLE(path, stat) },
    }
}

/// # Safety
/// `pathname` must be a valid pointer to a null-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fstatat_from_fs(
    dirfd: libc::c_int,
    pathname: *const libc::c_char,
    buf: *mut libc::stat,
    flags: libc::c_int,
) -> i32 {
    let raw = unsafe { util::path_bytes(pathname) };

    match util::kompo_path_at(dirfd, raw) {
        Some(resolved) => stat_resolved(&resolved, buf),
        None => unsafe { kompo_wrap::FSTATAT_HANDLE(dirfd, pathname, buf, flags) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn fstat_from_fs(fd: i32, stat: *mut libc::stat) -> i32 {
    if !util::is_fd_exists_in_kompo(fd) {
        return unsafe { kompo_wrap::FSTAT_HANDLE(fd, stat) };
    }

    if stat.is_null() {
        errno::set_errno(errno::Errno(libc::EFAULT));
        return -1;
    }

    match fs().fstat(fd, unsafe { &mut *stat }) {
        Some(_) => 0,
        None => enoent(),
    }
}

/// # Safety
/// `pathname` must be null or point to a null-terminated C string, and `buf` be null
/// or point to a `struct statx`.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn statx_from_fs(
    dirfd: libc::c_int,
    pathname: *const libc::c_char,
    flags: libc::c_int,
    mask: libc::c_uint,
    buf: *mut libc::statx,
) -> libc::c_int {
    let real = || unsafe { kompo_wrap::STATX_HANDLE(dirfd, pathname, flags, mask, buf) };
    if pathname.is_null() || buf.is_null() {
        // Rust's standard library asks this way whether the kernel has statx(2).
        return real();
    }

    let raw = unsafe { util::path_bytes(pathname) };
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };

    let found = if raw.is_empty() && util::is_fd_exists_in_kompo(dirfd) {
        fs().fstat(dirfd, &mut stat)
    } else if let Some(resolved) = util::kompo_path_at(dirfd, raw) {
        fs().stat(&resolved, &mut stat)
    } else {
        return real();
    };

    if found.is_none() {
        return enoent();
    }

    let mut statx: libc::statx = unsafe { std::mem::zeroed() };
    // The times are all zero, and the one of birth is as good as the others.
    statx.stx_mask = libc::STATX_BASIC_STATS | libc::STATX_BTIME;
    statx.stx_blksize = stat.st_blksize as _;
    statx.stx_nlink = stat.st_nlink as _;
    statx.stx_uid = stat.st_uid;
    statx.stx_gid = stat.st_gid;
    statx.stx_mode = stat.st_mode as _;
    statx.stx_ino = stat.st_ino as _;
    statx.stx_size = stat.st_size as _;
    statx.stx_blocks = stat.st_blocks as _;
    statx.stx_dev_major = libc::major(stat.st_dev);
    statx.stx_dev_minor = libc::minor(stat.st_dev);
    unsafe { buf.write(statx) };

    0
}

fn access_resolved(path: &[u8], mode: libc::c_int) -> libc::c_int {
    let Some(node) = fs().lookup(path) else {
        return enoent();
    };

    if mode & libc::W_OK != 0 {
        return fail(libc::EROFS);
    }
    if mode & libc::X_OK != 0 && !fs().is_dir(node) {
        return fail(libc::EACCES);
    }

    0
}

#[unsafe(no_mangle)]
pub extern "C" fn access_from_fs(path: *const libc::c_char, mode: libc::c_int) -> libc::c_int {
    match util::kompo_path(unsafe { util::path_bytes(path) }) {
        Some(resolved) => access_resolved(&resolved, mode),
        None => unsafe { kompo_wrap::ACCESS_HANDLE(path, mode) },
    }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub extern "C" fn eaccess_from_fs(path: *const libc::c_char, mode: libc::c_int) -> libc::c_int {
    match util::kompo_path(unsafe { util::path_bytes(path) }) {
        Some(resolved) => access_resolved(&resolved, mode),
        None => unsafe { kompo_wrap::EACCESS_HANDLE(path, mode) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn read_from_fs(fd: i32, buf: *mut libc::c_void, count: libc::size_t) -> isize {
    if !util::is_fd_exists_in_kompo(fd) {
        return unsafe { kompo_wrap::READ_HANDLE(fd, buf, count) };
    }

    let buf = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, count) };

    match fs().read(fd, buf) {
        Some(read_bytes) => read_bytes,
        None => enoent() as isize,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pread_from_fs(
    fd: libc::c_int,
    buf: *mut libc::c_void,
    count: libc::size_t,
    offset: libc::off_t,
) -> libc::ssize_t {
    if !util::is_fd_exists_in_kompo(fd) {
        return unsafe { kompo_wrap::PREAD_HANDLE(fd, buf, count, offset) };
    }

    let Ok(offset) = u64::try_from(offset) else {
        return fail(libc::EINVAL) as _;
    };
    let buf = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, count) };

    fs().read_at(fd, buf, offset)
        .unwrap_or_else(|| fail(libc::EISDIR) as _)
}

/// Tell the image that `copy` now is what `fd` is.
fn note_copy(fd: libc::c_int, copy: libc::c_int) -> libc::c_int {
    // In a child between `vfork` and `exec` only its own fds have changed.
    if copy >= 0 && copy != fd && !context::is_vfork_child() {
        fs().copy_fd(fd, copy);
    }

    copy
}

#[unsafe(no_mangle)]
pub extern "C" fn dup_from_fs(fd: libc::c_int) -> libc::c_int {
    note_copy(fd, unsafe { kompo_wrap::DUP_HANDLE(fd) })
}

#[unsafe(no_mangle)]
pub extern "C" fn dup2_from_fs(fd: libc::c_int, copy: libc::c_int) -> libc::c_int {
    note_copy(fd, unsafe { kompo_wrap::DUP2_HANDLE(fd, copy) })
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub extern "C" fn dup3_from_fs(
    fd: libc::c_int,
    copy: libc::c_int,
    flags: libc::c_int,
) -> libc::c_int {
    note_copy(fd, unsafe { kompo_wrap::DUP3_HANDLE(fd, copy, flags) })
}

#[unsafe(no_mangle)]
pub extern "C" fn fcntl_from_fs(
    fd: libc::c_int,
    cmd: libc::c_int,
    arg: *mut libc::c_void,
) -> libc::c_int {
    let result = unsafe { kompo_wrap::FCNTL_HANDLE(fd, cmd, arg) };

    match cmd {
        libc::F_DUPFD | libc::F_DUPFD_CLOEXEC => note_copy(fd, result),
        _ => result,
    }
}

/// For libraries written in C: a `FILE *` reads from inside libc, where no hook
/// of ours is called, so it gets the bytes themselves.
fn fopen_resolved(path: &[u8], mode: &[u8]) -> *mut libc::FILE {
    let Some(node) = fs().lookup(path) else {
        enoent();
        return std::ptr::null_mut();
    };
    if mode.first() != Some(&b'r') || mode.contains(&b'+') {
        fail(libc::EROFS);
        return std::ptr::null_mut();
    }
    let Some(data) = fs().data(node) else {
        fail(libc::EISDIR);
        return std::ptr::null_mut();
    };

    if data.is_empty() {
        // `fmemopen` refuses to open nothing on some platforms.
        return unsafe { kompo_wrap::FOPEN_HANDLE(c"/dev/null".as_ptr(), c"r".as_ptr()) };
    }

    unsafe { libc::fmemopen(data.as_ptr() as *mut _, data.len(), c"r".as_ptr()) }
}

/// # Safety
/// `path` and `mode` must be valid pointers to null-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen_from_fs(
    path: *const libc::c_char,
    mode: *const libc::c_char,
) -> *mut libc::FILE {
    match util::kompo_path(unsafe { util::path_bytes(path) }) {
        Some(resolved) => fopen_resolved(&resolved, unsafe { util::path_bytes(mode) }),
        None => unsafe { kompo_wrap::FOPEN_HANDLE(path, mode) },
    }
}

/// # Safety
/// As for [`fopen_from_fs`].
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen64_from_fs(
    path: *const libc::c_char,
    mode: *const libc::c_char,
) -> *mut libc::FILE {
    match util::kompo_path(unsafe { util::path_bytes(path) }) {
        Some(resolved) => fopen_resolved(&resolved, unsafe { util::path_bytes(mode) }),
        None => unsafe { kompo_wrap::FOPEN64_HANDLE(path, mode) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn lseek_from_fs(
    fd: libc::c_int,
    offset: libc::off_t,
    whence: libc::c_int,
) -> libc::off_t {
    if !util::is_fd_exists_in_kompo(fd) {
        return unsafe { kompo_wrap::LSEEK_HANDLE(fd, offset, whence) };
    }

    fs().seek(fd, offset, whence).unwrap_or_else(|| {
        errno::set_errno(errno::Errno(libc::EINVAL));
        -1
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn getcwd_from_fs(buf: *mut libc::c_char, count: libc::size_t) -> *mut libc::c_char {
    let Some(working_dir) = context::with_image(|dir| dir.path()).flatten() else {
        return unsafe { kompo_wrap::GETCWD_HANDLE(buf, count) };
    };

    let working_dir = CString::new(working_dir).expect("working directory contains a null byte");

    if buf.is_null() {
        // The caller frees this, matching getcwd(NULL, 0).
        return working_dir.into_raw();
    }

    let bytes = working_dir.as_bytes_with_nul();
    if bytes.len() > count {
        errno::set_errno(errno::Errno(libc::ERANGE));
        return std::ptr::null_mut();
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const libc::c_char, buf, bytes.len())
    };

    buf
}

#[unsafe(no_mangle)]
pub extern "C" fn chdir_from_fs(path: *const libc::c_char) -> libc::c_int {
    let raw = unsafe { util::path_bytes(path) };
    let chdir = || unsafe { kompo_wrap::CHDIR_HANDLE(path) };

    let resolved = util::kompo_path(raw);

    if context::is_vfork_child() {
        // The program it is about to run cannot start inside the image.
        return match resolved {
            Some(_) => enoent(),
            None => chdir(),
        };
    }

    let Some(resolved) = resolved else {
        return context::with_image(|dir| dir.leave(chdir)).unwrap_or_else(chdir);
    };

    if !fs().is_dir_exists_from_path(&resolved) {
        return enoent();
    }

    context::with_image(|dir| dir.enter(resolved.into_owned()));

    1 // preserved from the previous implementation; chdir(2) returns 0
}

#[unsafe(no_mangle)]
pub extern "C" fn fdopendir_from_fs(fd: i32) -> *mut libc::DIR {
    if !util::is_fd_exists_in_kompo(fd) {
        return unsafe { kompo_wrap::FDOPENDIR_HANDLE(fd) };
    }

    fs().fdopendir(fd)
        .map_or(std::ptr::null_mut(), dirs::hand_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn readdir_from_fs(dir: *mut libc::DIR) -> *mut libc::dirent {
    // The entry points into the handle and is only rewritten by the next
    // readdir -- the same contract as readdir(3).
    match dirs::get(dir) {
        Some(handle) => fs().readdir(handle).unwrap_or(std::ptr::null_mut()),
        None => unsafe { kompo_wrap::READDIR_HANDLE(dir) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn closedir_from_fs(dir: *mut libc::DIR) -> i32 {
    let Some(handle) = dirs::take_back(dir) else {
        return unsafe { kompo_wrap::CLOSEDIR_HANDLE(dir) };
    };
    fs().closedir(&handle);

    unsafe { kompo_wrap::CLOSE_HANDLE(handle.fd) }
}

#[unsafe(no_mangle)]
pub extern "C" fn opendir_from_fs(path: *const libc::c_char) -> *mut libc::DIR {
    let raw = unsafe { util::path_bytes(path) };

    let Some(resolved) = util::kompo_path(raw) else {
        return unsafe { kompo_wrap::OPENDIR_HANDLE(path) };
    };

    fs().opendir(&resolved)
        .map_or(std::ptr::null_mut(), dirs::hand_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn rewinddir_from_fs(dir: *mut libc::DIR) {
    match dirs::get(dir) {
        Some(handle) => fs().rewinddir(handle),
        None => unsafe { kompo_wrap::REWINDDIR_HANDLE(dir) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn telldir_from_fs(dir: *mut libc::DIR) -> libc::c_long {
    match dirs::get(dir) {
        Some(handle) => fs().telldir(handle).into(),
        None => unsafe { kompo_wrap::TELLDIR_HANDLE(dir) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn seekdir_from_fs(dir: *mut libc::DIR, place: libc::c_long) {
    match dirs::get(dir) {
        Some(handle) => fs().seekdir(handle, place as u32),
        None => unsafe { kompo_wrap::SEEKDIR_HANDLE(dir, place) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dirfd_from_fs(dir: *mut libc::DIR) -> libc::c_int {
    match dirs::get(dir) {
        Some(handle) => handle.fd,
        None => unsafe { kompo_wrap::DIRFD_HANDLE(dir) },
    }
}

/// # Safety
/// `path` must be a valid pointer to a null-terminated C string, and
/// `resolved_path` either null or a buffer of at least `PATH_MAX` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn realpath_from_fs(
    path: *const libc::c_char,
    resolved_path: *mut libc::c_char,
) -> *mut libc::c_char {
    let raw = unsafe { util::path_bytes(path) };

    let Some(resolved) = util::kompo_path(raw) else {
        return unsafe { kompo_wrap::REALPATH_HANDLE(path, resolved_path) };
    };

    // realpath(3) promises a canonical path. A relative argument was already
    // normalised against the working directory on the way in; an absolute one
    // reaches us spelled however the caller wrote it.
    let canonical = match resolved {
        Cow::Owned(path) => path,
        Cow::Borrowed(path) => util::join_normalized(b"/", path),
    };
    let canonical = CString::new(canonical).expect("path contains a null byte");

    if resolved_path.is_null() {
        // The caller frees this, matching realpath(path, NULL).
        return canonical.into_raw();
    }

    let bytes = canonical.as_bytes_with_nul();
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr() as *const libc::c_char,
            resolved_path,
            bytes.len(),
        );
    }

    resolved_path
}

/// `mkdir` on a directory that is already in the image succeeds; everything
/// else inside the image fails, since the image is read only.
#[unsafe(no_mangle)]
pub extern "C" fn mkdir_from_fs(path: *const libc::c_char, mode: libc::mode_t) -> libc::c_int {
    let raw = unsafe { util::path_bytes(path) };

    let Some(resolved) = util::kompo_path(raw) else {
        return unsafe { kompo_wrap::MKDIR_HANDLE(path, mode) };
    };

    if fs().lookup(&resolved).is_some() {
        return 0;
    }

    enoent()
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn getattrlist_from_fs(
    path: *const libc::c_char,
    attr_list: *mut libc::c_void,
    attr_buf: *mut libc::c_void,
    attr_buf_size: libc::size_t,
    options: u32,
) -> libc::c_int {
    let raw = unsafe { util::path_bytes(path) };

    let Some(resolved) = util::kompo_path(raw) else {
        return unsafe {
            kompo_wrap::GETATTRLIST_HANDLE(path, attr_list, attr_buf, attr_buf_size, options)
        };
    };

    let ret = fs().getattrlist(
        &resolved,
        unsafe { &*(attr_list as *const libc::attrlist) },
        attr_buf,
        attr_buf_size,
    );

    match ret {
        Some(r) => r,
        None => enoent(),
    }
}
