#!/bin/sh
# Runs image/main.rb from an image linked into a real Ruby, which is the only way
# to see threads, fibers and `require`. Uses the `ruby` on PATH.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
lib=${KOMPO_VFS_LIB:-$here/../../target/release}
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
config() { ruby -rrbconfig -e 'puts ARGV.map { |k| RbConfig.expand(+"$(#{k})") }.join(" ")' -- "$@"; }

# A real directory is where the image is said to be, so that a path that misses the
# image is seen to reach something else.
wd=$tmp/image
ruby "$here/pack.rb" "$here/image" "$wd" "$tmp/fs.c"

for start in hidden visible; do
  flags=
  [ "$start" = hidden ] || flags=-DKEEP_VISIBLE
  # shellcheck disable=SC2046
  cc -O1 -rdynamic -DWD_PATH="\"$wd\"" $flags \
    -I"$(config rubyhdrdir)" -I"$(config rubyarchhdrdir)" \
    "$here/main.c" "$tmp/fs.c" -L"$lib" -lkompo_wrap \
    $(config LIBRUBYARG_SHARED) -lkompo_fs -lz -lpthread -ldl -lm \
    -o "$tmp/$start"
done

for dir in "$tmp/cwd" "$wd"; do
  mkdir -p "$dir/sub"
  printf real > "$dir/config.txt"
  printf real > "$dir/only_real.txt"
  printf real-sub > "$dir/sub/data.txt"
done
cd "$tmp/cwd"

# Nothing to read, but open: a read that waits for stdin instead of the image hangs.
mkfifo ../silent
exec 3<>../silent

echo "== only a block sees the image"
START=hidden "$tmp/hidden" <&3
echo "== the same, with M:N threads"
START=hidden RUBY_MN_THREADS=1 RUBY_MAX_CPU=4 "$tmp/hidden" <&3
echo "== everything sees it, as with a main.c from before kompo_fs_hide_outside_context"
START=visible "$tmp/visible" <&3
