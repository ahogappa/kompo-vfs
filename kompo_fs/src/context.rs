//! `Kompo.context { }`: the image is visible inside the block and nowhere else.
//!
//! Who is inside is Ruby's to say. The block's context lives in fiber storage,
//! which Ruby hands on to every thread and fiber made inside the block and to
//! nobody else.
//!
//! The libc hooks cannot look there, since Ruby calls `open` and the like with
//! the GVL released. So whenever a thread starts, changes fiber, or enters or
//! leaves a block, the context of the fiber it now runs is copied to a slot of
//! that Ruby thread, and the hooks read the slot. A slot of the native thread
//! would not do: with M:N scheduling a Ruby thread can continue on another one.
//!
//! `require` and its relatives are blocks too, or no program could load its own
//! files. See [`crate::loading`].

use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use crate::ruby::*;
use crate::working_dir::WorkingDir;
use crate::{WORKING_DIR, app_dir};

/// Shareable, because it does get to other Ractors: one made inside a block starts
/// with a copy of the storage.
const CONTEXT_FLAGS: VALUE = FREE_IMMEDIATELY | FROZEN_SHAREABLE;
static CONTEXT_TYPE: NewDataType = DataType::new(c"Kompo context", free_context, CONTEXT_FLAGS);
static OLD_CONTEXT_TYPE: OldDataType = DataType::new(c"Kompo context", free_context, CONTEXT_FLAGS);

fn context_type() -> *const libc::c_void {
    if is_since_4_1() {
        (&raw const CONTEXT_TYPE).cast()
    } else {
        (&raw const OLD_CONTEXT_TYPE).cast()
    }
}

/// One run of a block. The threads made inside it share it, so they also share
/// its working directory, as the threads of a process do.
pub struct Context {
    working_dir: WorkingDir,
    ractor: VALUE,
}

/// How to find the context of the calling thread. Unset until Ruby is running,
/// and for good where Ruby is too old for the block.
static CURRENT: OnceLock<fn() -> *const Context> = OnceLock::new();

/// Does it take a block to see the image? Until the program starts it does not,
/// since Ruby loads its own files and those of `-r` by itself.
static BLOCK_NEEDED: AtomicBool = AtomicBool::new(false);

pub fn need_a_block() {
    BLOCK_NEEDED.store(true, Ordering::Relaxed);
}

fn is_block_needed() -> bool {
    #[cfg(test)]
    if tests::BLOCK_NEEDED_HERE.get() {
        return true;
    }

    BLOCK_NEEDED.load(Ordering::Relaxed)
}

/// Call `f` with the working directory of the calling thread in the image, or
/// not at all if the thread does not see the image.
pub fn with_image<R>(f: impl FnOnce(&WorkingDir) -> R) -> Option<R> {
    let current = CURRENT.get().map_or(std::ptr::null(), |current| current());

    // The slot owns a reference, and only this thread changes its slot.
    match unsafe { current.as_ref() } {
        Some(context) => Some(f(&context.working_dir)),
        None if is_block_needed() => None,
        None => Some(f(&WORKING_DIR)),
    }
}

/// Can this Ruby run the block at all?
pub fn is_supported() -> bool {
    CURRENT.get().is_some()
}

// =============================================================================
// The slot of a Ruby thread
// =============================================================================

/// Ruby's storage for native code to keep per Ruby thread, readable without the
/// GVL. Looked up while running, as linking to it would fail before Ruby 3.3.
struct ThreadSlot {
    key: libc::c_int,
    get: unsafe extern "C" fn(VALUE, libc::c_int) -> *mut libc::c_void,
    set: unsafe extern "C" fn(VALUE, libc::c_int, *mut libc::c_void),
}

static SLOT: OnceLock<ThreadSlot> = OnceLock::new();

