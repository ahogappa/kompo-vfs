mod context;
mod dirs;
mod glue;
mod loading;
mod ruby;
pub mod util;
mod working_dir;

use working_dir::WorkingDir;

/// The packed filesystem, built the first time a call needs it.
///
/// Held directly rather than behind an `Arc`, since `OnceLock` already hands
/// out a `&'static`; the previous `Arc::clone` per intercepted call was an
/// atomic refcount bump for nothing.
static FS: std::sync::OnceLock<kompo_tree::Fs<'static>> = std::sync::OnceLock::new();

pub fn fs() -> &'static kompo_tree::Fs<'static> {
    FS.get_or_init(initialize_fs)
}

/// Where relative paths start for as long as the image is visible everywhere.
static WORKING_DIR: WorkingDir = WorkingDir::of_process();

/// Where they start inside one: the directory of the embedded entrypoint.
static APP_DIR: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

fn app_dir() -> Vec<u8> {
    APP_DIR
        .get()
        .map_or(util::working_dir_prefix(), Vec::as_slice)
        .to_vec()
}

unsafe extern "C" {
    // File data symbols (used when compression is disabled)
    static FILES: libc::c_char;
    static FILES_SIZES: libc::c_ulonglong;
    static FILES_SIZE: libc::c_int;
    static PATHS: libc::c_char;
    static PATHS_SIZE: libc::c_int;
    static WD: libc::c_char;

    // Compression support symbols (linked at build time, may appear unused to rustc)
    #[allow(dead_code)]
    static COMPRESSION_ENABLED: libc::c_int;
    #[allow(dead_code)]
    static COMPRESSED_FILES: libc::c_char;
    #[allow(dead_code)]
    static COMPRESSED_FILES_SIZE: libc::c_int;
    #[allow(dead_code)]
    static COMPRESSED_SIZES: libc::c_ulonglong;
    #[allow(dead_code)]
    static mut FILES_BUFFER: libc::c_char;
    #[allow(dead_code)]
    static FILES_BUFFER_SIZE: libc::c_int;
    #[allow(dead_code)]
    static ORIGINAL_SIZES: libc::c_ulonglong;

    // zlib uncompress function (linked via Ruby's zlib)
    #[allow(dead_code)]
    fn uncompress(
        dest: *mut u8,
        dest_len: *mut libc::c_ulong,
        source: *const u8,
        source_len: libc::c_ulong,
    ) -> libc::c_int;
}

/// Decompress all files from COMPRESSED_FILES into FILES_BUFFER using zlib
#[allow(dead_code)]
fn decompress_all_files() {
    let compressed_ptr = std::ptr::addr_of!(COMPRESSED_FILES) as *const libc::c_char as *const u8;
    let buffer_ptr = std::ptr::addr_of_mut!(FILES_BUFFER) as *mut libc::c_char as *mut u8;
    let mut dest_len = unsafe { FILES_BUFFER_SIZE as libc::c_ulong };

    let result = unsafe {
        uncompress(
            buffer_ptr,
            &mut dest_len,
            compressed_ptr,
            COMPRESSED_FILES_SIZE as libc::c_ulong,
        )
    };

    if result != 0 {
        // Z_OK = 0
        panic!("zlib uncompress failed with error code: {}", result);
    }
}

