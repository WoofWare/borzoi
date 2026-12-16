//! The hostfxr helper: a binary of this build re-run as
//! `borzoi::sdk_host::HELPER_SUBCOMMAND`, which `borzoi::sdk_host::ask_hostfxr`
//! runs as a child. Each binary that can serve as one (`borzoi`, and
//! `borzoi-corpus-diff` and the crate's examples, which include this file)
//! calls [`run_if_asked`] first in its `main`. It is the binaries' alone, so
//! no library caller can load native code into its own process through it,
//! fork it, or have its standard streams redirected. Its `unsafe` is the
//! setting up of its private channels, the loading of the library and the
//! call into it, the callback's read of the string hostfxr hands it, and the
//! server's signal set-up, its forks, its waits for them and its count of its
//! own threads and descriptors.
//!
//! As `borzoi::sdk_host::SERVE_SUBCOMMAND` it is the resident server
//! ([`serve`]): it loads a library once and answers each framed request as
//! the helper would: in its own process for a library
//! `borzoi::sdk_host::answered_in_server` names, and in a fork of itself
//! for every other.

use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

use borzoi::sdk_host::{HostfxrPath, REASON_LIMIT, Recorder};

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
/// `HELPER_SUBCOMMAND`) or the server (`SERVE_SUBCOMMAND`), run as it and
/// exit; otherwise return.
pub fn run_if_asked() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(OsStr::new(borzoi::sdk_host::HELPER_SUBCOMMAND)) {
        std::process::exit(main(args.collect()));
    }
    if first.as_deref() == Some(OsStr::new(borzoi::sdk_host::SERVE_SUBCOMMAND)) {
        std::process::exit(serve(args.collect()));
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

/// Load `library`, find `hostfxr_resolve_sdk2` in it ([`load`]) and call
/// it; or why not.
fn call(library: &CStr, exe_dir: &CStr, working_dir: &CStr) -> Result<i32, String> {
    let resolve = load(library)?;
    // SAFETY: `resolve` is the exported `hostfxr_resolve_sdk2`, whose C
    // signature is `ResolveSdk2`, of a library never closed; it is called
    // with NUL-terminated strings that outlive the call and a callback of
    // the type it takes.
    Ok(unsafe { resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep) })
}

/// Load `library` and find `hostfxr_resolve_sdk2` in it; or why not. The
/// symbol found must be defined in `library` itself: `dlsym` searches the
/// library's dependencies too, so `dladdr` must name a file that is
/// `library` (the same device and inode, which a link to it also is).
fn load(library: &CStr) -> Result<ResolveSdk2, String> {
    // SAFETY: `dlopen` and `dlsym` are given NUL-terminated strings that
    // outlive the calls; a null handle or symbol is returned as an error
    // before use, with `dlerror`'s string (null, or NUL-terminated and
    // valid until the next loader call) copied at once. `dladdr` fills a
    // zeroed `Dl_info`, whose file name is read only where it succeeded and
    // the name is not null. The symbol is the exported
    // `hostfxr_resolve_sdk2`, whose C signature is `ResolveSdk2`. The
    // library is never closed, so the function outlives every call to it.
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
        Ok(std::mem::transmute::<*mut libc::c_void, ResolveSdk2>(
            symbol,
        ))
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

/// Run the resident server over `args` (the library, after the
/// subcommand): [`server::serve`], on macOS and Linux, where it counts its
/// threads; elsewhere a non-zero status.
fn serve(args: Vec<OsString>) -> i32 {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        server::serve(args)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = args;
        eprintln!("the resident hostfxr server does not run on this platform");
        1
    }
}

