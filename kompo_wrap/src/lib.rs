//! Definitions of the libc functions the packed binary overrides.
//!
//! The standard library calls these symbols too, so each definition has to have
//! exactly the type C gives it: rustc rejects a mismatch it knows about, and one
//! it does not know about is undefined behaviour. The `const _` in each macro
//! compares ours with the `libc` crate's, so a mismatch fails the build here
//! whether or not rustc checks that symbol yet.

use paste::paste;

/// Macro to define a syscall hook with HANDLE, extern declaration, and wrapper function.
///
/// Usage:
/// - With return type: `syscall_hook!(close, (fd: libc::c_int) -> libc::c_int);`
/// - Without return type: `syscall_hook!(rewinddir, (dirp: *mut libc::DIR));`
macro_rules! syscall_hook {
    ($syscall:ident, ($($param:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        paste! {
            pub static [<$syscall:upper _HANDLE>]: std::sync::LazyLock<
                unsafe extern "C" fn($($ty),*) $(-> $ret)?,
            > = std::sync::LazyLock::new(|| unsafe {
                let handle = libc::dlsym(libc::RTLD_NEXT, concat!(stringify!($syscall), "\0").as_ptr() as _);
                std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn($($ty),*) $(-> $ret)?>(handle)
            });

            const _: unsafe extern "C" fn($($ty),*) $(-> $ret)? = libc::$syscall;

            unsafe extern "C" {
                fn [<$syscall _from_fs>]($($param: $ty),*) $(-> $ret)?;
            }

            #[unsafe(no_mangle)]
            unsafe extern "C" fn $syscall($($param: $ty),*) $(-> $ret)? {
                unsafe { [<$syscall _from_fs>]($($param),*) }
            }
        }
    };
}

/// Like `syscall_hook!`, for `open` and `openat`, whose `mode` is a variadic
/// argument that is only there when the flags ask for a file to be created.
///
/// On Apple's arm64 a variadic argument is passed on the stack and a named one
/// in a register, so defining these with a named `mode` reads the wrong value.
macro_rules! open_hook {
    ($syscall:ident, ($($param:ident: $ty:ty),*), flags: $flags:ident) => {
        paste! {
            pub static [<$syscall:upper _HANDLE>]: std::sync::LazyLock<
                unsafe extern "C" fn($($ty),*, ...) -> libc::c_int,
            > = std::sync::LazyLock::new(|| unsafe {
                let handle = libc::dlsym(libc::RTLD_NEXT, concat!(stringify!($syscall), "\0").as_ptr() as _);
                std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn($($ty),*, ...) -> libc::c_int>(handle)
            });

            const _: unsafe extern "C" fn($($ty),*, ...) -> libc::c_int = libc::$syscall;

            unsafe extern "C" {
                fn [<$syscall _from_fs>]($($param: $ty),*, mode: libc::mode_t) -> libc::c_int;
            }

            #[cfg(has_c_variadic)]
            #[unsafe(no_mangle)]
            unsafe extern "C" fn $syscall($($param: $ty),*, mut args: ...) -> libc::c_int {
                let mode = if creates_file($flags) {
                    // C promotes a `mode_t` narrower than `int` when it is
                    // passed as a variadic argument.
                    unsafe { args.next_arg::<libc::c_uint>() as libc::mode_t }
                } else {
                    0
                };

                unsafe { [<$syscall _from_fs>]($($param),*, mode) }
            }

            // The closest an older compiler can get. `mode` still arrives where
            // it should on Linux, which passes both kinds of argument alike.
            #[cfg(not(has_c_variadic))]
            #[unsafe(no_mangle)]
            unsafe extern "C" fn $syscall($($param: $ty),*, mode: libc::mode_t) -> libc::c_int {
                unsafe { [<$syscall _from_fs>]($($param),*, mode) }
            }
        }
    };
}

/// Do these `open(2)` flags create a file, and so come with a `mode`?
pub fn creates_file(flags: libc::c_int) -> bool {
    #[cfg(target_os = "linux")]
    if flags & libc::O_TMPFILE == libc::O_TMPFILE {
        return true;
    }

    flags & libc::O_CREAT == libc::O_CREAT
}

// =============================================================================
// Syscall hooks using the macros
// =============================================================================

open_hook!(open, (path: *const libc::c_char, oflag: libc::c_int), flags: oflag);
open_hook!(openat, (dirfd: libc::c_int, pathname: *const libc::c_char, flags: libc::c_int), flags: flags);
syscall_hook!(mmap, (addr: *mut libc::c_void, length: libc::size_t, prot: libc::c_int, flags: libc::c_int, fd: libc::c_int, offset: libc::off_t) -> *mut libc::c_void);
syscall_hook!(read, (fd: libc::c_int, buf: *mut libc::c_void, count: libc::size_t) -> libc::ssize_t);
syscall_hook!(lseek, (fd: libc::c_int, offset: libc::off_t, whence: libc::c_int) -> libc::off_t);
syscall_hook!(stat, (path: *const libc::c_char, buf: *mut libc::stat) -> libc::c_int);
syscall_hook!(fstat, (fildes: libc::c_int, buf: *mut libc::stat) -> libc::c_int);
syscall_hook!(fstatat, (dirfd: libc::c_int, pathname: *const libc::c_char, buf: *mut libc::stat, flags: libc::c_int) -> libc::c_int);
syscall_hook!(lstat, (path: *const libc::c_char, buf: *mut libc::stat) -> libc::c_int);
syscall_hook!(close, (fd: libc::c_int) -> libc::c_int);
syscall_hook!(getcwd, (buf: *mut libc::c_char, length: libc::size_t) -> *mut libc::c_char);
syscall_hook!(opendir, (dirname: *const libc::c_char) -> *mut libc::DIR);
syscall_hook!(fdopendir, (fd: libc::c_int) -> *mut libc::DIR);
syscall_hook!(readdir, (dirp: *mut libc::DIR) -> *mut libc::dirent);
syscall_hook!(rewinddir, (dirp: *mut libc::DIR));
syscall_hook!(mkdir, (path: *const libc::c_char, mode: libc::mode_t) -> libc::c_int);
syscall_hook!(closedir, (dirp: *mut libc::DIR) -> libc::c_int);
syscall_hook!(chdir, (path: *const libc::c_char) -> libc::c_int);
syscall_hook!(realpath, (path: *const libc::c_char, resolved_path: *mut libc::c_char) -> *mut libc::c_char);
syscall_hook!(access, (path: *const libc::c_char, mode: libc::c_int) -> libc::c_int);
syscall_hook!(pread, (fd: libc::c_int, buf: *mut libc::c_void, count: libc::size_t, offset: libc::off_t) -> libc::ssize_t);
syscall_hook!(dup, (fd: libc::c_int) -> libc::c_int);
syscall_hook!(dup2, (fd: libc::c_int, copy: libc::c_int) -> libc::c_int);
syscall_hook!(dirfd, (dirp: *mut libc::DIR) -> libc::c_int);
syscall_hook!(telldir, (dirp: *mut libc::DIR) -> libc::c_long);
syscall_hook!(seekdir, (dirp: *mut libc::DIR, place: libc::c_long));
syscall_hook!(fopen, (path: *const libc::c_char, mode: *const libc::c_char) -> *mut libc::FILE);
#[cfg(target_os = "linux")]
syscall_hook!(fopen64, (path: *const libc::c_char, mode: *const libc::c_char) -> *mut libc::FILE);
#[cfg(target_os = "linux")]
syscall_hook!(eaccess, (path: *const libc::c_char, mode: libc::c_int) -> libc::c_int);
#[cfg(target_os = "linux")]
syscall_hook!(dup3, (fd: libc::c_int, copy: libc::c_int, flags: libc::c_int) -> libc::c_int);
#[cfg(target_os = "linux")]
syscall_hook!(statx, (dirfd: libc::c_int, pathname: *const libc::c_char, flags: libc::c_int, mask: libc::c_uint, buf: *mut libc::statx) -> libc::c_int);
#[cfg(target_os = "macos")]
syscall_hook!(getattrlist, (path: *const libc::c_char, attr_list: *mut libc::c_void, attr_buf: *mut libc::c_void, attr_buf_size: libc::size_t, options: u32) -> libc::c_int);

// `fcntl` is variadic like `open`, but its last argument is an `int`, a pointer or
// missing, depending on the command. libc reads a pointer whichever it is, and so
// does this.

pub static FCNTL_HANDLE: std::sync::LazyLock<
    unsafe extern "C" fn(libc::c_int, libc::c_int, ...) -> libc::c_int,
> = std::sync::LazyLock::new(|| unsafe {
    let handle = libc::dlsym(libc::RTLD_NEXT, c"fcntl".as_ptr());
    std::mem::transmute::<
        *mut libc::c_void,
        unsafe extern "C" fn(libc::c_int, libc::c_int, ...) -> libc::c_int,
    >(handle)
});

const _: unsafe extern "C" fn(libc::c_int, libc::c_int, ...) -> libc::c_int = libc::fcntl;

#[cfg(any(has_c_variadic, not(target_os = "macos")))]
unsafe extern "C" {
    fn fcntl_from_fs(fd: libc::c_int, cmd: libc::c_int, arg: *mut libc::c_void) -> libc::c_int;
}

#[cfg(has_c_variadic)]
#[unsafe(no_mangle)]
unsafe extern "C" fn fcntl(fd: libc::c_int, cmd: libc::c_int, mut args: ...) -> libc::c_int {
    unsafe { fcntl_from_fs(fd, cmd, args.next_arg::<*mut libc::c_void>()) }
}

// Left out on macOS, where the argument would be read from the wrong place. A copy
// of an embedded file reads as empty there.
#[cfg(all(not(has_c_variadic), not(target_os = "macos")))]
#[unsafe(no_mangle)]
unsafe extern "C" fn fcntl(
    fd: libc::c_int,
    cmd: libc::c_int,
    arg: *mut libc::c_void,
) -> libc::c_int {
    unsafe { fcntl_from_fs(fd, cmd, arg) }
}

/// What glibc's headers turn some of these calls into with `_FORTIFY_SOURCE`, which
/// Ruby is built with. Whether a call is turned depends on the compiler and the
/// Ruby, so one that was missed shows as a file that is not there.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod fortified {
    use libc::{c_char, c_int, c_void, off_t, size_t, ssize_t};

    unsafe extern "C" {
        fn __chk_fail() -> !;

        fn open_from_fs(path: *const c_char, flags: c_int, mode: libc::mode_t) -> c_int;
        fn openat_from_fs(
            dirfd: c_int,
            path: *const c_char,
            flags: c_int,
            mode: libc::mode_t,
        ) -> c_int;
        fn read_from_fs(fd: c_int, buf: *mut c_void, count: size_t) -> ssize_t;
        fn pread_from_fs(fd: c_int, buf: *mut c_void, count: size_t, offset: off_t) -> ssize_t;
        fn getcwd_from_fs(buf: *mut c_char, count: size_t) -> *mut c_char;
        fn realpath_from_fs(path: *const c_char, resolved: *mut c_char) -> *mut c_char;
    }

    fn check(fits: bool) {
        if !fits {
            unsafe { __chk_fail() }
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn __open_2(path: *const c_char, flags: c_int) -> c_int {
        check(!super::creates_file(flags));
        unsafe { open_from_fs(path, flags, 0) }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn __openat_2(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int {
        check(!super::creates_file(flags));
        unsafe { openat_from_fs(dirfd, path, flags, 0) }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn __read_chk(
        fd: c_int,
        buf: *mut c_void,
        count: size_t,
        size: size_t,
    ) -> ssize_t {
        check(count <= size);
        unsafe { read_from_fs(fd, buf, count) }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn __pread_chk(
        fd: c_int,
        buf: *mut c_void,
        count: size_t,
        offset: off_t,
        size: size_t,
    ) -> ssize_t {
        check(count <= size);
        unsafe { pread_from_fs(fd, buf, count, offset) }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn __getcwd_chk(
        buf: *mut c_char,
        count: size_t,
        size: size_t,
    ) -> *mut c_char {
        check(count <= size);
        unsafe { getcwd_from_fs(buf, count) }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn __realpath_chk(
        path: *const c_char,
        resolved: *mut c_char,
        size: size_t,
    ) -> *mut c_char {
        check(size >= libc::PATH_MAX as size_t);
        unsafe { realpath_from_fs(path, resolved) }
    }
}