/// Index the blobs the linker placed in the binary.
///
/// Nothing is copied or re-encoded here: the index borrows `PATHS` and `FILES`
/// where they already sit, so this is the whole of the startup cost.
pub fn initialize_fs() -> kompo_tree::Fs<'static> {
    let compression_enabled = unsafe { COMPRESSION_ENABLED } != 0;

    if compression_enabled {
        decompress_all_files();
    }

    let paths =
        unsafe { std::slice::from_raw_parts(&raw const PATHS as *const u8, PATHS_SIZE as _) };

    let files = if compression_enabled {
        unsafe {
            std::slice::from_raw_parts(&raw const FILES_BUFFER as *const u8, FILES_BUFFER_SIZE as _)
        }
    } else {
        unsafe { std::slice::from_raw_parts(&raw const FILES as *const u8, FILES_SIZE as _) }
    };

    // FILES_SIZES holds cumulative offsets, so it has one more entry than
    // there are paths.
    let count = kompo_tree::path_count(paths);
    let file_offsets = unsafe {
        std::slice::from_raw_parts(
            if compression_enabled {
                &raw const ORIGINAL_SIZES
            } else {
                &raw const FILES_SIZES
            },
            count + 1,
        )
    };

    let fs = kompo_tree::Fs::new(paths, files, file_offsets);

    // The generator canonicalises every path. If that ever stops being true,
    // lookups stay correct but give up their fast miss, so catch it here --
    // this is the only place a real image enters the index.
    debug_assert!(
        fs.paths_are_canonical(),
        "generator emitted a non-canonical path"
    );

    fs
}

/// # Safety
/// This function must be called from Ruby's initialization context.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn Init_kompo_fs() {
    unsafe { context::init() };
}

/// # Safety
/// `entrypoint_path` must be a valid pointer to a null-terminated C string, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kompo_fs_set_entrypoint_dir(entrypoint_path: *const libc::c_char) {
    if entrypoint_path.is_null() {
        return;
    }

    let path = unsafe { util::path_bytes(entrypoint_path) };

    // The generator emits this canonical, so the parent is everything before
    // the last separator.
    let Some(end) = util::parent_end(path) else {
        return;
    };

    WORKING_DIR.enter(path[..end].to_vec());
    let _ = APP_DIR.set(path[..end].to_vec());
}

/// From here on, only a `Kompo.context` block sees the image, and what `require`
/// and its relatives load. Everything else is left to the real filesystem, even a
/// path below the packed directory.
///
/// To be called between `ruby_options` and `ruby_run_node`. Until then Ruby loads
/// its own files and what `-r` names: `bundler/setup` looks for the Gemfile from the
/// current directory, and must not find the one of whoever runs the binary.
///
/// Where Ruby is too old for the block this does nothing, as there would be no way
/// left to read an embedded file.
///
/// # Safety
/// Ruby must be initialized, and still have only its main thread.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn kompo_fs_hide_outside_context() {
    if context::is_supported() {
        unsafe { loading::load_inside_a_block() };
        context::need_a_block();
    }
}

#[cfg(test)]
mod tests {
    extern crate kompo_fs_test_data;

    use super::*;
    use serial_test::serial;
    use std::ffi::CStr;
    use std::ffi::CString;

    #[test]
    fn test_initialize_fs() {
        let fs = initialize_fs();
        // Verify we can access files from the test data
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
        let result = fs.stat(b"/test/hello.txt", &mut stat_buf);
        assert!(result.is_some());
        assert_eq!(stat_buf.st_size, 13); // "Hello, World!" is 13 bytes
    }

    #[test]
    fn test_stat_from_fs_existing_file() {
        let path = CString::new("/test/hello.txt").unwrap();
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };

        let result = glue::stat_from_fs(path.as_ptr(), &mut stat_buf);
        assert_eq!(result, 0);
        assert_eq!(stat_buf.st_size, 13);
    }

    #[test]
    fn test_stat_from_fs_nonexistent_file() {
        let path = CString::new("/test/nonexistent.txt").unwrap();
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };

        let result = glue::stat_from_fs(path.as_ptr(), &mut stat_buf);
        assert_eq!(result, -1);
        assert_eq!(errno::errno().0, libc::ENOENT);
    }

    #[test]
    fn test_stat_from_fs_null_stat() {
        let path = CString::new("/test/hello.txt").unwrap();

        let result = glue::stat_from_fs(path.as_ptr(), std::ptr::null_mut());
        assert_eq!(result, -1);
        assert_eq!(errno::errno().0, libc::EFAULT);
    }

    #[test]
    fn test_lstat_from_fs_existing_file() {
        let path = CString::new("/test/world.txt").unwrap();
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };

        let result = glue::lstat_from_fs(path.as_ptr(), &mut stat_buf);
        assert_eq!(result, 0);
        assert_eq!(stat_buf.st_size, 12); // "Test Content" is 12 bytes
    }

    #[test]
    fn test_lstat_from_fs_null_stat() {
        let path = CString::new("/test/hello.txt").unwrap();

        let result = glue::lstat_from_fs(path.as_ptr(), std::ptr::null_mut());
        assert_eq!(result, -1);
        assert_eq!(errno::errno().0, libc::EFAULT);
    }

    #[test]
    fn test_open_and_close_from_fs() {
        let path = CString::new("/test/hello.txt").unwrap();

        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert!(fd >= 0, "open should return non-negative fd");

        let result = glue::close_from_fs(fd);
        // close returns 0 on success (for real fd) or may vary for virtual fd
        assert!(result == 0 || result == -1);
    }

    /// Through `open` and `read` themselves rather than their `_from_fs`
    /// halves, since that is the way in for Ruby and for the standard library.
    #[test]
    fn the_libc_symbols_reach_the_image() {
        let mut buf = [0u8; 20];
        unsafe {
            let fd = libc::open(c"/test/hello.txt".as_ptr(), libc::O_RDONLY);
            assert!(fd >= 0);
            assert_eq!(libc::read(fd, buf.as_mut_ptr() as *mut _, buf.len()), 13);
            libc::close(fd);
        }
        assert_eq!(&buf[..13], b"Hello, World!");
    }

    #[test]
    fn a_copy_of_an_fd_shares_its_position() {
        let mut byte = 0u8;
        let mut read = |fd| {
            let n = unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
            (n == 1).then_some(byte)
        };
        unsafe {
            let fd = libc::open(c"/test/hello.txt".as_ptr(), libc::O_RDONLY);
            let copies = [
                libc::dup(fd),
                libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 100),
                libc::dup2(fd, libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY)),
            ];
            assert!(copies[1] >= 100);
            assert_eq!(read(fd), Some(b'H'));
            assert_eq!(copies.map(&mut read), b"ell".map(Some));

            libc::close(fd);
            assert_eq!(read(copies[0]), Some(b'o'));

            // What was a copy is a real file from here on, and has to read as one.
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
            assert_eq!(libc::dup2(null, copies[0]), copies[0]);
            assert_eq!(read(copies[0]), None);

            for fd in [null].iter().chain(&copies) {
                libc::close(*fd);
            }
        }
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn the_fortified_calls_reach_the_image() {
        unsafe extern "C" {
            fn __open_2(path: *const libc::c_char, flags: libc::c_int) -> libc::c_int;
            fn __read_chk(fd: i32, buf: *mut u8, count: usize, size: usize) -> isize;
            fn __pread_chk(fd: i32, buf: *mut u8, count: usize, at: i64, size: usize) -> isize;
        }

        let mut buf = [0u8; 20];
        unsafe {
            let fd = __open_2(c"/test/hello.txt".as_ptr(), libc::O_RDONLY);
            assert!(fd >= 0);
            assert_eq!(__pread_chk(fd, buf.as_mut_ptr(), 5, 7, 20), 5);
            assert_eq!(&buf[..5], b"World");
            assert_eq!(__read_chk(fd, buf.as_mut_ptr(), 20, 20), 13);
            libc::close(fd);
        }
        assert_eq!(&buf[..13], b"Hello, World!");
    }

    #[test]
    fn a_c_stream_reads_the_image() {
        let mut buf = [0u8; 20];
        unsafe {
            let file = libc::fopen(c"/test/hello.txt".as_ptr(), c"rb".as_ptr());
            assert!(!file.is_null());
            assert_eq!(libc::fread(buf.as_mut_ptr().cast(), 1, 20, file), 13);
            libc::fclose(file);

            assert!(libc::fopen(c"/test/hello.txt".as_ptr(), c"w".as_ptr()).is_null());
            assert_eq!(errno::errno().0, libc::EROFS);
            assert!(libc::fopen(c"/test/none".as_ptr(), c"r".as_ptr()).is_null());
            assert_eq!(errno::errno().0, libc::ENOENT);
        }
        assert_eq!(&buf[..13], b"Hello, World!");
    }

    #[test]
    fn access_answers_for_a_read_only_image() {
        let access = |path: &CStr, mode| match unsafe { libc::access(path.as_ptr(), mode) } {
            0 => 0,
            _ => errno::errno().0,
        };

        assert_eq!(access(c"/test/hello.txt", libc::R_OK), 0);
        assert_eq!(access(c"/test/hello.txt", libc::W_OK), libc::EROFS);
        assert_eq!(access(c"/test/hello.txt", libc::X_OK), libc::EACCES);
        assert_eq!(access(c"/test", libc::R_OK | libc::X_OK), 0);
        assert_eq!(access(c"/test/none", libc::F_OK), libc::ENOENT);
    }
    /// `mode` is a variadic argument, so it is lost whenever either side of the
    /// hook disagrees with C about where those are passed.
    #[test]
    fn creating_a_real_file_keeps_its_mode() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        const FLAGS: libc::c_int = libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY;

        for (name, mode) in [("open", 0o600), ("openat", 0o400)] {
            let path = std::env::temp_dir().join(format!("kompo-{name}-{}", std::process::id()));
            let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
            let fd = unsafe {
                match name {
                    "open" => libc::open(c_path.as_ptr(), FLAGS, mode),
                    _ => libc::openat(libc::AT_FDCWD, c_path.as_ptr(), FLAGS, mode),
                }
            };
            assert!(fd >= 0, "{name}: {}", std::io::Error::last_os_error());
            unsafe { libc::close(fd) };

            let created = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
            std::fs::remove_file(&path).unwrap();
            assert_eq!(created, mode as u32, "{name}");
        }
    }

    #[test]
    fn test_open_nonexistent_file() {
        let path = CString::new("/test/nonexistent.txt").unwrap();

        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert_eq!(fd, -1);
        assert_eq!(errno::errno().0, libc::ENOENT);
    }

    #[test]
    fn test_open_directory_with_o_directory_flag() {
        let path = CString::new("/test").unwrap();

        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY, 0);
        assert!(fd >= 0, "open with O_DIRECTORY on directory should succeed");

        glue::close_from_fs(fd);
    }

    #[test]
    fn test_open_file_with_o_directory_flag() {
        let path = CString::new("/test/hello.txt").unwrap();

        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY, 0);
        assert_eq!(fd, -1, "open with O_DIRECTORY on file should fail");
        assert_eq!(errno::errno().0, libc::ENOTDIR);
    }

    #[test]
    fn test_open_nonexistent_with_o_directory_flag() {
        let path = CString::new("/test/nonexistent").unwrap();

        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY, 0);
        assert_eq!(
            fd, -1,
            "open with O_DIRECTORY on nonexistent path should fail"
        );
        assert_eq!(errno::errno().0, libc::ENOENT);
    }

    #[test]
    fn test_fstat_from_fs() {
        let path = CString::new("/test/hello.txt").unwrap();
        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert!(fd >= 0);

        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
        let result = glue::fstat_from_fs(fd, &mut stat_buf);
        assert_eq!(result, 0);
        assert_eq!(stat_buf.st_size, 13);

        glue::close_from_fs(fd);
    }

    #[test]
    fn test_fstat_from_fs_null_stat() {
        let path = CString::new("/test/hello.txt").unwrap();
        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert!(fd >= 0);

        let result = glue::fstat_from_fs(fd, std::ptr::null_mut());
        assert_eq!(result, -1);
        assert_eq!(errno::errno().0, libc::EFAULT);

        glue::close_from_fs(fd);
    }

    #[test]
    fn test_read_from_fs() {
        let path = CString::new("/test/hello.txt").unwrap();
        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert!(fd >= 0);

        let mut buf = vec![0u8; 20];
        let bytes_read = glue::read_from_fs(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len());

        assert_eq!(bytes_read, 13);
        assert_eq!(&buf[..13], b"Hello, World!");

        glue::close_from_fs(fd);
    }

    #[test]
    fn test_read_from_fs_partial() {
        let path = CString::new("/test/hello.txt").unwrap();
        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert!(fd >= 0);

        // Read only 5 bytes
        let mut buf = vec![0u8; 5];
        let bytes_read = glue::read_from_fs(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len());

        assert_eq!(bytes_read, 5);
        assert_eq!(&buf[..5], b"Hello");

        glue::close_from_fs(fd);
    }

    #[test]
    fn test_read_world_txt() {
        let path = CString::new("/test/world.txt").unwrap();
        let fd = glue::open_from_fs(path.as_ptr(), libc::O_RDONLY, 0);
        assert!(fd >= 0);

        let mut buf = vec![0u8; 20];
        let bytes_read = glue::read_from_fs(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len());

        assert_eq!(bytes_read, 12);
        assert_eq!(&buf[..12], b"Test Content");

        glue::close_from_fs(fd);
    }

    #[test]
    fn test_opendir_and_closedir() {
        let path = CString::new("/test").unwrap();
        let dir = glue::opendir_from_fs(path.as_ptr());

        assert!(!dir.is_null(), "opendir should return non-null DIR pointer");

        let result = glue::closedir_from_fs(dir);
        // closedir may return error because underlying fd is from dup
        assert!(result == 0 || result == -1);
    }

    /// Whose a `DIR *` is cannot be read from the memory behind it, which for one
    /// of libc's includes the listing of the directory.
    #[test]
    fn a_directory_we_did_not_hand_out_is_not_ours() {
        let fd = glue::open_from_fs(c"/test".as_ptr(), libc::O_RDONLY, 0);
        let mut lookalike = fs().fdopendir(fd).unwrap();
        let dir = (&raw mut lookalike) as *mut libc::DIR;

        assert!(dirs::get(dir).is_none());
        assert!(dirs::take_back(dir).is_none());
        glue::close_from_fs(fd);
    }

    #[test]
    fn test_opendir_nonexistent() {
        let path = CString::new("/nonexistent").unwrap();
        let dir = glue::opendir_from_fs(path.as_ptr());

        assert!(
            dir.is_null(),
            "opendir on nonexistent path should return null"
        );
    }

    #[test]
    fn test_readdir_from_fs() {
        let path = CString::new("/test").unwrap();
        let dir = glue::opendir_from_fs(path.as_ptr());
        assert!(!dir.is_null());

        let mut entries = Vec::new();
        loop {
            let entry = glue::readdir_from_fs(dir);
            if entry.is_null() {
                break;
            }
            let name = unsafe {
                CStr::from_ptr((*entry).d_name.as_ptr())
                    .to_string_lossy()
                    .to_string()
            };
            entries.push(name);
        }

        // Should contain hello.txt and world.txt (and possibly . and ..)
        assert!(
            entries.iter().any(|e| e == "hello.txt"),
            "Should contain hello.txt, got: {:?}",
            entries
        );
        assert!(
            entries.iter().any(|e| e == "world.txt"),
            "Should contain world.txt, got: {:?}",
            entries
        );

        glue::closedir_from_fs(dir);
    }

    #[test]
    fn test_stat_directory() {
        let path = CString::new("/test").unwrap();
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };

        let result = glue::stat_from_fs(path.as_ptr(), &mut stat_buf);
        assert_eq!(result, 0);
        // Directory should have S_IFDIR flag
        assert!(
            stat_buf.st_mode & libc::S_IFDIR != 0,
            "Should be a directory"
        );
    }

    /// The reason paths are handled as bytes. Nothing validates encoding when
    /// the image is built, so a gem shipping a Latin-1 filename reaches us as
    /// invalid UTF-8; this used to panic inside `to_str().unwrap()`.
    #[test]
    fn non_utf8_path_does_not_panic() {
        let path = CString::new(b"/test/caf\xE9.rb".to_vec()).unwrap();
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };

        let result = glue::stat_from_fs(path.as_ptr(), &mut stat_buf);
        assert_eq!(result, -1);
        assert_eq!(errno::errno().0, libc::ENOENT);
    }

    #[test]
    #[serial]
    fn relative_paths_resolve_against_the_working_dir() {
        let entrypoint = CString::new("/test/main.rb").unwrap();
        unsafe { kompo_fs_set_entrypoint_dir(entrypoint.as_ptr()) };

        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
        let relative = CString::new("hello.txt").unwrap();
        assert_eq!(glue::stat_from_fs(relative.as_ptr(), &mut stat_buf), 0);
        assert_eq!(stat_buf.st_size, 13);

        // `.` and `..` are resolved against the working directory too.
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
        let winding = CString::new("./sub/../hello.txt").unwrap();
        assert_eq!(glue::stat_from_fs(winding.as_ptr(), &mut stat_buf), 0);
        assert_eq!(stat_buf.st_size, 13);

        WORKING_DIR.use_process_dir();
    }

    #[test]
    #[serial]
    fn the_image_is_visible_only_inside_a_context() {
        WORKING_DIR.use_process_dir();
        let size_of = |path: &CStr| {
            let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
            match glue::stat_from_fs(path.as_ptr(), &mut stat_buf) {
                0 => Some(stat_buf.st_size),
                _ => None,
            }
        };

        context::tests::with_block_needed(|| {
            for path in [c"hello.txt", c"/test/hello.txt"] {
                assert_eq!(size_of(path), None, "{path:?}");
                assert_eq!(
                    context::tests::inside(b"/test", || size_of(path)),
                    Some(13),
                    "{path:?}"
                );
                assert_eq!(size_of(path), None, "{path:?}");
            }

            // Never packed, so there is nothing to choose between.
            context::tests::inside(b"/test", || assert!(size_of(c"/dev/null").is_some()));
        });
    }

    /// Whoever opened it has chosen already.
    #[test]
    #[serial]
    fn a_file_opened_inside_stays_readable_outside() {
        context::tests::with_block_needed(|| {
            let fd = context::tests::inside(b"/test", || {
                glue::open_from_fs(c"hello.txt".as_ptr(), libc::O_RDONLY, 0)
            });
            assert!(fd >= 0);

            let mut buf = [0u8; 20];
            assert_eq!(glue::read_from_fs(fd, buf.as_mut_ptr() as *mut _, 20), 13);
            glue::close_from_fs(fd);
        });
    }

    /// The process has one directory, so what a context does to it would be felt
    /// by the threads outside.
    #[test]
    #[serial]
    fn a_context_gives_the_process_its_directory_back() {
        WORKING_DIR.use_process_dir();
        let before = std::env::current_dir().unwrap();
        let elsewhere = std::env::temp_dir().canonicalize().unwrap();
        let elsewhere = CString::new(elsewhere.to_str().unwrap()).unwrap();

        context::tests::inside(b"/test", || {
            assert_eq!(std::env::current_dir().unwrap().to_str(), Some("/test"));

            assert_eq!(glue::chdir_from_fs(elsewhere.as_ptr()), 0);
            assert_eq!(
                std::env::current_dir().unwrap().to_str(),
                elsewhere.to_str().ok()
            );

            assert!(glue::chdir_from_fs(c"/test".as_ptr()) >= 0);
            context::with_image(|dir| assert_eq!(dir.path().unwrap(), b"/test"));

            glue::chdir_from_fs(elsewhere.as_ptr());
        });

        assert_eq!(std::env::current_dir().unwrap(), before);
    }

    #[test]
    #[serial]
    fn getcwd_fills_the_buffer_it_is_given() {
        let mut buf = [1 as libc::c_char; 6];

        context::tests::inside(b"/test", || {
            let filled = glue::getcwd_from_fs(buf.as_mut_ptr(), buf.len());
            assert_eq!(unsafe { CStr::from_ptr(filled) }, c"/test");

            assert!(glue::getcwd_from_fs(buf.as_mut_ptr(), 5).is_null());
            assert_eq!(errno::errno().0, libc::ERANGE);
        });
    }

    #[test]
    #[serial]
    fn chdir_to_nowhere_in_the_image_says_why() {
        assert_eq!(glue::chdir_from_fs(c"/test/nowhere".as_ptr()), -1);
        assert_eq!(errno::errno().0, libc::ENOENT);
    }

    /// The working directory is matched as a byte prefix, so a sibling whose
    /// name merely extends it must not be captured.
    #[test]
    fn a_sibling_of_the_working_dir_is_not_ours() {
        let path = CString::new("/testing/hello.txt").unwrap();
        let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };

        // Not in the image, and not the VFS's to answer -- it falls through to
        // the real filesystem, where it does not exist either.
        assert_eq!(glue::stat_from_fs(path.as_ptr(), &mut stat_buf), -1);
        assert!(!util::is_under_kompo_working_dir(b"/testing/hello.txt"));
        assert!(util::is_under_kompo_working_dir(b"/test/hello.txt"));
        assert!(util::is_under_kompo_working_dir(b"/test"));
    }

    /// `realpath(3)` promises a canonical path, so an oddly spelled argument
    /// must not come back unchanged.
    #[test]
    #[serial]
    fn realpath_canonicalises() {
        WORKING_DIR.use_process_dir();

        let path = CString::new("/test/./hello.txt").unwrap();
        let resolved = unsafe { glue::realpath_from_fs(path.as_ptr(), std::ptr::null_mut()) };
        assert!(!resolved.is_null());
        assert_eq!(
            unsafe { CStr::from_ptr(resolved) }.to_bytes(),
            b"/test/hello.txt"
        );

        unsafe { drop(CString::from_raw(resolved as *mut libc::c_char)) };
    }

    #[test]
    #[serial]
    fn test_kompo_fs_set_entrypoint_dir_with_valid_path() {
        let path = CString::new("/app/bin/main.rb").unwrap();

        // Clear WORKING_DIR before test
        WORKING_DIR.use_process_dir();

        unsafe {
            kompo_fs_set_entrypoint_dir(path.as_ptr());
        }

        // Verify WORKING_DIR is set to the parent directory
        let working_dir = WORKING_DIR.path();
        WORKING_DIR.use_process_dir();
        assert!(working_dir.is_some());
        let dir_path = working_dir.unwrap();
        assert_eq!(dir_path, b"/app/bin");
    }

    #[test]
    #[serial]
    fn test_kompo_fs_set_entrypoint_dir_with_null() {
        // Clear WORKING_DIR before test
        WORKING_DIR.use_process_dir();

        // Should not panic when passing null
        unsafe {
            kompo_fs_set_entrypoint_dir(std::ptr::null());
        }

        // Verify WORKING_DIR is still None
        let working_dir = WORKING_DIR.path();
        WORKING_DIR.use_process_dir();
        assert!(working_dir.is_none());
    }

    #[test]
    #[serial]
    fn test_kompo_fs_set_entrypoint_dir_with_root_path() {
        let path = CString::new("/main.rb").unwrap();

        // Clear WORKING_DIR before test
        WORKING_DIR.use_process_dir();

        unsafe {
            kompo_fs_set_entrypoint_dir(path.as_ptr());
        }

        // Verify WORKING_DIR is set to root
        let working_dir = WORKING_DIR.path();
        WORKING_DIR.use_process_dir();
        assert!(working_dir.is_some());
        let dir_path = working_dir.unwrap();
        assert_eq!(dir_path, b"/");
    }
}
