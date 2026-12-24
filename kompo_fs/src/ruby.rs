//! What we use of Ruby's C API, declared by hand to do without its headers.

use std::ffi::CStr;

#[allow(clippy::upper_case_acronyms)]
pub type VALUE = u64;
#[allow(clippy::upper_case_acronyms)]
pub type ID = usize;

pub const FALSE: VALUE = 0x00;
pub const NIL: VALUE = 0x04;
pub const TRUE: VALUE = 0x14;

/// Is this Ruby 4.1 or later? That one changed parts of its C API that a compiler
/// takes from the headers, and for us only the version tells which are true.
pub fn is_since_4_1() -> bool {
    let version = unsafe { ruby_api_version };

    version >= [4, 1, 0]
}

/// The bits of an `rb_event_flag_t`.
pub struct Events {
    pub raise: u32,
    pub thread_begin: u32,
    pub thread_end: u32,
    pub fiber_switch: u32,
}

pub fn events() -> &'static Events {
    if is_since_4_1() {
        &Events {
            raise: 1 << 16,
            thread_begin: 1 << 17,
            thread_end: 1 << 18,
            fiber_switch: 1 << 19,
        }
    } else {
        &Events {
            raise: 0x0080,
            thread_begin: 0x0400,
            thread_end: 0x0800,
            fiber_switch: 0x1000,
        }
    }
}

pub type EventHook = unsafe extern "C-unwind" fn(u32, VALUE, VALUE, ID, VALUE);
/// Called with whatever was given along with it.
pub type Body = unsafe extern "C-unwind" fn(VALUE) -> VALUE;
/// A method without arguments, for an arity of 0.
pub type Method = unsafe extern "C-unwind" fn(VALUE) -> VALUE;
/// A method that takes whatever it is given, for an arity of -1.
pub type VariadicMethod = unsafe extern "C-unwind" fn(libc::c_int, *const VALUE, VALUE) -> VALUE;

/// `rb_data_type_t`. How many functions it has room for depends on the Ruby, and
/// with that where the fields after them are.
#[repr(C)]
pub struct DataType<const UNUSED: usize> {
    name: *const libc::c_char,
    mark: Option<unsafe extern "C" fn(*mut libc::c_void)>,
    free: Option<unsafe extern "C" fn(*mut libc::c_void)>,
    size: Option<unsafe extern "C" fn(*const libc::c_void) -> usize>,
    compact: Option<unsafe extern "C" fn(*mut libc::c_void)>,
    unused: [*const libc::c_void; UNUSED],
    parent: *const libc::c_void,
    data: *mut libc::c_void,
    flags: VALUE,
}

/// Before Ruby 4.1.
pub type OldDataType = DataType<1>;
pub type NewDataType = DataType<8>;

unsafe impl<const UNUSED: usize> Sync for DataType<UNUSED> {}

impl<const UNUSED: usize> DataType<UNUSED> {
    pub const fn new(
        name: &'static CStr,
        free: unsafe extern "C" fn(*mut libc::c_void),
        flags: VALUE,
    ) -> Self {
        Self {
            name: name.as_ptr(),
            mark: None,
            free: Some(free),
            size: None,
            compact: None,
            unused: [std::ptr::null(); UNUSED],
            parent: std::ptr::null(),
            data: std::ptr::null_mut(),
            flags,
        }
    }
}

pub const FREE_IMMEDIATELY: VALUE = 1;
pub const FROZEN_SHAREABLE: VALUE = 1 << 8;

unsafe extern "C-unwind" {
    pub static ruby_api_version: [libc::c_int; 3];
    pub static rb_cObject: VALUE;
    pub static rb_cString: VALUE;
    pub static rb_mKernel: VALUE;
    pub static rb_eNotImpError: VALUE;
    pub fn rb_define_module(name: *const libc::c_char) -> VALUE;
    pub fn rb_provide(feature: *const libc::c_char);
    pub fn rb_define_singleton_method(
        object: VALUE,
        name: *const libc::c_char,
        func: Method,
        argc: libc::c_int,
    );
    pub fn rb_define_method(
        module: VALUE,
        name: *const libc::c_char,
        func: VariadicMethod,
        argc: libc::c_int,
    );
    pub fn rb_define_private_method(
        module: VALUE,
        name: *const libc::c_char,
        func: VariadicMethod,
        argc: libc::c_int,
    );
    pub fn rb_alias(module: VALUE, new: ID, old: ID);
    pub fn rb_singleton_class(object: VALUE) -> VALUE;
    pub fn rb_path2class(name: *const libc::c_char) -> VALUE;
    pub fn rb_intern(name: *const libc::c_char) -> ID;
    pub fn rb_id2sym(id: ID) -> VALUE;
    pub fn rb_frame_this_func() -> ID;
    pub fn rb_call_super(argc: libc::c_int, argv: *const VALUE) -> VALUE;
    pub fn rb_funcallv(recv: VALUE, method: ID, argc: libc::c_int, argv: *const VALUE) -> VALUE;
    pub fn rb_attr_get(object: VALUE, name: ID) -> VALUE;
    pub fn rb_ivar_set(object: VALUE, name: ID, value: VALUE) -> VALUE;
    pub fn rb_fiber_current() -> VALUE;
    pub fn rb_ull2inum(value: libc::c_ulonglong) -> VALUE;
    pub fn rb_need_block();
    pub fn rb_yield_values2(argc: libc::c_int, argv: *const VALUE) -> VALUE;
    pub fn rb_ensure(body: Body, body_arg: VALUE, ensure: Body, ensure_arg: VALUE) -> VALUE;
    pub fn rb_protect(body: Body, arg: VALUE, state: *mut libc::c_int) -> VALUE;
    pub fn rb_jump_tag(state: libc::c_int) -> !;
    pub fn rb_raise(class: VALUE, format: *const libc::c_char, ...) -> !;
    pub fn rb_data_typed_object_wrap(
        class: VALUE,
        data: *mut libc::c_void,
        data_type: *const libc::c_void,
    ) -> VALUE;
    pub fn rb_check_typeddata(object: VALUE, data_type: *const libc::c_void) -> *mut libc::c_void;
    pub fn rb_ractor_make_shareable(object: VALUE) -> VALUE;
    pub fn rb_ractor_local_storage_value_newkey() -> *mut libc::c_void;
    pub fn rb_ractor_local_storage_value(key: *mut libc::c_void) -> VALUE;
    pub fn rb_ractor_local_storage_value_set(key: *mut libc::c_void, value: VALUE);
    pub fn rb_add_event_hook(hook: EventHook, events: u32, data: VALUE);
    pub fn rb_thread_current() -> VALUE;
    pub fn ruby_native_thread_p() -> libc::c_int;
}