/// The resident server: everything that forks.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod server {
    use std::ffi::{CStr, OsString};
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    use borzoi::sdk_host::{
        CALL_BOUND, HostfxrPath, REASON_LIMIT, Recorder, Served, answered_in_server,
    };
    use borzoi::spawn::frame;

    use super::{RECORDER, ResolveSdk2, keep, load};

    /// Run the resident server over `args` (the library, after the
    /// subcommand). It sets up its private channels (`serve_channels`), puts
    /// its signals as its calls need them ([`default_signals`]), and loads
    /// the library and checks it as the helper does ([`load`]), its path read
    /// as the helper reads it ([`HostfxrPath::parse`]).
    ///
    /// Then, for each request framed on its private request channel, it
    /// frames one response on its private response channel, and exits 0
    /// when the request channel ends between frames. Otherwise it exits
    /// non-zero, saying why on its private reason channel. For a library
    /// [`answered_in_server`] names, it answers in its own process
    /// ([`answer_here`]), and exits once a call has left it changed; for
    /// every other, in a fork ([`serve_one`]).
    pub(super) fn serve(args: Vec<OsString>) -> i32 {
        let (mut requests, mut responses, mut reasons) = match serve_channels() {
            Ok(channels) => channels,
            Err(why) => {
                eprintln!("{why}");
                return 1;
            }
        };
        let channels = [
            requests.as_raw_fd(),
            responses.as_raw_fd(),
            reasons.as_raw_fd(),
        ];
        let mut fail = |why: &str| {
            let why = why.as_bytes();
            let _ = reasons.write_all(&why[..why.len().min(REASON_LIMIT)]);
            1
        };
        if let Err(why) = default_signals() {
            return fail(&why);
        }
        let library = match args.as_slice() {
            [library] => {
                HostfxrPath::parse(library.as_encoded_bytes()).map_err(|why| why.to_string())
            }
            _ => Err("expected a library".to_owned()),
        };
        let (resolve, here) = match library.and_then(|library| {
            let resolve = load(library.as_c_str())?;
            // The process as the load left it, which each call made here
            // must leave it.
            let here = answered_in_server(&library)
                .then(Footprint::now)
                .transpose()?;
            Ok((resolve, here))
        }) {
            Ok(loaded) => loaded,
            Err(why) => return fail(&why),
        };
        loop {
            let request = match frame::read(&mut requests) {
                Ok(Some(request)) => request,
                Ok(None) => return 0,
                Err(e) => return fail(&format!("the requests cannot be read: {e}")),
            };
            let (response, changed) = match &here {
                Some(loaded) => match answer_here(resolve, &request, loaded) {
                    Ok(response) => (response, None),
                    Err((response, why)) => (response, Some(why)),
                },
                None => match serve_one(resolve, &request, channels) {
                    Ok(response) => (response, None),
                    Err(why) => return fail(&why),
                },
            };
            let written = frame::encode(&response)
                .map_err(|e| e.to_string())
                .and_then(|framed| responses.write_all(&framed).map_err(|e| e.to_string()));
            if let Err(why) = written {
                return fail(&format!("the response cannot be written: {why}"));
            }
            if let Some(why) = changed {
                return fail(&why);
            }
        }
    }

    /// Put `SIGALRM` and `SIGCHLD` at their default dispositions, and unblock
    /// `SIGALRM` in this thread, whatever state the server was started with:
    /// `exec` keeps an ignored disposition and the signal mask, and `std`'s
    /// `Command` passes both on from its caller. Then the timer armed around
    /// each call ends the process it fires in, a fork (which inherits this
    /// thread's mask) or the server, and every fork is the server's to wait
    /// for: an ignored `SIGCHLD` would let the kernel reap it first. A
    /// blocked `SIGCHLD` is left blocked, as it changes no wait. Or why not.
    fn default_signals() -> Result<(), String> {
        // SAFETY: `sigaction` is handed an action, zeroed with its handler
        // `SIG_DFL` and its mask emptied, that outlives each call, and no
        // previous action to write; `pthread_sigmask` a set holding `SIGALRM`
        // alone, and no previous mask to write.
        unsafe {
            let mut default: libc::sigaction = std::mem::zeroed();
            default.sa_sigaction = libc::SIG_DFL;
            libc::sigemptyset(&mut default.sa_mask);
            for signal in [libc::SIGALRM, libc::SIGCHLD] {
                if libc::sigaction(signal, &default, std::ptr::null_mut()) != 0 {
                    return Err(format!(
                        "signal {signal} cannot be put at its default disposition: {}",
                        std::io::Error::last_os_error()
                    ));
                }
            }
            let mut alarm: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut alarm);
            libc::sigaddset(&mut alarm, libc::SIGALRM);
            match libc::pthread_sigmask(libc::SIG_UNBLOCK, &alarm, std::ptr::null_mut()) {
                0 => Ok(()),
                e => Err(format!(
                    "SIGALRM cannot be unblocked: {}",
                    std::io::Error::from_raw_os_error(e)
                )),
            }
        }
    }

    /// Two parts of the server's process a call could leave changed, which a
    /// fresh helper's would not carry: its open descriptors and its threads.
    /// A descriptor left open would, call by call, exhaust the process's
    /// limit, past which hostfxr's directory listings fail and it would
    /// answer that no SDK is installed. It does not see the rest of the
    /// process a call could change: statics, the heap, the working
    /// directory, the environment and signal dispositions. That a verified
    /// hostfxr leaves those as they were is what grading it claims
    /// (`borzoi::sdk_host::verified_hostfxr_versions`).
    #[derive(Debug, PartialEq, Eq)]
    struct Footprint {
        descriptors: Vec<RawFd>,
        threads: usize,
    }

    impl Footprint {
        /// The process's footprint now; or why it cannot be read.
        fn now() -> Result<Footprint, String> {
            Ok(Footprint {
                descriptors: descriptors()?,
                threads: threads()?,
            })
        }
    }

    /// The response to `request`, answered in this process: the recorder
    /// reset, `resolve(exe_dir, working_dir, 0, keep)` called under a timer
    /// that ends the process once [`CALL_BOUND`] has passed, and the answer
    /// [`RECORDER`] encodes, or the reason it gives, as [`serve_one`]'s fork
    /// writes it. A request [`borzoi::sdk_host::parse_request`] refuses is
    /// a reason. An `Err` holds a reason to respond with and why the server
    /// cannot go on: the recorder cannot be had, or the call left the
    /// process's [`Footprint`] other than `loaded`, the footprint the load
    /// left, or it cannot be read.
    fn answer_here(
        resolve: ResolveSdk2,
        request: &[u8],
        loaded: &Footprint,
    ) -> Result<Vec<u8>, (Vec<u8>, String)> {
        use borzoi::sdk_host::{encode_answer, encode_reason};
        let end = |why: String| Err((encode_reason(why.as_bytes()), why));
        let (exe_dir, working_dir) = match borzoi::sdk_host::parse_request(request) {
            Ok(paths) => paths,
            Err(why) => return Ok(encode_reason(why.as_bytes())),
        };
        match RECORDER.lock() {
            Ok(mut recorder) => *recorder = Recorder::new(),
            Err(_) => return end("the values recorded cannot be reset".to_owned()),
        }
        let (exe_dir, working_dir) = (exe_dir.as_c_str(), working_dir.as_c_str());
        // The call's own bound, as a fork's: the timer's `SIGALRM`, at its
        // default disposition, ends the server, whether or not its asker is
        // still there to end it.
        if !arm_call_timer() {
            return end("the call's timer cannot be armed".to_owned());
        }
        // SAFETY: as in `call`: `resolve` is the exported
        // `hostfxr_resolve_sdk2` of a library never closed, called with
        // NUL-terminated strings that outlive the call and a callback of the
        // type it takes; no lock on `RECORDER` is held across it.
        let returned = unsafe { resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep) };
        if !disarm_timer() {
            return end("the call's timer cannot be disarmed".to_owned());
        }
        let out = match RECORDER.lock() {
            Ok(recorder) => match recorder.finish(returned) {
                Ok(out) => encode_answer(Served::InServer, &out),
                Err(refusal) => encode_reason(refusal.to_string().as_bytes()),
            },
            Err(_) => return end("the values recorded cannot be read".to_owned()),
        };
        match Footprint::now() {
            Ok(after) if after == *loaded => Ok(out),
            Ok(after) => end(format!(
                "the call left the server changed: {loaded:?} after the load, {after:?} after the call"
            )),
            Err(why) => end(why),
        }
    }

    /// The server's request, response and reason channels: private copies of
    /// its standard input, output and error, closed on exec, after which all
    /// three standard streams are pointed at `/dev/null`. Nothing the library
    /// prints reaches the response or reason channel, and nothing it reads
    /// takes from the request channel.
    fn serve_channels() -> Result<(File, File, File), String> {
        // SAFETY: as in `private_channels`: `fcntl(F_DUPFD_CLOEXEC)`, `open` and
        // `dup2` act on the process's own descriptors 0 to 2 and on a
        // NUL-terminated literal path, each result is checked before use, and
        // each fresh descriptor is wrapped in an `OwnedFd` exactly once.
        unsafe {
            let requests = libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3);
            let responses = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3);
            let reasons = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3);
            if requests < 0 || responses < 0 || reasons < 0 {
                return Err("the standard streams cannot be copied".to_owned());
            }
            let (requests, responses, reasons) = (
                OwnedFd::from_raw_fd(requests),
                OwnedFd::from_raw_fd(responses),
                OwnedFd::from_raw_fd(reasons),
            );
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
            if null < 0 {
                return Err("/dev/null cannot be opened".to_owned());
            }
            let null = OwnedFd::from_raw_fd(null);
            for stream in 0..=2 {
                if libc::dup2(null.as_raw_fd(), stream) < 0 {
                    return Err("the standard streams cannot be pointed at /dev/null".to_owned());
                }
            }
            Ok((
                File::from(requests),
                File::from(responses),
                File::from(reasons),
            ))
        }
    }

    /// The response to `request`: what a fork of this process writes once it
    /// has called `resolve(exe_dir, working_dir, 0, keep)` ([`in_fork`]), read
    /// to its end and forwarded where the fork exits with status 0; or a
    /// reason, naming the signal that ended the fork where one did. It forks only while this process runs a single thread, as a
    /// fork of a process running more could hold a lock another thread held.
    /// A request [`borzoi::sdk_host::parse_request`] refuses is a reason. An
    /// `Err` is why the server cannot go on: a fork it cannot wait for.
    fn serve_one(
        resolve: ResolveSdk2,
        request: &[u8],
        channels: [RawFd; 3],
    ) -> Result<Vec<u8>, String> {
        use borzoi::sdk_host::encode_reason;
        let reason = |why: &str| Ok(encode_reason(why.as_bytes()));
        let (exe_dir, working_dir) = match borzoi::sdk_host::parse_request(request) {
            Ok(paths) => paths,
            Err(why) => return reason(&why),
        };
        match threads() {
            Ok(1) => {}
            Ok(n) => return reason(&format!("the server runs {n} threads, so it does not fork")),
            Err(why) => return reason(&why),
        }
        let mut ends = [0; 2];
        // SAFETY: `pipe` fills the two-element array it is handed; both ends
        // are this function's, wrapped in an `OwnedFd` once each, and `fork`
        // runs while this process has the one thread `threads` counted, so the
        // fork's copy of the process holds no lock another thread held.
        let (read_end, write_end, pid) = unsafe {
            if libc::pipe(ends.as_mut_ptr()) < 0 {
                return reason("no pipe for the call's answer");
            }
            let (read_end, write_end) =
                (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]));
            (read_end, write_end, libc::fork())
        };
        if pid < 0 {
            return reason("the server cannot fork");
        }
        if pid == 0 {
            in_fork(
                resolve,
                exe_dir.as_c_str(),
                working_dir.as_c_str(),
                write_end,
                read_end,
                channels,
            );
        }
        drop(write_end);
        let mut out = Vec::new();
        let read = File::from(read_end).read_to_end(&mut out);
        let status = wait(pid)?;
        if let Err(e) = read {
            return reason(&format!("the call's answer cannot be read: {e}"));
        }
        if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
            Ok(out)
        } else if libc::WIFSIGNALED(status) {
            reason(&format!(
                "the call's process was ended by signal {}",
                libc::WTERMSIG(status)
            ))
        } else {
            reason(&format!("the call's process ended with status {status:#x}"))
        }
    }

    /// In the fork: close the server's channels and the pipe's read end, so
    /// that only the pipe's write end is open past the standard streams; arm
    /// its timer ([`arm_call_timer`]); call `resolve(exe_dir, working_dir, 0,
    /// keep)`; write the framed answer [`RECORDER`] encodes (or why there is
    /// none) on the pipe; and exit.
    fn in_fork(
        resolve: ResolveSdk2,
        exe_dir: &CStr,
        working_dir: &CStr,
        write_end: OwnedFd,
        read_end: OwnedFd,
        channels: [RawFd; 3],
    ) -> ! {
        use borzoi::sdk_host::{encode_answer, encode_reason};
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(read_end);
            for channel in channels {
                // SAFETY: the server's channels are open descriptors of this
                // process, closed here once; the fork never returns to the code
                // that owns them.
                unsafe { libc::close(channel) };
            }
            if !arm_call_timer() {
                return false;
            }
            // SAFETY: as in `call`: `resolve` is the exported
            // `hostfxr_resolve_sdk2` of a library never closed, called with
            // NUL-terminated strings that outlive the call and a callback of
            // the type it takes.
            let returned = unsafe { resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep) };
            let out = match RECORDER.lock() {
                Ok(recorder) => match recorder.finish(returned) {
                    Ok(out) => encode_answer(Served::InFork, &out),
                    Err(refusal) => encode_reason(refusal.to_string().as_bytes()),
                },
                Err(_) => encode_reason(b"the values recorded cannot be read"),
            };
            File::from(write_end).write_all(&out).is_ok()
        }));
        let status = if matches!(answer, Ok(true)) { 0 } else { 1 };
        // SAFETY: `_exit` ends the fork at once, running none of the handlers
        // the server's process registered.
        unsafe { libc::_exit(status) }
    }

    /// Arm a real-time timer whose `SIGALRM` comes once [`CALL_BOUND`] has
    /// passed, and, at the default disposition [`default_signals`] put it
    /// at, ends this process. Whether it was armed.
    fn arm_call_timer() -> bool {
        set_timer(CALL_BOUND.as_secs(), CALL_BOUND.subsec_micros())
    }

    /// Disarm the real-time timer. Whether it was disarmed.
    fn disarm_timer() -> bool {
        set_timer(0, 0)
    }

    /// Set the real-time timer to fire once, `seconds` and `micros` from
    /// now; both zero disarm it. Whether it was set.
    fn set_timer(seconds: u64, micros: u32) -> bool {
        let timer = libc::itimerval {
            it_interval: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            it_value: libc::timeval {
                tv_sec: seconds as libc::time_t,
                tv_usec: micros as libc::suseconds_t,
            },
        };
        // SAFETY: `setitimer` sets this process's own real-time timer from a
        // value that outlives the call.
        unsafe { libc::setitimer(libc::ITIMER_REAL, &timer, std::ptr::null_mut()) == 0 }
    }

    /// Wait for the fork `pid` to end, and return its wait status; or why it
    /// cannot be waited for.
    fn wait(pid: libc::pid_t) -> Result<libc::c_int, String> {
        loop {
            let mut status = 0;
            // SAFETY: `waitpid` on this process's own fork, with a status it
            // may write to.
            if unsafe { libc::waitpid(pid, &mut status, 0) } == pid {
                return Ok(status);
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(format!("the call's process cannot be waited for: {e}"));
            }
        }
    }

    /// This process's open descriptors, in order; or why they cannot be
    /// read.
    #[cfg(target_os = "macos")]
    fn descriptors() -> Result<Vec<RawFd>, String> {
        let entry = std::mem::size_of::<libc::proc_fdinfo>();
        let mut capacity = 64;
        // A list that fills the buffer may have been cut short: read it
        // again into one twice the size, up to a million descriptors.
        while capacity <= 1 << 20 {
            let mut buffer: Vec<libc::proc_fdinfo> = Vec::with_capacity(capacity);
            let bytes = libc::c_int::try_from(capacity * entry)
                .map_err(|_| "the descriptor buffer is too large".to_owned())?;
            // SAFETY: `proc_pidinfo` writes at most `bytes` bytes, whole
            // `proc_fdinfo` records, into `buffer`'s spare capacity, which
            // holds exactly that many; only the records it reports writing
            // are read.
            let written = unsafe {
                libc::proc_pidinfo(
                    libc::getpid(),
                    libc::PROC_PIDLISTFDS,
                    0,
                    buffer.as_mut_ptr().cast(),
                    bytes,
                )
            };
            let Ok(written) = usize::try_from(written) else {
                return Err("the server's descriptors cannot be listed".to_owned());
            };
            let records = written / entry;
            if written == 0 || written % entry != 0 || records > capacity {
                return Err("the server's descriptors cannot be listed".to_owned());
            }
            if records < capacity {
                // SAFETY: `proc_pidinfo` wrote `records` whole records.
                unsafe { buffer.set_len(records) };
                let mut descriptors: Vec<RawFd> = buffer.iter().map(|info| info.proc_fd).collect();
                descriptors.sort_unstable();
                return Ok(descriptors);
            }
            capacity *= 2;
        }
        Err("the server holds too many descriptors to list".to_owned())
    }

    /// This process's open descriptors, in order; or why they cannot be
    /// read. The listing's own descriptor is among them, in the same place
    /// each time the rest are unchanged.
    #[cfg(target_os = "linux")]
    fn descriptors() -> Result<Vec<RawFd>, String> {
        let entries = borzoi::observed::Unobserved::SdkHost
            .read_dir("/proc/self/fd")
            .map_err(|e| format!("the server's descriptors cannot be listed: {e}"))?;
        let mut descriptors = Vec::new();
        for entry in entries {
            let entry =
                entry.map_err(|e| format!("the server's descriptors cannot be listed: {e}"))?;
            let fd = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok())
                .ok_or_else(|| "the server's descriptors cannot be listed".to_owned())?;
            descriptors.push(fd);
        }
        descriptors.sort_unstable();
        Ok(descriptors)
    }

    /// How many threads this process runs; or why that cannot be read.
    #[cfg(target_os = "macos")]
    fn threads() -> Result<usize, String> {
        // SAFETY: `proc_pidinfo` writes at most the size it is told into a
        // zeroed `proc_taskinfo`, whose fields are read only where it wrote the
        // whole of it.
        unsafe {
            let mut info: libc::proc_taskinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
            let written = libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast(),
                size,
            );
            if written != size {
                return Err("the server's threads cannot be counted".to_owned());
            }
            usize::try_from(info.pti_threadnum).map_err(|_| "a negative thread count".to_owned())
        }
    }

    /// How many threads this process runs; or why that cannot be read.
    #[cfg(target_os = "linux")]
    fn threads() -> Result<usize, String> {
        let tasks = borzoi::observed::Unobserved::SdkHost
            .read_dir("/proc/self/task")
            .map_err(|e| format!("the server's threads cannot be counted: {e}"))?;
        let mut count = 0;
        for task in tasks {
            task.map_err(|e| format!("the server's threads cannot be counted: {e}"))?;
            count += 1;
        }
        Ok(count)
    }
}