impl ThreadSlot {
    /// # Safety
    /// Ruby must be initialized, and still have only its main thread.
    unsafe fn new() -> Option<Self> {
        unsafe {
            let create = symbol(c"rb_internal_thread_specific_key_create")?;
            let get = symbol(c"rb_internal_thread_specific_get")?;
            let set = symbol(c"rb_internal_thread_specific_set")?;
            let create: unsafe extern "C-unwind" fn() -> libc::c_int = std::mem::transmute(create);

            Some(Self {
                key: create(),
                get: std::mem::transmute::<
                    *mut libc::c_void,
                    unsafe extern "C" fn(VALUE, libc::c_int) -> *mut libc::c_void,
                >(get),
                set: std::mem::transmute::<
                    *mut libc::c_void,
                    unsafe extern "C" fn(VALUE, libc::c_int, *mut libc::c_void),
                >(set),
            })
        }
    }
}

pub unsafe fn symbol(name: &CStr) -> Option<*mut libc::c_void> {
    let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };

    (!found.is_null()).then_some(found)
}

/// Readable without the GVL, and from threads that are not Ruby's.
fn slot_of_current_thread() -> *const Context {
    let Some(slot) = SLOT.get() else {
        return std::ptr::null();
    };

    unsafe {
        if ruby_native_thread_p() == 0 {
            return std::ptr::null();
        }

        (slot.get)(rb_thread_current(), slot.key) as *const Context
    }
}

/// Needs the GVL.
fn set_slot_of_current_thread(context: *const Context) {
    let Some(slot) = SLOT.get() else {
        return;
    };

    let previous = slot_of_current_thread();
    if previous == context {
        return;
    }

    unsafe {
        if !context.is_null() {
            Arc::increment_strong_count(context);
        }
        (slot.set)(rb_thread_current(), slot.key, context as *mut _);
        if !previous.is_null() {
            Arc::decrement_strong_count(previous);
        }
    }
}

// =============================================================================
// The storage of a fiber
// =============================================================================

struct RubyNames {
    fiber: VALUE,
    get: ID,
    set: ID,
    key: VALUE,
    ractor: *mut libc::c_void,
    /// Of a fiber: what its storage held when we last looked, or `FALSE` for nothing.
    seen: ID,
}

unsafe impl Send for RubyNames {}
unsafe impl Sync for RubyNames {}

static NAMES: OnceLock<RubyNames> = OnceLock::new();

fn names() -> &'static RubyNames {
    NAMES.get().expect("Init_kompo_fs has not run")
}

unsafe fn stored() -> VALUE {
    let names = names();
    unsafe { rb_funcallv(names.fiber, names.get, 1, &names.key) }
}

unsafe fn store(context: VALUE) {
    let names = names();
    unsafe { rb_funcallv(names.fiber, names.set, 2, [names.key, context].as_ptr()) };
}

/// A Ractor made inside a block gets a copy of the storage, but nothing tells us
/// when it starts, so it begins outside. Honouring the copy once we do watch the
/// Ractor would move its fibers inside at some later, arbitrary point.
unsafe fn context_of_this_ractor(stored: VALUE) -> *const Context {
    if stored == NIL || stored == FALSE {
        return std::ptr::null();
    }

    unsafe {
        let context = rb_check_typeddata(stored, context_type()) as *const Context;

        if (*context).ractor == rb_ractor_local_storage_value(names().ractor) {
            context
        } else {
            std::ptr::null()
        }
    }
}

/// Note that this thread now runs a fiber with `context` in its storage.
///
/// The fiber remembers it as well, because looking into its storage is a call of a
/// method, and any of those can be where a `Thread#raise` or a timeout arrives.
unsafe fn remember(context: VALUE) {
    let context = if context == NIL { FALSE } else { context };

    unsafe {
        rb_ivar_set(rb_fiber_current(), names().seen, context);
        set_slot_of_current_thread(context_of_this_ractor(context));
    }
}

