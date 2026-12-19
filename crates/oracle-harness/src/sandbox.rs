//! A child process confined to an explicit set of reads and programs, on
//! macOS.
//!
//! The oracle answer cache (`docs/oracle-answer-cache-plan.md`) keys an
//! oracle's answer by everything the oracle read. A trace of what one read is
//! evidence, not proof, so the cached oracle runs under `sandbox-exec` with a
//! [`Policy`] naming what it may read and run, and dies on anything else.
//!
//! What a policy grants a path is decided by its deepest entry that covers the
//! path ([`Policy::permits`]): a [`tree`](Policy::tree) covers everything at
//! or under it, a [`carve_out`](Policy::carve_out) withholds everything at or
//! under it, and the other entries cover their one path. At equal depth a
//! grant beats a carve-out. [`Policy::profile`] renders the policy so the
//! sandbox decides the same, and `tests/sandbox.rs` holds the real sandbox to
//! [`Policy::permits`] over generated policies.
//!
//! What that rests on, each fact pinned by a test there:
//!
//! - Of the rules that match an access, the sandbox applies the last.
//! - It judges a path by where it resolves. A symlink needs its own node and
//!   its target granted; a firmlinked spelling (`/System/Volumes/Data/…`) or
//!   a name in another case is judged as the path it names ([`judged`]).
//! - An access to an existing path the policy does not grant kills the
//!   process that makes it. A probe of a path that does not exist answers
//!   `ENOENT` unjudged, so an input that is a file's absence becomes a kill
//!   once the file exists. A rule matches by spelling, so one written while
//!   its path does not exist applies once the path does.
//! - The kill is of the process that makes the access. A parent that runs the
//!   killed process as a child sees only that child die, and may go on.
//! - A descriptor the child was handed that cannot read (a stream redirected
//!   to a file for writing) is judged by its file's path, and `bash` inspects
//!   its standard streams as it starts. So a child gets streams of the
//!   sandbox's own, never the parent's.
//!
//! A sandbox starts a child only through a call that holds the child for its
//! whole life, so a child never outlives its directory or gets other streams:
//! [`Sandbox::run`], which waits for it, and [`Sandbox::batch_child`], whose
//! driver owns the sandbox and kills its child before the sandbox goes.
//!
//! A firmlink puts the data volume's mutable directories (`/usr/local`,
//! `/System/Library/Caches`, …) under system trees a policy grants whole;
//! [`Policy::carve_out_firmlinks`] withholds each.
//!
//! Writes, the network and inter-process communication are not confined: a
//! policy speaks only of reads and of the programs a child may start.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use crate::{BatchChild, BoundedCommand, ChildFailure};

/// The program that applies a profile and then starts the confined child.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The list of firmlinks macOS reads at boot: each line a path on the system
/// volume, a tab, and the data-volume directory it names.
const FIRMLINKS: &str = "/usr/share/firmlinks";

/// What a confined process does to a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Read its contents (and its metadata): open a file, list a directory.
    Read,
    /// Read only its metadata: whether it exists, its kind, its size.
    Stat,
}

/// What an entry of a [`Policy`] says about the paths it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grant {
    /// Every path at or under the entry may be read.
    Tree,
    /// The entry's path may be read.
    File,
    /// The entry's path's metadata may be read.
    Stat,
    /// The entry's path may be read and started as a program.
    Program,
    /// No path at or under the entry may be read, unless a deeper entry
    /// grants it.
    CarveOut,
}

#[derive(Clone, Debug)]
struct Rule {
    path: PathBuf,
    grant: Grant,
}

impl Rule {
    fn depth(&self) -> usize {
        self.path.components().count()
    }

    fn covers(&self, path: &Path, access: Access) -> bool {
        match self.grant {
            Grant::Tree | Grant::CarveOut => path.starts_with(&self.path),
            Grant::File | Grant::Program => path == self.path,
            Grant::Stat => access == Access::Stat && path == self.path,
        }
    }

    fn grants(&self) -> bool {
        self.grant != Grant::CarveOut
    }
}

/// What a sandboxed child may read and start. Built entry by entry; each
/// entry's path is checked as it is added ([`PolicyError`]).
#[derive(Clone, Debug, Default)]
pub struct Policy {
    rules: Vec<Rule>,
}

