//! The hostfxr helper: the `borzoi` binary re-run as
//! `borzoi::sdk_host::HELPER_SUBCOMMAND`, which `borzoi::sdk_host::ask_hostfxr`
//! runs as a child. It is the binary's alone, so no library caller can load
//! native code into its own process through it, or have its standard streams
//! redirected. Its `unsafe` is the setting up of its private channels, the
//! call into the library, and the callback's read of the string hostfxr hands
//! it.

use std::ffi::{CStr, CString, OsString};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Mutex;

use borzoi::sdk_host::{
    GLOBAL_JSON_PATH, GLOBAL_JSON_STATE, REQUESTED_VERSION, RESOLVED_SDK_DIR, RETURNED_TAG,
    VALUE_BUFFER, VALUE_HEADER, VALUE_TAG,
};

/// What `hostfxr_resolve_sdk2`'s callback has been handed: the framed
/// values of keys 0 and 3 in a buffer of fixed size, whether a value did
/// not fit, a key outside 0 to 3, if one came, and the key of a null value
/// of key 0 or 3, if one came.
struct Kept {
    buffer: [u8; VALUE_BUFFER],
    length: usize,
    overflowed: bool,
    unknown_key: Option<i32>,
    null_value: Option<i32>,
}

static KEPT: Mutex<Kept> = Mutex::new(Kept {
    buffer: [0; VALUE_BUFFER],
    length: 0,
    overflowed: false,
    unknown_key: None,
    null_value: None,
});

/// `hostfxr_resolve_sdk2_result_fn`: frame a value of key 0 or 3 into
/// the buffer where it fits, without copying it anywhere else; pass over
/// keys 1 and 2; note any other key, and a null value of key 0 or 3.
extern "C" fn keep(key: i32, value: *const libc::c_char) {
    let Ok(mut kept) = KEPT.lock() else {
        return;
    };
    match key {
        RESOLVED_SDK_DIR | GLOBAL_JSON_STATE => {}
        GLOBAL_JSON_PATH | REQUESTED_VERSION => return,
        other => {
            kept.unknown_key.get_or_insert(other);
            return;
        }
    }
    if value.is_null() {
        kept.null_value.get_or_insert(key);
        return;
    }
    // SAFETY: `value` is not null, and hostfxr passes a NUL-terminated
    // string that lives for the duration of this call; it is read, and
    // copied into the buffer, before returning.
    let bytes = unsafe { CStr::from_ptr(value) }.to_bytes();
    let start = kept.length;
    let end = start + VALUE_HEADER + bytes.len();
    if end > VALUE_BUFFER {
        kept.overflowed = true;
        return;
    }
    let length = u32::try_from(bytes.len()).expect("a value that fits the buffer fits a u32");
    kept.buffer[start] = VALUE_TAG;
    kept.buffer[start + 1..start + 5].copy_from_slice(&key.to_le_bytes());
    kept.buffer[start + 5..start + 9].copy_from_slice(&length.to_le_bytes());
    kept.buffer[start + VALUE_HEADER..end].copy_from_slice(bytes);
    kept.length = end;
}

/// Run the helper over `args` (the library, `exe_dir` and
/// `working_dir`, after the subcommand): set up its private channels
/// (`private_channels`), load the library, call
/// `hostfxr_resolve_sdk2(exe_dir, working_dir, 0, keep)`, and write the
/// values kept and the return code, in the framing `borzoi::sdk_host`
/// reads, on the private answer channel. Returns the process's exit
/// status: 0, or, saying why on the private reason channel, non-zero
/// where the channels, the arguments, the library or the function
/// cannot be had, a key outside 0 to 3 came, a value of key 0 or 3 was
/// null, or the values overran the buffer.
pub fn main(args: Vec<OsString>) -> i32 {
    let (mut answer, mut reason) = match private_channels() {
        Ok(channels) => channels,
        Err(why) => {
            eprintln!("{why}");
            return 5;
        }
    };
    let mut fail = |code: i32, why: &str| {
        let _ = writeln!(reason, "{why}");
        code
    };
    let [library, exe_dir, working_dir] = args.as_slice() else {
        return fail(2, "expected a library, an exe_dir and a working_dir");
    };
    let c = |arg: &OsString| CString::new(arg.as_encoded_bytes().to_vec()).ok();
    let (Some(library), Some(exe_dir), Some(working_dir)) =
        (c(library), c(exe_dir), c(working_dir))
    else {
        return fail(2, "an argument holds a NUL");
    };
    let returned = match call(&library, &exe_dir, &working_dir) {
        Ok(returned) => returned,
        Err(why) => return fail(3, &why),
    };
    let Ok(kept) = KEPT.lock() else {
        return fail(4, "the values kept cannot be read");
    };
    if let Some(key) = kept.unknown_key {
        return fail(4, &format!("hostfxr handed over a value of key {key}"));
    }
    if let Some(key) = kept.null_value {
        return fail(4, &format!("hostfxr handed over a null value of key {key}"));
    }
    if kept.overflowed {
        return fail(
            4,
            &format!("hostfxr's values overran the {VALUE_BUFFER}-byte buffer"),
        );
    }
    let mut out = kept.buffer[..kept.length].to_vec();
    out.push(RETURNED_TAG);
    out.extend(returned.to_le_bytes());
    match answer.write_all(&out) {
        Ok(()) => 0,
        Err(e) => fail(4, &format!("the answer could not be written: {e}")),
    }
}

