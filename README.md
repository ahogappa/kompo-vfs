# kompo-vfs

A virtual filesystem library written in Rust for the [kompo](https://github.com/ahogappa/kompo) gem. This library enables Ruby scripts and their dependencies to be packed into a single binary by providing a virtual filesystem layer that intercepts system calls.

## Overview

kompo-vfs consists of three main components:

| Crate | Description |
|-------|-------------|
| `kompo_fs` | Core virtual filesystem: the interposed libc entry points and the Ruby bindings |
| `kompo_tree` | Path index and file table over the embedded data |
| `kompo_wrap` | System call wrapper that intercepts and redirects filesystem operations |

`kompo_storage` is the previous trie-based index. Nothing links it any more; it is kept so `cargo bench -p kompo_tree` can measure the two side by side on the same image.

`kompo_tree` replaced it because path lookup through the trie cost more than the real filesystem it stands in for. It indexes whole paths in one hash and gives each directory a contiguous range of entries, so `readdir` neither searches nor allocates. Paths are handled as bytes end to end, which also means a filename that is not valid UTF-8 is looked up rather than panicked on.

### How It Works

kompo-vfs hooks into system calls (`open`, `read`, `stat`, `opendir`, etc.) to transparently redirect file operations. When the packed binary runs:

1. The virtual filesystem is initialized with embedded file data
2. System calls are intercepted and checked against the virtual filesystem
3. If the image is visible to the caller and the path belongs to it, the operation is handled internally
4. Otherwise, the call falls through to the real filesystem

### What Sees the Image

Embedded files are visible inside a `Kompo.context` block. Everything else sees the real filesystem only, whatever the path looks like:

```ruby
File.read("input.csv")                                         # where the binary was started
Kompo.context { File.read("config.yml") }                      # embedded, next to the entrypoint
Kompo.context { File.read(File.join(__dir__, "config.yml")) }  # the same file
```

Inside the block:

- A relative path and an absolute path below the packed directory mean the embedded file, or nothing if there is none. Any other absolute path, like `/dev/null` or `/opt/plugins/foo.rb`, was never packed and is the real one.
- `Dir.pwd` and `Dir.chdir` follow the block, and `Dir.chdir` does not move the threads outside. The exception is changing to a real directory: the process has only one, so everybody moves until the block ends or changes back.
- Threads and fibers made there are inside too, for as long as they live. Those that already existed are not affected, and neither is a Ractor made inside.
- The image is read only. Creating a file by a relative path fails.
- A child process never sees the image, and starts in the real current directory. An embedded file given to one as its input reads as empty.

A file that was opened inside can be read anywhere.

#### Loading

`require`, `require_relative`, `load` and `autoload` run inside a block of their own, or no program could load its own files. That covers everything that runs while the file loads: what it requires in turn, and what its top level reads. A thread it starts stays inside.

It does not cover a method that is called later. That sees what its caller sees, so a library that reads its own data on demand needs a block around the call.

The entrypoint itself runs outside.

#### Limits

- A fiber scheduler that hands file operations to a pool of threads (`blocking_operation_wait`) runs them outside the block, unless the pool was made inside.
- An error message does not quote the line it is about when it is raised outside, as `error_highlight` cannot read the file.
- C code that loads a file with `rb_require` when it is called, rather than while it is itself loaded, has to be called inside a block. Ruby's own cases, `String#unicode_normalize` and subclassing `Set`, are taken care of.

This needs Ruby 3.3 or later, and a `main.c` that calls `kompo_fs_hide_outside_context`. Without them the image is visible everywhere, as before.

## Installation

### Homebrew (Recommended)

```sh
$ brew tap ahogappa/kompo-vfs https://github.com/ahogappa/kompo-vfs.git
$ brew install ahogappa/kompo-vfs/kompo-vfs
```

### Building from Source

Prerequisites:
- [Rust](https://rustup.rs/) (stable)

```sh
$ git clone https://github.com/ahogappa/kompo-vfs.git
$ cd kompo-vfs
$ cargo build --release
```

The built static libraries will be at:
- `target/release/libkompo_fs.a`
- `target/release/libkompo_wrap.a`

## Usage

This library is designed to be used with the [kompo](https://github.com/ahogappa/kompo) gem. See the kompo documentation for details on packing Ruby applications into single binaries.

## Supported Platforms

| Platform | Status |
|----------|--------|
| macOS (ARM) | ✅ Supported |
| macOS (x64) | ❓ Untested |
| Linux (x64) | ✅ Supported |
| Linux (ARM) | ❓ Untested |
| Windows | 🚧 Not yet supported |

## Development

### Running Tests

```sh
$ cargo test -p kompo_storage -p kompo_fs -p kompo_tree
```

Threads, fibers and child processes only behave like themselves in a real Ruby. This links an image into the `ruby` on your `PATH`, which has to be built with `--enable-shared`:

```sh
$ cargo build --release
$ tests/ruby/run.sh
```

### Project Structure

```
kompo-vfs/
├── kompo_fs/           # Core VFS implementation
│   └── src/
│       ├── lib.rs      # Startup, Ruby bindings
│       ├── context.rs  # Kompo.context, and who is inside
│       ├── dirs.rs     # The DIR handles given out
│       ├── glue.rs     # Interposed libc entry points
│       ├── loading.rs  # require and its relatives, run inside a block
│       ├── ruby.rs     # Ruby C API declarations
│       ├── util.rs     # Path resolution
│       └── working_dir.rs # Where relative paths start
├── kompo_tree/         # Path index and file table
│   ├── src/
│   │   ├── lib.rs      # Fs API: open, read, stat, readdir
│   │   └── tree.rs     # Node arena and path resolution
│   └── benches/
│       └── tree_bench.rs # A/B against kompo_storage
├── kompo_storage/      # Previous trie index, kept for the benchmark
│   └── src/
│       └── lib.rs      # File/directory data management
├── kompo_wrap/         # System call wrappers
│   └── src/
│       └── lib.rs      # Intercepts open, read, stat, etc.
├── tests/ruby/         # Checks that need a real Ruby
└── Formula/            # Homebrew formula
```

## Contributing

Bug reports and pull requests are welcome on GitHub at https://github.com/ahogappa/kompo-vfs.

## License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

## Related Projects

- [kompo](https://github.com/ahogappa/kompo) - Ruby gem that uses kompo-vfs to pack Ruby applications into single binaries
