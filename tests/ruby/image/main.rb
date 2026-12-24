# frozen_string_literal: true

require "delegate"
require "timeout"
require "tempfile"
require "tmpdir"

APP_DIR = __dir__
# The process's own directory, which only a child process sees when the image is
# visible everywhere.
REAL_DIR = `pwd`.chomp
VISIBLE_EVERYWHERE = ENV.fetch("START") == "visible"

autoload :Auto, File.join(__dir__, "lib/auto.rb")
autoload :AutoInside, File.join(__dir__, "lib/auto_inside.rb")

$stdout.sync = true
$count = 0
$failed = []

def check(name, expected, actual = yield)
  $count += 1
  return if expected == actual

  $failed << name
  puts "NG #{name}: expected #{expected.inspect}, got #{actual.inspect}"
end

def error_of
  yield
  nil
rescue SystemCallError, LoadError => e
  e.class
end

# What paths reach from here, asked in ways that go through different libc
# functions. They have to agree. The same files with other content are in the real
# current directory, and in a real directory where the image is said to be.
def view
  answers = {
    read: File.read("config.txt"),
    absolute_read: File.read("#{APP_DIR}/config.txt"),
    pwd: (Dir.pwd == APP_DIR) ? "embedded" : "real",
    expand_path: File.expand_path("x").start_with?("#{APP_DIR}/") ? "embedded" : "real",
    stat: File.exist?("only_embedded.txt") ? "embedded" : "real",
    absolute_stat: File.exist?("#{APP_DIR}/only_embedded.txt") ? "embedded" : "real",
    lstat: File.symlink?("only_real.txt") || File.exist?("only_real.txt") ? "real" : "embedded",
    glob: Dir.glob("only_*.txt").first.delete_prefix("only_").delete_suffix(".txt"),
    absolute_glob: Dir.glob("#{APP_DIR}/only_*.txt").map { |path| File.basename(path, ".txt").delete_prefix("only_") }.join(","),
    children: Dir.children(".").include?("only_embedded.txt") ? "embedded" : "real",
    absolute_children: Dir.children(APP_DIR).include?("only_embedded.txt") ? "embedded" : "real",
    realpath: File.realpath("config.txt").start_with?("#{APP_DIR}/") ? "embedded" : "real",
    context: Kompo.context? ? "embedded" : "real"
  }
  answers.delete(:context) if VISIBLE_EVERYWHERE
  (answers.values.uniq.size == 1) ? answers[:read] : answers
end

if RUBY_VERSION < "3.3"
  check "the image is visible", [APP_DIR, "embedded", "embedded"], [Dir.pwd, File.read("config.txt"), File.read(File.join(APP_DIR, "config.txt"))]
  check "context?", false, Kompo.context?
  check "the block", NotImplementedError, begin
    Kompo.context { 1 }
  rescue NotImplementedError => e
    e.class
  end
  puts "#{$count} checks for a Ruby without the block, #{$failed.size} failed"
  exit $failed.empty?
end

OUTSIDE = VISIBLE_EVERYWHERE ? "embedded" : "real"
INSIDE = "embedded"

# --- while Ruby starts, before main.rb runs

check "-r sees the image", [APP_DIR, "embedded"], [PRELOAD_DIR, PRELOAD_CONFIG]
check "DATA", "after the program\n", DATA.read

# --- the block

check "outside", OUTSIDE, view
check "inside", INSIDE, Kompo.context { view }
check "after", OUTSIDE, view
check "the block's value", 42, Kompo.context { 42 }
check "a lambda as the block", 42, Kompo.context(&-> { 42 })
check "context? outside and inside", [false, true, false], [Kompo.context?, Kompo.context { Kompo.context? }, Kompo.context?]
check "no block", LocalJumpError, begin
  Kompo.context
rescue LocalJumpError => e
  e.class
end
check "what was never packed, inside", ["real", ""], Kompo.context { [File.read(File.join(REAL_DIR, "config.txt")), File.read("/dev/null")] }
check "what was never packed but could have been, inside", Errno::ENOENT, Kompo.context { error_of { File.read(File.join(APP_DIR, "only_real.txt")) } }