/// Why a path cannot be an entry of a [`Policy`].
#[derive(Debug)]
pub enum PolicyError {
    /// Not valid UTF-8, or holds a `"`, a `\` or a control character, which a
    /// profile's string cannot carry as it is.
    Unquotable(PathBuf),
    /// Does not start at `/`.
    NotAbsolute(PathBuf),
    /// Holds an empty, `.` or `..` component, or ends in `/`: the sandbox
    /// compares spellings, so the entry must be spelt as a path resolves.
    NotNormal(PathBuf),
    /// Does not exist. A path that does not exist is never judged, so an
    /// entry for one would only let it be read once it appears.
    Missing(PathBuf, std::io::Error),
    /// Exists, but could not be opened to learn how the sandbox spells it.
    Uninspectable(PathBuf, std::io::Error),
    /// Is not spelt as the sandbox judges it ([`judged`]): through a link, a
    /// firmlink or another case, the entry would match nothing. A tree, a
    /// program and a carve-out are judged as what they resolve to, so must
    /// not be links; a file and a stat may name a link node, judged as the
    /// node.
    NotAsJudged {
        /// The entry as given.
        path: PathBuf,
        /// How the sandbox spells it.
        judged: PathBuf,
    },
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::Unquotable(p) => write!(
                f,
                "{p:?} cannot be written in a sandbox profile (not UTF-8, or a quote, backslash or control character)"
            ),
            PolicyError::NotAbsolute(p) => write!(f, "{p:?} is not absolute"),
            PolicyError::NotNormal(p) => write!(
                f,
                "{p:?} is not spelt as it resolves (an empty, `.` or `..` component, or a trailing `/`)"
            ),
            PolicyError::Missing(p, e) => write!(f, "{p:?} does not exist: {e}"),
            PolicyError::Uninspectable(p, e) => write!(f, "{p:?} cannot be opened: {e}"),
            PolicyError::NotAsJudged { path, judged } => write!(
                f,
                "{path:?} is not spelt as the sandbox judges it, {judged:?}"
            ),
        }
    }
}

impl std::error::Error for PolicyError {}

/// `path`, checked for a [`Policy`] entry of kind `grant`.
fn checked(path: &Path, grant: Grant) -> Result<PathBuf, PolicyError> {
    let owned = spelt(path)?;
    std::fs::symlink_metadata(path).map_err(|e| PolicyError::Missing(owned.clone(), e))?;
    let node = matches!(grant, Grant::File | Grant::Stat);
    let judged = spelling(path, node).map_err(|e| PolicyError::Uninspectable(owned.clone(), e))?;
    if judged != path {
        return Err(PolicyError::NotAsJudged {
            path: owned,
            judged,
        });
    }
    Ok(owned)
}

/// `path`, checked to be one a profile can carry and spelt in normal form,
/// whether or not it exists.
fn spelt(path: &Path) -> Result<PathBuf, PolicyError> {
    let owned = || path.to_path_buf();
    let text = path
        .to_str()
        .filter(|s| !s.chars().any(|c| c == '"' || c == '\\' || c.is_control()))
        .ok_or_else(|| PolicyError::Unquotable(owned()))?;
    let Some(rest) = text.strip_prefix('/') else {
        return Err(PolicyError::NotAbsolute(owned()));
    };
    if !rest.is_empty()
        && rest
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(PolicyError::NotNormal(owned()));
    }
    Ok(owned())
}

/// How the sandbox spells the existing path `path`: what it resolves to,
/// through every link, firmlink and case-insensitive name, as the kernel
/// reports it. `std::fs::canonicalize` keeps a firmlinked spelling
/// (`/System/Volumes/Data/Users`) and a name's case as given; this does not.
pub fn judged(path: &Path) -> io::Result<PathBuf> {
    spelling(path, false)
}

