//! The hostfxr helper: a binary of this build re-run as
//! `borzoi::sdk_host::HELPER_SUBCOMMAND`, which `borzoi::sdk_host::ask_hostfxr`
//! runs as a child. Each binary that can serve as one (`borzoi`, and
//! `borzoi-corpus-diff` and the crate's examples, which include this file)
//! calls [`run_if_asked`] first in its `main`. It is the binaries' alone, so
//! no library caller can load native code into its own process through it,
//! or have its standard streams redirected. Its `unsafe` is the setting up
//! of its private channels, the loading of the library and the call into
//! it, and the callback's read of the string hostfxr hands it.

use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

use borzoi::sdk_host::{HostfxrPath, Recorder};

/// The most bytes of a reason the helper writes: a loader's message can name
/// what the library holds, at any length.
const REASON_LIMIT: usize = 1024;

/// What `hostfxr_resolve_sdk2`'s callback has been handed.
static RECORDER: Mutex<Recorder> = Mutex::new(Recorder::new());

/// `hostfxr_resolve_sdk2_result_fn`: hand the value to [`RECORDER`].
extern "C" fn keep(key: i32, value: *const libc::c_char) {
    let Ok(mut recorder) = RECORDER.lock() else {
        return;
    };
    let value = (!value.is_null()).then(|| {
        // SAFETY: `value` is not null, and hostfxr passes a NUL-terminated
        // string that lives for the duration of this call; the recorder
        // copies what it keeps before returning.
        unsafe { CStr::from_ptr(value) }.to_bytes()
    });
    recorder.record(key, value);
}

/// Where this process was started as the helper (its first argument is
/// `HELPER_SUBCOMMAND`), run as it and exit; otherwise return.
pub fn run_if_asked() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(OsStr::new(borzoi::sdk_host::HELPER_SUBCOMMAND)) {
        std::process::exit(main(args.collect()));
    }
}

/// Run the helper over `args` (the library, `exe_dir` and
/// `working_dir`, after the subcommand): set up its private channels
/// (`private_channels`), load the library, call
/// `hostfxr_resolve_sdk2(exe_dir, working_dir, 0, keep)`, and write the
/// answer [`RECORDER`] encodes on the private answer channel. Returns the
/// process's exit status: 0, or, saying why in at most [`REASON_LIMIT`]
/// bytes on the private reason channel, non-zero where the channels, the
/// arguments, the library or the function cannot be had, or the recorder
/// refuses the answer. Each argument is read through [`HostfxrPath::parse`],
/// as `ask_hostfxr`'s are, and one it refuses is status 2.
fn main(args: Vec<OsString>) -> i32 {
    let (mut answer, mut reason) = match private_channels() {
        Ok(channels) => channels,
        Err(why) => {
            eprintln!("{why}");
            return 5;
        }
    };
    let mut fail = |code: i32, why: &str| {
        let why = why.as_bytes();
        let _ = reason.write_all(&why[..why.len().min(REASON_LIMIT)]);
        code
    };
    let [library, exe_dir, working_dir] = args.as_slice() else {
        return fail(2, "expected a library, an exe_dir and a working_dir");
    };
    let parse = |arg: &OsString| HostfxrPath::parse(arg.as_encoded_bytes());
    let (library, exe_dir, working_dir) = match (parse(library), parse(exe_dir), parse(working_dir))
    {
        (Ok(library), Ok(exe_dir), Ok(working_dir)) => (library, exe_dir, working_dir),
        (Err(why), _, _) | (_, Err(why), _) | (_, _, Err(why)) => {
            return fail(2, &why.to_string());
        }
    };
    let returned = match call(
        library.as_c_str(),
        exe_dir.as_c_str(),
        working_dir.as_c_str(),
    ) {
        Ok(returned) => returned,
        Err(why) => return fail(3, &why),
    };
    let Ok(recorder) = RECORDER.lock() else {
        return fail(4, "the values recorded cannot be read");
    };
    let out = match recorder.finish(returned) {
        Ok(out) => out,
        Err(refusal) => return fail(4, &refusal.to_string()),
    };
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
/// not. The symbol found must be defined in `library` itself: `dlsym`
/// searches the library's dependencies too, so `dladdr` must name a file
/// that is `library` (the same device and inode, which a link to it also
/// is).
fn call(library: &CStr, exe_dir: &CStr, working_dir: &CStr) -> Result<i32, String> {
    // SAFETY: `dlopen` and `dlsym` are given NUL-terminated strings that
    // outlive the calls; a null handle or symbol is returned as an error
    // before use, with `dlerror`'s string (null, or NUL-terminated and
    // valid until the next loader call) copied at once. `dladdr` fills a
    // zeroed `Dl_info`, whose file name is read only where it succeeded and
    // the name is not null. The symbol is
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
        let mut found: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(symbol, &mut found) == 0 || found.dli_fname.is_null() {
            return Err("dladdr names no file defining hostfxr_resolve_sdk2".to_owned());
        }
        let defined_in = OsStr::from_bytes(CStr::from_ptr(found.dli_fname).to_bytes());
        if !same_file(OsStr::from_bytes(library.to_bytes()), defined_in) {
            return Err(format!(
                "hostfxr_resolve_sdk2 is defined in {}, not in the library",
                defined_in.to_string_lossy()
            ));
        }
        let resolve = std::mem::transmute::<*mut libc::c_void, ResolveSdk2>(symbol);
        Ok(resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep))
    }
}

/// Whether `a` and `b` name one file: the same device and inode, read
/// through any links. A path that cannot be read names no file.
fn same_file(a: &OsStr, b: &OsStr) -> bool {
    let metadata = |path| borzoi::observed::Unobserved::SdkHost.metadata(path);
    match (metadata(a), metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}
