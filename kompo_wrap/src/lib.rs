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
#[cfg(target_os = "macos")]
syscall_hook!(getattrlist, (path: *const libc::c_char, attr_list: *mut libc::c_void, attr_buf: *mut libc::c_void, attr_buf_size: libc::size_t, options: u32) -> libc::c_int);