unsafe extern "C-unwind" fn on_event(event: u32, _: VALUE, _: VALUE, _: ID, _: VALUE) {
    if event == events().thread_end {
        set_slot_of_current_thread(std::ptr::null());
        return;
    }

    let seen = unsafe { rb_attr_get(rb_fiber_current(), names().seen) };
    // Ruby gives up if something is raised while it announces an exception.
    if seen != NIL || event == events().raise {
        set_slot_of_current_thread(unsafe { context_of_this_ractor(seen) });
        return;
    }

    unsafe extern "C-unwind" fn ask(_: VALUE) -> VALUE {
        unsafe { stored() }
    }

    // What arrives now has to wait until the slot is right.
    let mut interrupted = 0;
    let stored = loop {
        let mut state = 0;
        let stored = unsafe { rb_protect(ask, NIL, &mut state) };
        if state == 0 {
            break stored;
        }
        interrupted = state;
    };

    unsafe {
        remember(stored);
        if interrupted != 0 {
            rb_jump_tag(interrupted);
        }
    }
}

/// Watch this Ractor's threads and fibers from the first block on, so that a
/// program without one does not pay for it. Hooks belong to a Ractor.
///
/// Returns what tells this Ractor from the others.
unsafe fn watch_this_ractor() -> VALUE {
    static RACTORS: AtomicU64 = AtomicU64::new(0);

    let names = names();
    let events = events();

    unsafe {
        let known = rb_ractor_local_storage_value(names.ractor);
        if known != NIL {
            return known;
        }

        let ractor = rb_ull2inum(RACTORS.fetch_add(1, Ordering::Relaxed));
        rb_ractor_local_storage_value_set(names.ractor, ractor);
        rb_add_event_hook(
            on_event,
            // An interrupt is served between switching fibers and the event for it,
            // which then never comes. Raising is what does.
            events.thread_begin | events.thread_end | events.fiber_switch | events.raise,
            NIL,
        );

        ractor
    }
}

unsafe extern "C" fn free_context(context: *mut libc::c_void) {
    drop(unsafe { Arc::from_raw(context as *const Context) });
}

// =============================================================================
// Running inside
// =============================================================================

/// On the stack of `run_inside`, where the GC finds the values.
struct Frame {
    entered: VALUE,
    outer: VALUE,
    body: Body,
    body_arg: VALUE,
}

// Ruby leaves these functions by longjmp when something raises, so nothing in
// them may need dropping while Ruby is called.

/// Call `body` the way a block runs.
///
/// # Safety
/// Needs the GVL, and a Ruby for which `is_supported` holds.
pub unsafe fn run_inside(body: Body, body_arg: VALUE) -> VALUE {
    unsafe {
        let ractor = watch_this_ractor();

        let entered =
            rb_data_typed_object_wrap(rb_cObject, new_context(ractor) as *mut _, context_type());
        let frame = Frame {
            entered: rb_ractor_make_shareable(entered),
            outer: stored(),
            body,
            body_arg,
        };
        let frame = &raw const frame as VALUE;

        rb_ensure(run, frame, leave, frame)
    }
}

/// Always in the directory of the application, wherever an outer block went:
/// the caller of a library cannot know that the library reads its own files.
fn new_context(ractor: VALUE) -> *const Context {
    Arc::into_raw(Arc::new(Context {
        ractor,
        working_dir: WorkingDir::starting_at(app_dir()),
    }))
}

unsafe extern "C-unwind" fn run(frame: VALUE) -> VALUE {
    unsafe {
        let frame = &*(frame as *const Frame);
        remember(frame.entered);
        store(frame.entered);

        (frame.body)(frame.body_arg)
    }
}

unsafe extern "C-unwind" fn leave(frame: VALUE) -> VALUE {
    unsafe {
        let Frame { entered, outer, .. } = *(frame as *const Frame);
        let left = rb_check_typeddata(entered, context_type()) as *const Context;

        (*left).working_dir.put_process_back();
        remember(outer);
        // Last, since an interrupt can keep it from returning.
        store(outer);
    }

    NIL
}