# --- loading runs inside, all of it

LATE_ASKS = Queue.new
NESTED_VIEWS = []
LOADED = {}

check "require_relative", true, require_relative("lib/late")
check "a file while it is loaded", INSIDE, LATE_VIEW
check "what it loads", {require_relative: true, load: true, kernel_require: true, view: [INSIDE] * 3}, LATE_NESTED
check "after loading", OUTSIDE, view
check "a method it defined", OUTSIDE, view_of_a_loaded_method
check "a method it defined, inside", INSIDE, Kompo.context { view_of_a_loaded_method }
LATE_ASKS << true
check "Thread made while loading", INSIDE, LATE_THREAD.value

$LOAD_PATH.unshift File.join(__dir__, "lib")
check "require from $LOAD_PATH", [true, false], [require("one"), require("one")]
check "Kernel.require", true, Kernel.require("two")
check "Kernel.require_relative", true, Kernel.require_relative("lib/three")
check "load", true, load(File.join(__dir__, "lib/four.rb"))
check "load by relative path", true, load("lib/five.rb")
check "Kernel.load, wrapped", true, Kernel.load("lib/six.rb", true)
check "require by relative path", true, require("./lib/seven")
check "require in a Delegator", true, SimpleDelegator.new(1).instance_eval { require "eight" }
check "what they saw", %w[one two three four five six seven eight].to_h { |name| [name, INSIDE] }, LOADED

Kompo.context do
  Dir.chdir("lib") { check "require './' after chdir inside", true, require("./dotted") }
end
check "what that file sees", File.join(APP_DIR, "lib"), DOTTED
check "autoload", INSIDE, Auto
check "autoload inside", INSIDE, Kompo.context { AutoInside }

check "the gem's stand-in for us", [false, false, Module], [require("kompo/context"), require("kompo/context.rb"), Kompo.class]
check "a missing file", LoadError, error_of { require "nowhere" }
begin
  require "raising"
rescue RuntimeError => e
  check "what loading raised", "while loading", e.message
end
check "after loading raised", OUTSIDE, view

real_file = File.join(REAL_DIR, "plugin.rb")
File.write(real_file, "PLUGIN = view")
check "a real file by absolute path", true, require(real_file)
check "a real file while it is loaded", INSIDE, PLUGIN

# As Zeitwerk does, which lists the directory of a namespace before or after.
LISTINGS = []
module Kernel
  alias_method :require_without_listing, :require
  def require(path)
    LISTINGS << Dir.children(File.join(APP_DIR, "lib")).include?("listed.rb")
    require_without_listing(path)
  end
  private :require
end
check "a library's own require", [true, [true]], [require("listed"), LISTED]
module Kernel
  alias_method :require, :require_without_listing
  private :require
end

# These load a file from C, past every `require` there is.
check "unicode_normalize", "\u00e9", "e\u0301".unicode_normalize
check "unicode_normalized?", false, "e\u0301".unicode_normalized?
check "a subclass of Set", [1], Class.new(Set).new([1]).to_a
check "converting an encoding", "\xA4\xA2".b, "\u3042".encode("EUC-JP").b
check "still outside", OUTSIDE, view

# --- leaving the block

begin
  Kompo.context { raise "x" }
rescue
  check "after raise", OUTSIDE, view
end
catch(:out) { Kompo.context { throw :out } }
check "after throw", OUTSIDE, view
Kompo.context { break }
check "after break", OUTSIDE, view
def returns_from_the_block = Kompo.context { return view }
check "return from the block", INSIDE, returns_from_the_block
check "after return", OUTSIDE, view

Kompo.context do
  Kompo.context { check "nested", INSIDE, view }
  check "after the nested block", INSIDE, view
  begin
    Kompo.context { raise "x" }
  rescue
    check "after raise in the nested block", INSIDE, view
  end
end
check "after nesting", OUTSIDE, view

# --- files opened on one side, used on the other