/// The helper's answer and reason channels: private copies of its
/// standard output and error, closed on exec, after which both standard
/// streams are pointed at `/dev/null`. Nothing the library prints, on
/// either stream, reaches a channel the parent reads.
fn private_channels() -> Result<(File, File), String> {
    // SAFETY: `fcntl(F_DUPFD_CLOEXEC)`, `open` and `dup2` are called on
    // the process's own descriptors 1 and 2 and on a path that is a
    // NUL-terminated literal; each result is checked before use. The two
    // duplicates are fresh descriptors this function alone owns, so each
    // is wrapped in an `OwnedFd` exactly once; `/dev/null`'s descriptor
    // is closed once it is copied onto 1 and 2.
    unsafe {
        let answer = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3);
        let reason = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3);
        if answer < 0 || reason < 0 {
            return Err("the standard streams cannot be copied".to_owned());
        }
        let (answer, reason) = (OwnedFd::from_raw_fd(answer), OwnedFd::from_raw_fd(reason));
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if null < 0 {
            return Err("/dev/null cannot be opened".to_owned());
        }
        let null = OwnedFd::from_raw_fd(null);
        if libc::dup2(null.as_raw_fd(), 1) < 0 || libc::dup2(null.as_raw_fd(), 2) < 0 {
            return Err("the standard streams cannot be pointed at /dev/null".to_owned());
        }
        Ok((File::from(answer), File::from(reason)))
    }
}

/// `hostfxr_resolve_sdk2`'s signature (`hostfxr.cpp`).
type ResolveSdk2 = unsafe extern "C" fn(
    *const libc::c_char,
    *const libc::c_char,
    i32,
    extern "C" fn(i32, *const libc::c_char),
) -> i32;

/// Load `library`, find `hostfxr_resolve_sdk2` in it and call it; or why
/// not.
fn call(library: &CStr, exe_dir: &CStr, working_dir: &CStr) -> Result<i32, String> {
    // SAFETY: `dlopen` and `dlsym` are given NUL-terminated strings that
    // outlive the calls; a null handle or symbol is returned as an error
    // before use, with `dlerror`'s string (null, or NUL-terminated and
    // valid until the next loader call) copied at once. The symbol is
    // the exported `hostfxr_resolve_sdk2`, whose C signature is
    // `ResolveSdk2`; it is called with NUL-terminated strings that
    // outlive the call and a callback of the type it takes. The library
    // is never closed, so nothing it hands out outlives it.
    unsafe {
        let error = || {
            let error = libc::dlerror();
            if error.is_null() {
                "no reason given".to_owned()
            } else {
                CStr::from_ptr(error).to_string_lossy().into_owned()
            }
        };
        let handle = libc::dlopen(library.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if handle.is_null() {
            return Err(format!("dlopen failed: {}", error()));
        }
        let symbol = libc::dlsym(handle, c"hostfxr_resolve_sdk2".as_ptr());
        if symbol.is_null() {
            return Err(format!("dlsym failed: {}", error()));
        }
        let resolve = std::mem::transmute::<*mut libc::c_void, ResolveSdk2>(symbol);
        Ok(resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep))
    }
}
