//! What we use of Ruby's C API, declared by hand to do without its headers.

#[allow(clippy::upper_case_acronyms)]
pub type VALUE = u64;
#[allow(clippy::upper_case_acronyms)]
pub type ID = usize;

pub const FALSE: VALUE = 0x00;
pub const NIL: VALUE = 0x04;
pub const TRUE: VALUE = 0x14;

pub const EVENT_RAISE: u32 = 0x0080;
pub const EVENT_THREAD_BEGIN: u32 = 0x0400;
pub const EVENT_THREAD_END: u32 = 0x0800;
pub const EVENT_FIBER_SWITCH: u32 = 0x1000;

pub type EventHook = unsafe extern "C-unwind" fn(u32, VALUE, VALUE, ID, VALUE);
/// Called with whatever was given along with it.
pub type Body = unsafe extern "C-unwind" fn(VALUE) -> VALUE;
/// A method without arguments, for an arity of 0.
pub type Method = unsafe extern "C-unwind" fn(VALUE) -> VALUE;
/// A method that takes whatever it is given, for an arity of -1.
pub type VariadicMethod = unsafe extern "C-unwind" fn(libc::c_int, *const VALUE, VALUE) -> VALUE;

/// `rb_data_type_t`.
#[repr(C)]
pub struct DataType {
    pub name: *const libc::c_char,
    pub mark: Option<unsafe extern "C" fn(*mut libc::c_void)>,
    pub free: Option<unsafe extern "C" fn(*mut libc::c_void)>,
    pub size: Option<unsafe extern "C" fn(*const libc::c_void) -> usize>,
    pub compact: Option<unsafe extern "C" fn(*mut libc::c_void)>,
    pub reserved: *mut libc::c_void,
    pub parent: *const DataType,
    pub data: *mut libc::c_void,
    pub flags: VALUE,
}

unsafe impl Sync for DataType {}

pub const FREE_IMMEDIATELY: VALUE = 1;
pub const FROZEN_SHAREABLE: VALUE = 1 << 8;

unsafe extern "C-unwind" {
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
        data_type: *const DataType,
    ) -> VALUE;
    pub fn rb_check_typeddata(object: VALUE, data_type: *const DataType) -> *mut libc::c_void;
    pub fn rb_ractor_make_shareable(object: VALUE) -> VALUE;
    pub fn rb_ractor_local_storage_value_newkey() -> *mut libc::c_void;
    pub fn rb_ractor_local_storage_value(key: *mut libc::c_void) -> VALUE;
    pub fn rb_ractor_local_storage_value_set(key: *mut libc::c_void, value: VALUE);
    pub fn rb_add_event_hook(hook: EventHook, events: u32, data: VALUE);
    pub fn rb_thread_current() -> VALUE;
    pub fn ruby_native_thread_p() -> libc::c_int;
}