embedded = Kompo.context { File.open("config.txt") }
check "opened inside, read outside", "embedded", embedded.read
embedded.close
real = File.open(File.join(REAL_DIR, "config.txt"))
check "opened outside, read inside", "real", Kompo.context { real.read }
real.close
dir = Kompo.context { Dir.new("sub") }
check "directory opened inside, listed outside", ["data.txt"], dir.children
dir.close

Kompo.context { File.open("lines.txt") }.then do |file|
  check "pos after gets", ["one\n", 4, "two\n"], [file.gets, file.pos, file.gets]
  file.rewind
  check "read after rewind", "one\ntwo\nthree\n", file.read
  file.seek(-6, IO::SEEK_END)
  check "read after seek", "three\n", file.read
end

# --- every way to look at a file

Kompo.context do
  check "File.readable?", [true, true, false], [File.readable?("lines.txt"), File.readable?("sub"), File.readable?("none")]
  check "File.readable_real?", true, File.readable_real?("lines.txt")
  check "File.writable?", [false, false], [File.writable?("lines.txt"), File.writable?("sub")]
  check "File.executable?", [false, true], [File.executable?("lines.txt"), File.executable?("sub")]
  check "File.stat", [14, true], File.stat("lines.txt").then { |stat| [stat.size, stat.file?] }
  check "File.lstat", true, File.lstat("sub").directory?
  check "File.birthtime", Time, File.birthtime("lines.txt").class

  File.open("lines.txt") do |file|
    file.gets
    check "pread", ["two", 4, "", "two\n"], [file.pread(3, 4), file.pos, file.pread(0, 0), file.gets]
    check "pread past the end", "", file.pread(5, 12).delete_prefix("e\n")
    check "birthtime of an open file", Time, file.birthtime.class
  end

  file = File.open("lines.txt")
  file.gets
  copy = file.dup
  check "dup", "two\n", copy.gets
  file.close
  copy.rewind
  check "a copy outlives the file", "one\n", copy.gets
  copy.reopen("sub/data.txt")
  check "reopen", "embedded-sub", copy.read
  copy.close

  real = Tempfile.create
  real.write("elsewhere")
  real.flush
  file = File.open("lines.txt")
  file.reopen(real.path)
  check "reopen as a real file", "elsewhere", file.read
  file.reopen("lines.txt")
  check "reopen as an embedded file", "one\n", file.gets
  file.close
  File.unlink(real.path)

  require "openssl"
  add_cert = ->(name) do
    OpenSSL::X509::Store.new.add_file(name).class
  rescue OpenSSL::X509::StoreError => e
    e.class
  end
  check "opened by a C library", OpenSSL::X509::Store, add_cert.("cert.pem")
  check "missing, for a C library", OpenSSL::X509::StoreError, add_cert.("none.pem")

  Dir.open("lib") do |dir|
    dir.read
    place = dir.tell
    second = dir.read
    dir.read
    dir.seek(place)
    check "Dir#seek", second, dir.read
    check "Dir#fileno", true, IO.for_fd(dir.fileno, autoclose: false).stat.directory?
  end
end

# --- threads

check "Thread made inside", INSIDE, Kompo.context { Thread.new { view }.value }
check "Thread in a Thread made inside", INSIDE, Kompo.context { Thread.new { Thread.new { view }.value }.value }
check "Thread made outside", OUTSIDE, Thread.new { view }.value

asks = Queue.new
answers = Queue.new
older = Thread.new { answers << view while asks.pop }
Kompo.context do
  asks << true
  check "Thread older than the block", OUTSIDE, answers.pop
end
asks.close
older.join

release = Queue.new
outlives = Kompo.context do
  Thread.new do
    release.pop
    view
  end
end
release << true
check "Thread that outlives the block", INSIDE, outlives.value

killed = Thread.new { Kompo.context { sleep } }
Thread.pass until killed.stop?
killed.kill.join
check "after a Thread was killed inside", OUTSIDE, view
begin
  Timeout.timeout(0.05) { Kompo.context { sleep } }