pub fn is_inside() -> bool {
    !slot_of_current_thread().is_null()
}

// =============================================================================
// The methods
// =============================================================================

unsafe extern "C-unwind" fn context(_: VALUE) -> VALUE {
    unsafe extern "C-unwind" fn yield_to_the_block(_: VALUE) -> VALUE {
        unsafe { rb_yield_values2(0, std::ptr::null()) }
    }

    unsafe {
        rb_need_block();
        if !is_supported() {
            rb_raise(
                rb_eNotImpError,
                c"Kompo.context needs Ruby 3.3 or later".as_ptr(),
            );
        }

        run_inside(yield_to_the_block, NIL)
    }
}

unsafe extern "C-unwind" fn is_in_context(_: VALUE) -> VALUE {
    if is_inside() { TRUE } else { FALSE }
}

/// # Safety
/// Ruby must be initialized, and still have only its main thread.
pub unsafe fn init() {
    unsafe {
        remember_process();

        let kompo = rb_define_module(c"Kompo".as_ptr());
        rb_define_singleton_method(kompo, c"context".as_ptr(), context, 0);
        rb_define_singleton_method(kompo, c"context?".as_ptr(), is_in_context, 0);
        // The gem has a file of this name that stands in for us where a program runs
        // without being packed. The same program must not load it here, nor miss it.
        rb_provide(c"kompo/context.rb".as_ptr());

        let Some(slot) = ThreadSlot::new() else {
            return;
        };
        let _ = SLOT.set(slot);
        let _ = NAMES.set(RubyNames {
            fiber: rb_path2class(c"Fiber".as_ptr()),
            get: rb_intern(c"[]".as_ptr()),
            set: rb_intern(c"[]=".as_ptr()),
            key: rb_id2sym(rb_intern(c"__kompo_context__".as_ptr())),
            ractor: rb_ractor_local_storage_value_newkey(),
            seen: rb_intern(c"__kompo_context__".as_ptr()),
        });
        let _ = CURRENT.set(slot_of_current_thread);
    }
}

// =============================================================================
// Child processes
// =============================================================================

static PROCESS: AtomicI32 = AtomicI32::new(0);

extern "C" fn remember_this_process() {
    PROCESS.store(unsafe { libc::getpid() }, Ordering::Relaxed);
}

fn remember_process() {
    remember_this_process();
    // `vfork` does not run this, which is what tells the two apart.
    unsafe { libc::pthread_atfork(None, None, Some(remember_this_process)) };
}

/// Are we between `vfork` and `exec`? Such a child changes its own directory but
/// shares our memory, so what it noted down would be true of the wrong process.
pub fn is_vfork_child() -> bool {
    let process = PROCESS.load(Ordering::Relaxed);

    process != 0 && process != unsafe { libc::getpid() }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static INSIDE: Cell<*const Context> = const { Cell::new(std::ptr::null()) };
        /// `BLOCK_NEEDED`, without taking the image from the tests beside this one.
        pub static BLOCK_NEEDED_HERE: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `f` the way a block runs, with this thread standing in for Ruby's.
    pub fn inside<R>(app_dir: &[u8], f: impl FnOnce() -> R) -> R {
        CURRENT.get_or_init(|| || INSIDE.get());

        let context = Context {
            working_dir: WorkingDir::starting_at(app_dir.to_vec()),
            ractor: NIL,
        };
        INSIDE.set(&context);
        let result = f();
        INSIDE.set(std::ptr::null());
        context.working_dir.put_process_back();

        result
    }

    /// Run `f` as a program runs outside its blocks.
    pub fn with_block_needed<R>(f: impl FnOnce() -> R) -> R {
        BLOCK_NEEDED_HERE.set(true);
        let result = f();
        BLOCK_NEEDED_HERE.set(false);

        result
    }
}