/// [`judged`], or with `node` the spelling of `path`'s own node, a link
/// itself rather than what it names.
#[cfg(target_os = "macos")]
fn spelling(path: &Path, node: bool) -> io::Result<PathBuf> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    // `O_EVTONLY` reads nothing and `O_NONBLOCK` keeps a FIFO from waiting
    // for a writer; `O_SYMLINK` opens a link itself.
    let flags = libc::O_EVTONLY
        | libc::O_NONBLOCK
        | libc::O_CLOEXEC
        | if node { libc::O_SYMLINK } else { 0 };
    // SAFETY: `c_path` is a NUL-terminated string that outlives the call.
    let fd = unsafe { libc::open(c_path.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just opened and is owned here alone.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `F_GETPATH` writes at most `PATH_MAX` bytes, NUL included.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf.truncate(len);
    Ok(PathBuf::from(OsString::from_vec(buf)))
}

/// Off macOS there is no sandbox to judge a path; the resolved path stands in,
/// so that a policy can still be built and its model checked.
#[cfg(not(target_os = "macos"))]
fn spelling(path: &Path, node: bool) -> io::Result<PathBuf> {
    match (node, path.parent(), path.file_name()) {
        (true, Some(parent), Some(name)) => Ok(std::fs::canonicalize(parent)?.join(name)),
        _ => std::fs::canonicalize(path),
    }
}

impl Policy {
    /// The policy that grants nothing.
    pub fn new() -> Self {
        Policy::default()
    }

    fn with(mut self, path: impl AsRef<Path>, grant: Grant) -> Result<Self, PolicyError> {
        let path = checked(path.as_ref(), grant)?;
        self.rules.push(Rule { path, grant });
        Ok(self)
    }

    /// Grant every path at or under `dir`.
    pub fn tree(self, dir: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(dir, Grant::Tree)
    }

    /// Grant `path` itself (a file, a directory's listing, a link node).
    pub fn file(self, path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(path, Grant::File)
    }

    /// Grant `path`'s metadata only.
    pub fn stat(self, path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(path, Grant::Stat)
    }

    /// Grant `path` as a program: it may be read and started.
    pub fn program(self, path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(path, Grant::Program)
    }

    /// Withhold every path at or under `dir` that no deeper entry grants.
    pub fn carve_out(self, dir: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(dir, Grant::CarveOut)
    }

    /// [`Self::carve_out`] each firmlink of this machine
    /// (`/usr/share/firmlinks`). One that exists is checked as any entry is;
    /// one that does not is carved out as spelt, so that it is withheld if it
    /// appears. Refused if whether one exists cannot be told.
    pub fn carve_out_firmlinks(self) -> Result<Self, PolicyError> {
        let list = std::fs::read_to_string(FIRMLINKS)
            .map_err(|e| PolicyError::Missing(PathBuf::from(FIRMLINKS), e))?;
        let mut policy = self;
        for line in list.lines().filter(|l| !l.trim().is_empty()) {
            let link = line.split('\t').next().unwrap_or(line);
            let exists = Path::new(link)
                .try_exists()
                .map_err(|e| PolicyError::Uninspectable(PathBuf::from(link), e))?;
            if exists {
                policy = policy.carve_out(link)?;
            } else {
                let path = spelt(Path::new(link))?;
                policy.rules.push(Rule {
                    path,
                    grant: Grant::CarveOut,
                });
            }
        }
        Ok(policy)
    }

    /// Whether a child under this policy may make `access` to the resolved
    /// path `path` and live: its deepest covering entry grants it.
    pub fn permits(&self, path: &Path, access: Access) -> bool {
        self.rules
            .iter()
            .filter(|r| r.covers(path, access))
            .max_by_key(|r| (r.depth(), r.grants()))
            .is_some_and(Rule::grants)
    }

    /// Whether a child under this policy may start `program`.
    pub fn may_start(&self, program: &Path) -> bool {
        self.rules
            .iter()
            .any(|r| r.grant == Grant::Program && r.path == program)
    }

    /// The `sandbox-exec` profile that enforces this policy: every read and
    /// every start of a program killed, then each entry's rule, shallowest
    /// first and a carve-out before a grant at its own depth. The sandbox
    /// applies the last rule that matches an access, so the deepest covering
    /// entry decides, as [`Self::permits`] says.
    pub fn profile(&self) -> String {
        let mut rules: Vec<&Rule> = self.rules.iter().collect();
        rules.sort_by_key(|r| (r.depth(), r.grants()));
        let mut profile = String::from(
            "(version 1)\n\
             (allow default)\n\
             (deny file-read* (with send-signal SIGKILL))\n\
             (deny process-exec (with send-signal SIGKILL))\n",
        );
        for rule in rules {
            // `checked` admitted only UTF-8 with no quote, backslash or
            // control character.
            let path = rule.path.to_str().expect("a checked entry is UTF-8");
            let line = match rule.grant {
                Grant::Tree => format!("(allow file-read* (subpath \"{path}\"))\n"),
                Grant::File => format!("(allow file-read* (literal \"{path}\"))\n"),
                Grant::Stat => format!("(allow file-read-metadata (literal \"{path}\"))\n"),
                Grant::Program => format!(
                    "(allow file-read* (literal \"{path}\"))\n(allow process-exec (literal \"{path}\"))\n"
                ),
                Grant::CarveOut => {
                    format!("(deny file-read* (with send-signal SIGKILL) (subpath \"{path}\"))\n")
                }
            };
            profile.push_str(&line);
        }
        profile
    }
}

/// Why a [`Sandbox`] cannot be made, or cannot start a program.
#[derive(Debug)]
pub enum SandboxError {
    /// This machine has no `sandbox-exec`: it is not macOS.
    Unavailable,
    /// An entry the sandbox adds for itself was refused.
    Policy(PolicyError),
    /// Whether `sandbox-exec` exists could not be told, or the sandbox's or a
    /// child's directory could not be made.
    Io(std::io::Error),
    /// The environment names a variable the sandbox sets itself.
    Reserved(OsString),
    /// The program is not one the policy lets the child start.
    NotAProgram(PathBuf),
    /// The child could not be started, or did not finish in its time.
    Child(ChildFailure),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SandboxError::Unavailable => write!(f, "no {SANDBOX_EXEC}: the sandbox is macOS's"),
            SandboxError::Policy(e) => write!(f, "a child's own directory: {e}"),
            SandboxError::Io(e) => {
                write!(
                    f,
                    "inspecting {SANDBOX_EXEC}, or making the sandbox's or a child's directory: {e}"
                )
            }
            SandboxError::Reserved(name) => {
                write!(f, "{name:?} is the sandbox's to set, not the caller's")
            }
            SandboxError::NotAProgram(p) => {
                write!(f, "{p:?} is not a program the policy lets the child start")
            }
            SandboxError::Child(e) => write!(f, "the sandboxed child: {e}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Variables the sandbox sets in each child itself.
const RESERVED: &[&str] = &["TMPDIR"];

/// Starts children under one [`Policy`], each in a directory of its own,
/// `<root>/<n>`, that the sandbox makes empty for it: its working directory
/// is `<n>/cwd`, its `TMPDIR` `<n>/tmp`, and its environment exactly the one
/// the sandbox was made with and that `TMPDIR`. Each child's profile grants
/// it that directory and no other child's, so what one child leaves behind
/// no later child can read. The directories go when the sandbox is dropped.
pub struct Sandbox {
    policy: Policy,
    environment: Vec<(OsString, OsString)>,
    /// Holds the sandbox's own directory for the sandbox's life.
    _own: tempfile::TempDir,
    /// That directory's path as the sandbox judges it.
    root: PathBuf,
    /// How many children have been started, which names the next one's
    /// directory.
    started: usize,
}

impl Sandbox {
    /// A sandbox enforcing `policy`, its children's environment exactly
    /// `environment` and `TMPDIR`.
    pub fn new(
        policy: Policy,
        environment: Vec<(OsString, OsString)>,
    ) -> Result<Self, SandboxError> {
        if !cfg!(target_os = "macos")
            || !Path::new(SANDBOX_EXEC)
                .try_exists()
                .map_err(SandboxError::Io)?
        {
            return Err(SandboxError::Unavailable);
        }
        if let Some((name, _)) = environment
            .iter()
            .find(|(name, _)| RESERVED.iter().any(|r| name == OsStr::new(r)))
        {
            return Err(SandboxError::Reserved(name.clone()));
        }
        let own = tempfile::Builder::new()
            .prefix("borzoi-sandbox-")
            .tempdir()
            .map_err(SandboxError::Io)?;
        let root = judged(own.path()).map_err(SandboxError::Io)?;
        Ok(Sandbox {
            policy,
            environment,
            _own: own,
            root,
            started: 0,
        })
    }

    /// The sandbox's own directory, under which the `n`th child started has
    /// `n` (from 0) as its directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The policy the sandbox was made with, which each child gets with its
    /// own directory added.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Run `program args` in this sandbox, in a directory of its own, to its
    /// end or `timeout`, whichever is first: stdin empty, and stdout and
    /// stderr captured into the [`Output`]. Refused, unstarted, unless the
    /// policy lets the child start `program`. A descendant the child leaves
    /// running is not waited for once it has closed the child's streams.
    pub fn run<A: AsRef<OsStr>>(
        &mut self,
        program: &Path,
        args: &[A],
        timeout: Duration,
    ) -> Result<Output, SandboxError> {
        let command = self.command(program, args)?;
        BoundedCommand::new(command)
            .timeout(timeout)
            .run()
            .map_err(SandboxError::Child)
    }

    /// A [`BatchChild`] whose every child is `program args` started in this
    /// sandbox, in a directory of its own, which the driver keeps for its
    /// life. The child's stderr is a pipe a thread copies to this process's
    /// stderr; its stdin and stdout are the driver's.
    pub fn batch_child(
        mut self,
        program: &Path,
        args: &[&str],
        what: impl Into<String>,
        timeout: Duration,
        attempts: u32,
    ) -> Result<BatchChild, SandboxError> {
        // Refused here rather than in the factory, where it could only panic.
        if !self.policy.may_start(program) {
            return Err(SandboxError::NotAProgram(program.to_path_buf()));
        }
        let what = what.into();
        let program = program.to_path_buf();
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let label = what.clone();
        let factory = move || {
            self.command(&program, &args)
                .unwrap_or_else(|e| panic!("{label}: starting a sandboxed child: {e}"))
        };
        Ok(BatchChild::with_forwarded_stderr(
            Box::new(factory),
            what,
            timeout,
            attempts,
        ))
    }

    /// The command that starts `program args` in this sandbox, in a new
    /// directory of its own, its standard streams unset. Private: every
    /// caller holds the child it starts for the child's whole life, and sets
    /// streams of its own.
    fn command<A: AsRef<OsStr>>(
        &mut self,
        program: &Path,
        args: &[A],
    ) -> Result<Command, SandboxError> {
        if !self.policy.may_start(program) {
            return Err(SandboxError::NotAProgram(program.to_path_buf()));
        }
        let own = self.root.join(self.started.to_string());
        self.started += 1;
        let (cwd, tmp) = (own.join("cwd"), own.join("tmp"));
        for dir in [&own, &cwd, &tmp] {
            std::fs::create_dir(dir).map_err(SandboxError::Io)?;
        }
        // The carve-out keeps a grant of an ancestor (a policy that grants
        // all of `TMPDIR`, say) from reaching another child's directory; the
        // child's own, deeper, overrides it.
        let profile = self
            .policy
            .clone()
            .carve_out(&self.root)
            .and_then(|p| p.tree(&own))
            .map_err(SandboxError::Policy)?
            .profile();
        let mut command = Command::new(SANDBOX_EXEC);
        command
            .arg("-p")
            .arg(profile)
            .arg(program)
            .args(args)
            .env_clear()
            .envs(self.environment.iter().map(|(k, v)| (k, v)))
            .env("TMPDIR", &tmp)
            .current_dir(&cwd);
        Ok(command)
    }
}

/// A pipe, made while no child can be launched: on macOS a new pipe's ends
/// are marked close-on-exec only after they exist, and a child launched
/// between the two would hold them for its life.
#[allow(
    clippy::disallowed_methods,
    reason = "made inside without_spawns, the exclusion the ban asks for"
)]
fn pipe() -> io::Result<(io::PipeReader, io::PipeWriter)> {
    borzoi_spawn::without_spawns(io::pipe)
}

/// A pipe's write end, whose read end a thread copies to `sink` until every
/// holder of the write end has closed it. Once `sink` refuses a write, the
/// rest is read and dropped, so the writer never meets a closed pipe.
pub(crate) fn forwarded(mut sink: impl Write + Send + 'static) -> io::Result<Stdio> {
    let (mut reader, writer) = pipe()?;
    std::thread::spawn(move || {
        // A failure to copy loses diagnostics, never an answer: answers
        // travel on the driver's own pipes.
        if io::copy(&mut reader, &mut sink).is_err() {
            let _ = io::copy(&mut reader, &mut io::sink());
        }
        let _ = sink.flush();
    });
    Ok(writer.into())
}
