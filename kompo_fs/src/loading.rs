//! `require` and its relatives, made to run inside a block.
//!
//! The files of a program are in the image, and nothing outside a block sees the
//! image. So loading one is a block of its own: finding the file, and everything
//! that runs while it loads, whatever it requires in turn included.

use std::ffi::CStr;
use std::sync::OnceLock;

use crate::context;
use crate::ruby::*;

const LOADERS: [&CStr; 3] = [c"require", c"require_relative", c"load"];

/// Load a file of the standard library the first time they are used, by calling
/// into the C side of `require`, where no method of ours is in the way.
const LOADING_STRING_METHODS: [&CStr; 3] = [
    c"unicode_normalize",
    c"unicode_normalize!",
    c"unicode_normalized?",
];

/// Method name, and the name its original goes by.
static ORIGINALS: OnceLock<Vec<(ID, ID)>> = OnceLock::new();

/// # Safety
/// Ruby must be initialized, still have only its main thread, and be done with
/// loading what it loads by itself.
pub unsafe fn load_inside_a_block() {
    unsafe {
        let _ = ORIGINALS.set(
            LOADERS
                .iter()
                .chain(&LOADING_STRING_METHODS)
                .chain(&[c"inherited"])
                .map(|name| (rb_intern(name.as_ptr()), original_name(name)))
                .collect(),
        );

        for name in LOADERS {
            // `Kernel.require` is a method apart from the `require` of every object.
            replace(rb_singleton_class(rb_mKernel), name, rb_define_method);
            // Reached without passing `Object` from a `Delegator`.
            replace(rb_mKernel, name, rb_define_private_method);
            // Libraries replace the method of `Kernel` to do something around it,
            // like Zeitwerk, which lists a directory. This stays around them.
            rb_define_private_method(rb_cObject, name.as_ptr(), load_through_super, -1);
        }

        for name in LOADING_STRING_METHODS {
            replace(rb_cString, name, rb_define_method);
        }
        // Subclassing loads a file, where the class itself is not in one.
        if let Some(set) = context::symbol(c"rb_cSet") {
            let set = rb_singleton_class(*(set as *const VALUE));
            replace(set, c"inherited", rb_define_private_method);
        }
    }
}

type Define = unsafe extern "C-unwind" fn(VALUE, *const libc::c_char, VariadicMethod, libc::c_int);

unsafe fn replace(module: VALUE, name: &CStr, define: Define) {
    unsafe {
        rb_alias(module, original_name(name), rb_intern(name.as_ptr()));
        define(module, name.as_ptr(), load_through_original, -1);
    }
}

unsafe fn original_name(name: &CStr) -> ID {
    let mut original = b"__kompo_original_".to_vec();
    original.extend_from_slice(name.to_bytes_with_nul());

    unsafe { rb_intern(original.as_ptr() as *const libc::c_char) }
}

/// A call that has to be handed on.
struct Call {
    receiver: VALUE,
    original: ID,
    argc: libc::c_int,
    argv: *const VALUE,
}

// Both have to be C functions to Ruby. `require_relative` starts from the file of
// whoever called it, which it finds by skipping the callers that have none.

unsafe extern "C-unwind" fn load_through_super(
    argc: libc::c_int,
    argv: *const VALUE,
    receiver: VALUE,
) -> VALUE {
    unsafe extern "C-unwind" fn call(call: VALUE) -> VALUE {
        unsafe {
            let call = &*(call as *const Call);
            rb_call_super(call.argc, call.argv)
        }
    }

    let handed_on = Call {
        receiver,
        original: 0,
        argc,
        argv,
    };
    unsafe { load(call, &handed_on) }
}

unsafe extern "C-unwind" fn load_through_original(
    argc: libc::c_int,
    argv: *const VALUE,
    receiver: VALUE,
) -> VALUE {
    unsafe extern "C-unwind" fn call(call: VALUE) -> VALUE {
        unsafe {
            let call = &*(call as *const Call);
            rb_funcallv(call.receiver, call.original, call.argc, call.argv)
        }
    }

    // The name it was defined with, also when called by an alias.
    let name = unsafe { rb_frame_this_func() };
    let originals = ORIGINALS.get().expect("set before the first definition");
    let (_, original) = originals
        .iter()
        .find(|(replaced, _)| *replaced == name)
        .expect("one of the names we defined it with");

    let handed_on = Call {
        receiver,
        original: *original,
        argc,
        argv,
    };
    unsafe { load(call, &handed_on) }
}

/// What is already inside keeps its block, and with it the current directory
/// that `require "./x"` starts from.
unsafe fn load(body: Body, call: &Call) -> VALUE {
    let call = &raw const *call as VALUE;

    unsafe {
        if context::is_inside() {
            body(call)
        } else {
            context::run_inside(body, call)
        }
    }
}