rescue Timeout::Error
  check "after a timeout inside", OUTSIDE, view
end

# --- fibers

check "Fiber made inside", INSIDE, Kompo.context { Fiber.new { view }.resume }
check "Thread in a Fiber made inside", INSIDE, Kompo.context { Fiber.new { Thread.new { view }.value }.resume }

suspended = Fiber.new do
  Kompo.context do
    Fiber.yield view
    Fiber.yield view
  end
  view
end
check "Fiber entering the block", INSIDE, suspended.resume
check "beside a Fiber suspended inside", OUTSIDE, view
check "that Fiber, resumed", INSIDE, suspended.resume
check "beside it again", OUTSIDE, view
check "that Fiber, after its block", OUTSIDE, suspended.resume

abandoned = Fiber.new { Kompo.context { Fiber.yield } }
abandoned.resume
check "beside a Fiber never resumed", OUTSIDE, view

outer = Fiber.new do
  Fiber.yield view
  view
end
check "Fiber made outside", OUTSIDE, outer.resume
check "Fiber made outside, resumed inside", OUTSIDE, Kompo.context { outer.resume }

raising = Fiber.new { Kompo.context { Fiber.yield } }
raising.resume
begin
  raising.raise "x"
rescue RuntimeError
  check "after Fiber#raise out of the block", OUTSIDE, view
end

a = Fiber.new { Kompo.context { a_seen = view; $b.transfer; [a_seen, view] } }
$b = Fiber.new { $b_seen = view; a.transfer }
check "Fiber#transfer away and back", [INSIDE, INSIDE], a.transfer
check "the Fiber transferred to", OUTSIDE, $b_seen

each = Enumerator.new { |y| 2.times { y << view } }
check "Enumerator first asked inside", INSIDE, Kompo.context { each.next }

# An interrupt can arrive while a switch between fibers is being noted down.
interrupt = Class.new(StandardError)
wrong = 0
interrupted = 0
ready = Queue.new
target = Thread.new do
  Thread.handle_interrupt(interrupt => :never) do
    ready << true
    while interrupted < 300
      begin
        Thread.handle_interrupt(interrupt => :immediate) do
          inside = Fiber.new { Kompo.context { 5.times { Fiber.yield Kompo.context? } } }
          5.times { wrong += 1 unless inside.resume && !Kompo.context? }
          Thread.pass
        end
      rescue interrupt
        interrupted += 1
        wrong += 1 if Kompo.context?
      end
    end
  end
end
ready.pop
while target.alive?
  target.raise(interrupt)
  sleep 0.0001
end
begin
  target.join
rescue interrupt
end
check "fibers under interrupts", 0, wrong

# --- writing

if VISIBLE_EVERYWHERE
  check "writing a relative path", Errno::ENOENT, error_of { File.write("out.txt", "x") }
else
  File.write("out.txt", "written")
  check "writing a relative path outside", "written", File.read(File.join(REAL_DIR, "out.txt"))
end
check "writing a relative path inside", Errno::ENOENT, Kompo.context { error_of { File.write("inside.txt", "x") } }
check "nothing written beside us", false, File.exist?(File.join(REAL_DIR, "inside.txt"))

# --- Dir.chdir

Kompo.context do
  Dir.chdir("sub") do
    check "chdir inside", [File.join(APP_DIR, "sub"), "embedded-sub"], [Dir.pwd, File.read("data.txt")]
    check "Thread after chdir inside", "embedded-sub", Thread.new { File.read("data.txt") }.value
    Kompo.context { check "nested block after chdir", INSIDE, view }
    check "after that nested block", "embedded-sub", File.read("data.txt")
  end
  check "after chdir inside", INSIDE, view
  Dir.chdir("sub")
end
check "after a block that ended elsewhere", OUTSIDE, view
check "chdir inside to nowhere", Errno::ENOENT, Kompo.context { error_of { Dir.chdir("nowhere") } }

other_asks = Queue.new
other_answers = Queue.new
other = Thread.new { other_answers << view while other_asks.pop }
Kompo.context do
  Dir.chdir("sub") do
    other_asks << true
    check "another Thread during chdir inside", OUTSIDE, other_answers.pop
  end
