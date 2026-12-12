//! The hostfxr helper: a binary of this build re-run as
//! `borzoi::sdk_host::HELPER_SUBCOMMAND`, which `borzoi::sdk_host::ask_hostfxr`
//! runs as a child. Each binary that can serve as one (`borzoi`, and
//! `borzoi-corpus-diff` and the crate's examples, which include this file)
//! calls [`run_if_asked`] first in its `main`. It is the binaries' alone, so
//! no library caller can load native code into its own process through it,
//! fork it, or have its standard streams redirected. Its `unsafe` is the
//! setting up of its private channels, the loading of the library and the
//! call into it, the callback's read of the string hostfxr hands it, and the
//! server's forks, its waits for them and its count of its own threads.
//!
//! As `borzoi::sdk_host::SERVE_SUBCOMMAND` it is the resident server
//! ([`serve`]): it loads a library once and answers each framed request in
//! a fork of itself, as the helper would.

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
/// refuses the answer.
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
        (Err(why), _, _) | (_, Err(why), _) | (_, _, Err(why)) => return fail(2, &why),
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
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::time::{Duration, Instant};

    use borzoi::sdk_host::{CALL_BOUND, HostfxrPath, REASON_LIMIT};

    /// How long past its bound a fork's own timer ends it: the server kills it
    /// at the bound, so the timer is for a fork whose server is gone.
    const FORK_GRACE: Duration = Duration::from_secs(1);

    use super::{RECORDER, ResolveSdk2, keep, load};

    /// Run the resident server over `args` (the library, after the
    /// subcommand). It sets up its private channels (`serve_channels`) and
    /// resets `SIGCHLD` to its default, so a `SIGCHLD` ignored by whatever
    /// spawned it does not have its forks reaped unseen. It loads the library
    /// and checks it as the helper does ([`load`]), its path read as the
    /// helper reads it ([`HostfxrPath::parse`]).
    ///
    /// Then, for each request framed on its private request channel, it frames
    /// one response on its private response channel ([`serve_one`]), and exits
    /// 0 when the request channel ends. Otherwise it exits non-zero, saying
    /// why on its private reason channel where the library cannot be had.
    pub(super) fn serve(args: Vec<OsString>) -> i32 {
        use borzoi::spawn::frame;
        let (mut requests, mut responses, mut reasons) = match serve_channels() {
            Ok(channels) => channels,
            Err(why) => {
                eprintln!("{why}");
                return 1;
            }
        };
        // SAFETY: `signal` sets this single-threaded process's disposition of
        // `SIGCHLD` to its default, so its forks stay its own to reap.
        unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
        let mut fail = |code: i32, why: &str| {
            let why = why.as_bytes();
            let _ = reasons.write_all(&why[..why.len().min(REASON_LIMIT)]);
            code
        };
        let loaded = match args.as_slice() {
            [library] => HostfxrPath::parse(library.as_encoded_bytes())
                .and_then(|library| load(library.as_c_str())),
            _ => Err("expected a library".to_owned()),
        };
        let resolve = match loaded {
            Ok(resolve) => resolve,
            Err(why) => return fail(1, &why),
        };
        let channels = [
            requests.as_raw_fd(),
            responses.as_raw_fd(),
            reasons.as_raw_fd(),
        ];
        loop {
            let request = match frame::read(&mut requests) {
                Ok(Some(request)) => request,
                Ok(None) => return 0,
                Err(_) => return 1,
            };
            let response = serve_one(resolve, &request, channels);
            let written = frame::encode(&response)
                .ok()
                .is_some_and(|framed| responses.write_all(&framed).is_ok());
            if !written {
                return 1;
            }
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

    /// The response to `request`: the framed answer a fork of this process
    /// gives by calling `resolve(exe_dir, working_dir, 0, keep)` ([`in_fork`]),
    /// or a reason. It forks only while this process runs a single thread, as
    /// a fork of a process running more could hold a lock another thread held,
    /// and waits for the fork under [`CALL_BOUND`], killing it past the bound.
    /// A path [`HostfxrPath::parse`] refuses is a reason, as `ask_hostfxr`
    /// refuses it.
    fn serve_one(resolve: ResolveSdk2, request: &[u8], channels: [RawFd; 3]) -> Vec<u8> {
        use borzoi::sdk_host::encode_reason;
        let reason = |why: &str| encode_reason(why.as_bytes());
        let (exe_dir, working_dir) = match borzoi::sdk_host::parse_request(request) {
            Ok(paths) => paths,
            Err(why) => return reason(&why),
        };
        let (exe_dir, working_dir) =
            match (HostfxrPath::parse(exe_dir), HostfxrPath::parse(working_dir)) {
                (Ok(exe_dir), Ok(working_dir)) => (exe_dir, working_dir),
                (Err(why), _) | (_, Err(why)) => return reason(&why),
            };
        let until = Instant::now() + CALL_BOUND;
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
        collect(pid, read_end, until)
    }

    /// In the fork: arm its own timer ([`end_at`]), so it ends even where the
    /// server is gone; call
    /// `resolve(exe_dir, working_dir, 0, keep)`; write the framed answer
    /// [`RECORDER`] encodes (or why there is none) on the pipe; and exit.
    fn in_fork(
        resolve: ResolveSdk2,
        exe_dir: &CStr,
        working_dir: &CStr,
        write_end: OwnedFd,
        read_end: OwnedFd,
        channels: [RawFd; 3],
    ) -> ! {
        use borzoi::sdk_host::{encode_answer, encode_reason};
        if !end_at(CALL_BOUND + FORK_GRACE) {
            // SAFETY: as below.
            unsafe { libc::_exit(1) }
        }
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(read_end);
            for channel in channels {
                // SAFETY: the server's channels are open descriptors of this
                // process, closed here once; the fork never returns to the code
                // that owns them.
                unsafe { libc::close(channel) };
            }
            // SAFETY: as in `call`: `resolve` is the exported
            // `hostfxr_resolve_sdk2` of a library never closed, called with
            // NUL-terminated strings that outlive the call and a callback of
            // the type it takes.
            let returned = unsafe { resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep) };
            let out = match RECORDER.lock() {
                Ok(recorder) => match recorder.finish(returned) {
                    Ok(out) => encode_answer(&out)
                        .unwrap_or_else(|| encode_reason(b"the answer is longer than any answer")),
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

    /// Arm a real-time timer that ends this process at `bound`: `SIGALRM` at
    /// its default action (to end the process), unblocked, whatever the
    /// server inherited, and delivered once `bound` has passed. Whether it
    /// was armed.
    fn end_at(bound: Duration) -> bool {
        let micros = bound.as_micros().max(1);
        let timer = libc::itimerval {
            it_interval: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            it_value: libc::timeval {
                tv_sec: libc::time_t::try_from(micros / 1_000_000).unwrap_or(libc::time_t::MAX),
                tv_usec: (micros % 1_000_000) as libc::suseconds_t,
            },
        };
        // SAFETY: `signal`, `sigemptyset`, `sigaddset`, `sigprocmask` and
        // `setitimer` act on this process's own signal state, on a set this
        // function owns, and on a timer value that outlives the call.
        unsafe {
            let mut alarm: libc::sigset_t = std::mem::zeroed();
            libc::signal(libc::SIGALRM, libc::SIG_DFL) != libc::SIG_ERR
                && libc::sigemptyset(&mut alarm) == 0
                && libc::sigaddset(&mut alarm, libc::SIGALRM) == 0
                && libc::sigprocmask(libc::SIG_UNBLOCK, &alarm, std::ptr::null_mut()) == 0
                && libc::setitimer(libc::ITIMER_REAL, &timer, std::ptr::null_mut()) == 0
        }
    }

    /// The fork `pid`'s output on `read_end`, once it has exited with status 0;
    /// or a reason. Both the reading and the wait end at `until`, the call's
    /// bound, past which the fork is killed.
    fn collect(pid: libc::pid_t, read_end: OwnedFd, until: Instant) -> Vec<u8> {
        use borzoi::sdk_host::{RESPONSE_LIMIT, encode_reason};
        let mut out = Vec::new();
        let mut failed = None;
        let mut buffer = [0u8; 4096];
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                failed = Some(format!("the call ran past its {CALL_BOUND:?} bound"));
                break;
            }
            let mut poll = libc::pollfd {
                fd: read_end.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let wait = i32::try_from(left.as_millis().saturating_add(1)).unwrap_or(i32::MAX);
            // SAFETY: `poll` is handed one `pollfd` it may write to, and `read`
            // a buffer of the length it is told, both on the pipe's open read
            // end.
            let read = unsafe {
                if libc::poll(&mut poll, 1, wait) <= 0 {
                    continue;
                }
                libc::read(
                    read_end.as_raw_fd(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            };
            match read {
                0 => break,
                n if n > 0 => {
                    out.extend_from_slice(&buffer[..n as usize]);
                    if out.len() > RESPONSE_LIMIT {
                        failed = Some(format!("the call's answer ran past {RESPONSE_LIMIT} bytes"));
                        break;
                    }
                }
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                _ => {
                    failed = Some(format!(
                        "the call's answer cannot be read: {}",
                        std::io::Error::last_os_error()
                    ));
                    break;
                }
            }
        }
        drop(read_end);
        let waited = match failed {
            Some(_) => Waited::Running,
            None => wait_until(pid, until),
        };
        let status = match waited {
            Waited::Exited(status) => status,
            Waited::Running => {
                // SAFETY: `pid` is this process's own fork, which `waitpid` has
                // not reported gone; it is killed and then reaped once.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    reap(pid);
                }
                let why =
                    failed.unwrap_or_else(|| format!("the call ran past its {CALL_BOUND:?} bound"));
                return encode_reason(format!("{why}; killed it").as_bytes());
            }
            Waited::Lost(e) => {
                return encode_reason(
                    format!("the call's process cannot be waited for: {e}").as_bytes(),
                );
            }
        };
        if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
            out
        } else {
            encode_reason(format!("the call's process ended with status {status:#x}").as_bytes())
        }
    }

    /// What waiting for a fork found.
    enum Waited {
        /// It exited, with this wait status, and is reaped.
        Exited(libc::c_int),
        /// It is still running.
        Running,
        /// `waitpid` cannot wait for it: it is no longer this process's
        /// child, so its process id is no longer known to be its.
        Lost(std::io::Error),
    }

    /// Wait for `pid` until it exits or `until` passes.
    fn wait_until(pid: libc::pid_t, until: Instant) -> Waited {
        loop {
            let mut status = 0;
            // SAFETY: `waitpid` on this process's own fork, with a status it may
            // write to.
            match unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } {
                0 => {}
                reaped if reaped == pid => return Waited::Exited(status),
                _ => {
                    let e = std::io::Error::last_os_error();
                    if e.kind() != std::io::ErrorKind::Interrupted {
                        return Waited::Lost(e);
                    }
                }
            }
            if Instant::now() >= until {
                return Waited::Running;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Reap `pid`, waiting for it (#1462).
    ///
    /// # Safety
    ///
    /// `pid` is this process's own fork, not yet reaped.
    unsafe fn reap(pid: libc::pid_t) {
        let mut status = 0;
        // SAFETY: the caller's.
        while unsafe { libc::waitpid(pid, &mut status, 0) } < 0
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
        {}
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