end
other_asks.close
other.join

Dir.mktmpdir do |tmp|
  tmp = File.realpath(tmp)
  File.write(File.join(tmp, "config.txt"), "elsewhere")

  Kompo.context do
    Dir.chdir(tmp) do
      check "chdir inside to a real directory", [tmp, "elsewhere"], [Dir.pwd, File.read("config.txt")]
      check "child process there", tmp, `pwd`.chomp
    end
    check "back from the real directory", INSIDE, view
    check "child process after coming back", REAL_DIR, `pwd`.chomp
    Dir.chdir(tmp)
  end
  check "after a block that ended in a real directory", OUTSIDE, view
  check "child process after that block", REAL_DIR, `pwd`.chomp

  unless VISIBLE_EVERYWHERE
    Dir.chdir(tmp) { check "chdir outside", "elsewhere", File.read("config.txt") }
    check "after chdir outside", OUTSIDE, view
  end
  Dir.chdir(File.join(APP_DIR, "sub")) { check "chdir outside to where the image is", "#{OUTSIDE}-sub", File.read("data.txt") }
  check "back from there", OUTSIDE, view

  # --- child processes

  check "child process of the block", REAL_DIR, Kompo.context { `pwd`.chomp }
  check "child process with chdir:", tmp, Kompo.context { IO.popen("pwd", chdir: tmp, &:read).chomp }
  check "outside after a child changed directory", OUTSIDE, view
  Kompo.context do
    IO.popen("pwd", chdir: tmp, &:read)
    check "inside after a child changed directory", INSIDE, view
  end
end

reader, writer = IO.pipe
Kompo.context do
  Process.wait(fork do
    writer << [view, Dir.chdir("sub") { File.read("data.txt") }, Dir.chdir(REAL_DIR) { File.read("config.txt") }, view].join(",")
    writer.close
    exit!(0)
  end)
end
writer.close
check "forked inside", "embedded,embedded-sub,real,embedded", reader.read

# --- ractors

if defined?(Ractor)
  Warning[:experimental] = false
  value_of = ->(ractor) { ractor.respond_to?(:value) ? ractor.value : ractor.take }
  check "Ractor made outside", OUTSIDE, value_of.(Ractor.new { File.read("config.txt") })
  check "Ractor made inside", OUTSIDE, value_of.(Kompo.context { Ractor.new { File.read("config.txt") } })
  check "block in a Ractor", ["embedded", "embedded", OUTSIDE], value_of.(Ractor.new {
    [Kompo.context { File.read("config.txt") }, Kompo.context { Thread.new { File.read("config.txt") }.value }, File.read("config.txt")]
  })
  check "block in a Ractor made inside", ["embedded", OUTSIDE], value_of.(Kompo.context { Ractor.new { [Kompo.context { File.read("config.txt") }, File.read("config.txt")] } })
end

# --- many threads at once, moving between native threads under M:N

mismatches = Queue.new
40.times.map do |i|
  Thread.new do
    ask = ->(expected) do
      25.times do
        (rand(3) == 0) ? sleep(0.0005) : Thread.pass
        seen = File.read("config.txt")
        mismatches << [i, expected, seen] unless seen == expected
      end
    end
    3.times do
      ask.(OUTSIDE)
      Kompo.context do
        ask.(INSIDE)
        Fiber.new { ask.(INSIDE) }.resume
      end
    end
  end
end.each(&:join)
check "40 threads at once", [], Array.new(mismatches.size) { mismatches.pop }

# --- contexts are collected, and not too early

kept = Fiber.new { Kompo.context { loop { Fiber.yield view } } }
kept.resume
5000.times { Kompo.context { Fiber.new { Fiber.yield }.resume } }
GC.start
GC.compact if GC.respond_to?(:compact)
check "a suspended block survives GC", INSIDE, kept.resume

puts "#{$count} checks, #{$failed.size} failed"
exit $failed.empty?

__END__
after the program
