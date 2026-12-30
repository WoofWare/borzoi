//! Control which files an oracle may read and which programs it may start
//! on macOS. The oracle answer cache uses this to check its assumptions
//! about which inputs can affect an answer.
//!
//! Build a [`Policy`] from the files and programs your test needs, then
//! use [`Sandbox::run`] to run each case in its own directory. For example,
//! if a tool reads a project directory except for its build output, grant
//! the project with [`Policy::tree`] and exclude `obj` with
//! [`Policy::carve_out`].
//!
//! ```
//! use borzoi_oracle_harness::sandbox::{Access, Policy, judged};
//!
//! let project = tempfile::tempdir().unwrap();
//! let root = judged(project.path()).unwrap();
//! let obj = root.join("obj");
//! std::fs::create_dir(&obj).unwrap();
//!
//! let policy = Policy::new().tree(&root).unwrap().carve_out(&obj).unwrap();
//! assert!(policy.permits(&root, Access::Read));
//! assert!(!policy.permits(&obj, Access::Read));
//! ```
//!
//! # What happens when a rule denies access?
//!
//! The process that tries to read an existing path or start a program
//! without permission is killed. If a shell starts that process, the shell
//! can continue. A lookup of a missing path still reports that it's missing.
//!
//! The policy covers reads and program launches only. It leaves writes,
//! network access and inter-process communication unrestricted. You can
//! construct and query policies on other platforms, but running a child
//! requires macOS.

use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use crate::{BoundedCommand, ChildFailure};

/// The program that applies a profile and then starts the confined child.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The list of firmlinks macOS reads at boot: each line a path on the system
/// volume, a tab, and the data-volume directory it names.
const FIRMLINKS: &str = "/usr/share/firmlinks";

/// The kind of read a process wants to perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Read its contents (and its metadata): open a file, list a directory.
    Read,
    /// Read only its metadata: whether it exists, its kind, its size.
    Stat,
}

/// Which operations a rule allows for matching paths.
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

/// Rules for file reads and program launches. Each method checks the
/// path when you add it and returns the updated policy or a [`PolicyError`].
///
/// Use existing absolute paths with the spelling [`judged`] returns.
/// Reading through a symlink requires access to the link and its target.
/// For a rule about the link itself, use [`Self::file`] or [`Self::stat`].
#[derive(Clone, Debug, Default)]
pub struct Policy {
    rules: Vec<Rule>,
}

/// Why the policy rejected a path.
#[derive(Debug)]
pub enum PolicyError {
    /// The path isn't valid UTF-8 or contains a double quote, backslash
    /// or control character.
    Unquotable(PathBuf),
    /// The path must start with `/`.
    NotAbsolute(PathBuf),
    /// The path has a trailing slash or an empty, `.` or `..` component.
    NotNormal(PathBuf),
    /// The path doesn't exist or the lookup failed.
    Missing(PathBuf, std::io::Error),
    /// The driver couldn't inspect the path.
    Uninspectable(PathBuf, std::io::Error),
    /// The path differs from the one the sandbox checks. For example,
    /// the path might use different capitalisation or refer to a
    /// directory through a symlink.
    NotAsJudged {
        /// The entry as given.
        path: PathBuf,
        /// How the sandbox spells it.
        judged: PathBuf,
    },
    /// The file has several hard links, so the kernel may report a
    /// different path for the same file.
    HardLinked(PathBuf),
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
                "{p:?} contains an empty, `.` or `..` component or ends in `/`"
            ),
            PolicyError::Missing(p, e) => write!(f, "{p:?} does not exist: {e}"),
            PolicyError::Uninspectable(p, e) => write!(f, "{p:?} cannot be opened: {e}"),
            PolicyError::NotAsJudged { path, judged } => write!(
                f,
                "the sandbox checks {judged:?}. Use that path in place of {path:?}"
            ),
            PolicyError::HardLinked(p) => write!(
                f,
                "{p:?} has multiple hard links. The sandbox needs a unique path"
            ),
        }
    }
}

impl std::error::Error for PolicyError {}

/// Validate a policy entry and check that its path matches the kernel's.
fn validate_rule_path(path: &Path, grant: Grant) -> Result<PathBuf, PolicyError> {
    let owned = validate_path_syntax(path)?;
    std::fs::symlink_metadata(path).map_err(|e| PolicyError::Missing(owned.clone(), e))?;
    let node = matches!(grant, Grant::File | Grant::Stat);
    let one_name =
        has_one_name(path, node).map_err(|e| PolicyError::Uninspectable(owned.clone(), e))?;
    if !one_name {
        return Err(PolicyError::HardLinked(owned));
    }
    let judged = spelling(path, node).map_err(|e| PolicyError::Uninspectable(owned.clone(), e))?;
    if judged != path {
        return Err(PolicyError::NotAsJudged {
            path: owned,
            judged,
        });
    }
    Ok(owned)
}

/// List symlinks in `/` whose targets include `path`. For example,
/// `/tmp` points to `/private/tmp` on macOS.
fn root_links_to(path: &Path) -> Result<Vec<PathBuf>, PolicyError> {
    let root = Path::new("/");
    let uninspectable = |p: &Path| {
        let p = p.to_path_buf();
        move |e| PolicyError::Uninspectable(p, e)
    };
    let mut links = Vec::new();
    for entry in std::fs::read_dir(root).map_err(uninspectable(root))? {
        let link = entry.map_err(uninspectable(root))?.path();
        let node = std::fs::symlink_metadata(&link).map_err(uninspectable(&link))?;
        if !node.file_type().is_symlink() {
            continue;
        }
        // Compare the stored target directly. Opening every target
        // could trigger an automount such as /home.
        let target = std::fs::read_link(&link).map_err(uninspectable(&link))?;
        if path.starts_with(root.join(target)) {
            links.push(link);
        }
    }
    Ok(links)
}

/// Check that `path` is absolute, has no redundant components and can
/// appear in a profile. The path needn't exist.
fn validate_path_syntax(path: &Path) -> Result<PathBuf, PolicyError> {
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

/// Return the path the sandbox uses for an existing file or directory.
///
/// On macOS this resolves symlinks and firmlinks and uses the case of
/// the actual file name. For example, `/System/Volumes/Data/Users` can
/// resolve to `/Users` even when [`std::fs::canonicalize`] keeps the
/// longer spelling. Other platforms use [`std::fs::canonicalize`].
///
/// # Errors
///
/// Returns an error if the path can't be inspected or if a file has
/// more than one hard link.
pub fn judged(path: &Path) -> io::Result<PathBuf> {
    if !has_one_name(path, false)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{path:?} is a file with more than one name"),
        ));
    }
    spelling(path, false)
}

/// Is `path` a directory or a file with a single name? When `node` is
/// true, inspect the link itself.
fn has_one_name(path: &Path, node: bool) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    // For a hard-linked file the kernel can return whichever name
    // was looked up most recently.
    let meta = if node {
        std::fs::symlink_metadata(path)?
    } else {
        std::fs::metadata(path)?
    };
    Ok(meta.is_dir() || meta.nlink() == 1)
}

/// Get the kernel's path. Set `node` to inspect a final symlink itself.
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
    Ok(PathBuf::from(std::ffi::OsString::from_vec(buf)))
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
    /// Start with no permission to read files or execute programs.
    pub fn new() -> Self {
        Policy::default()
    }

    fn with(mut self, path: impl AsRef<Path>, grant: Grant) -> Result<Self, PolicyError> {
        let path = validate_rule_path(path.as_ref(), grant)?;
        self.rules.push(Rule { path, grant });
        Ok(self)
    }

    /// Allow reads of `dir` and its entire subtree.
    pub fn tree(self, dir: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(dir, Grant::Tree)
    }

    /// Allow reads of this path only. For a directory this allows listing
    /// its entries. For a symlink this covers the link itself.
    pub fn file(self, path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(path, Grant::File)
    }

    /// Allow access to metadata such as file size and type.
    pub fn stat(self, path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(path, Grant::Stat)
    }

    /// Allow the child to read and start `path` and to inspect the metadata
    /// of root symlinks leading to it. For a script, grant its interpreter
    /// separately. Allow reads of any libraries the program loads too.
    pub fn program(self, path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        let path = path.as_ref();
        let mut policy = self.with(path, Grant::Program)?;
        // On the first launch after a program is written, macOS may
        // inspect the symlink at the root that leads to that program.
        for link in root_links_to(path)? {
            policy = policy.with(link, Grant::Stat)?;
        }
        Ok(policy)
    }

    /// Exclude `dir` and its contents from a broader grant. For exceptions
    /// inside this directory, add more specific rules.
    pub fn carve_out(self, dir: impl AsRef<Path>) -> Result<Self, PolicyError> {
        self.with(dir, Grant::CarveOut)
    }

    /// Exclude each path in `/usr/share/firmlinks`. For example, a policy
    /// can allow reads of `/usr` but exclude mutable data under `/usr/local`.
    ///
    /// The rule also applies if a missing directory appears later. Returns
    /// an error if the list can't be read or a lookup fails.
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
                let path = validate_path_syntax(Path::new(link))?;
                policy.rules.push(Rule {
                    path,
                    grant: Grant::CarveOut,
                });
            }
        }
        Ok(policy)
    }

    /// Does this policy allow `access` to the resolved path `path`?
    /// The most specific matching rule wins. At equal depth a grant wins
    /// over an exclusion. Without a match, access is denied.
    pub fn permits(&self, path: &Path, access: Access) -> bool {
        self.rules
            .iter()
            .filter(|r| r.covers(path, access))
            .max_by_key(|r| (r.depth(), r.grants()))
            .is_some_and(Rule::grants)
    }

    /// Does this policy list `program` as an executable? The program may
    /// still need permission to read other files as it starts.
    pub fn may_start(&self, program: &Path) -> bool {
        self.rules
            .iter()
            .any(|r| r.grant == Grant::Program && r.path == program)
    }

    /// Render the rules as a `sandbox-exec` profile.
    pub fn profile(&self) -> String {
        let mut rules: Vec<&Rule> = self.rules.iter().collect();
        // macOS applies the last matching rule. Order rules so that
        // the winner is the one selected by `permits`.
        rules.sort_by_key(|r| (r.depth(), r.grants()));
        let mut profile = String::from(
            "(version 1)\n\
             (allow default)\n\
             (deny file-read* (with send-signal SIGKILL))\n\
             (deny process-exec (with send-signal SIGKILL))\n",
        );
        for rule in rules {
            // `validate_rule_path` admitted only UTF-8 with no quote, backslash or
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

/// Why the sandbox could not be created or the program could not run.
#[derive(Debug)]
pub enum SandboxError {
    /// The platform is not macOS or `sandbox-exec` is missing.
    Unavailable,
    /// An entry the sandbox adds for itself was refused.
    Policy(PolicyError),
    /// Checking for `sandbox-exec` or preparing a directory failed.
    Io(std::io::Error),
    /// The program is not one the policy lets the child start.
    NotAProgram(PathBuf),
    /// The child could not be started, or did not finish in its time.
    Child(ChildFailure),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SandboxError::Unavailable => write!(f, "the sandbox requires {SANDBOX_EXEC} on macOS"),
            SandboxError::Policy(e) => {
                write!(f, "cannot add the child directory to the policy: {e}")
            }
            SandboxError::Io(e) => {
                write!(
                    f,
                    "could not check {SANDBOX_EXEC} or prepare a sandbox directory: {e}"
                )
            }
            SandboxError::NotAProgram(p) => {
                write!(f, "the policy does not allow the child to start {p:?}")
            }
            SandboxError::Child(e) => write!(f, "the sandboxed child: {e}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Run a series of programs under one [`Policy`]. Each child starts
/// with an empty working directory and a separate temporary directory.
/// The only environment variable supplied is `TMPDIR`.
///
/// A child can't read the files a previous child left in its private
/// directory. Dropping the sandbox removes these directories.
pub struct Sandbox {
    policy: Policy,
    /// Holds the sandbox's own directory for the sandbox's life.
    _own: tempfile::TempDir,
    /// That directory's path as the sandbox judges it.
    root: PathBuf,
    /// Number to use for the next child directory.
    started: usize,
}

impl Sandbox {
    /// Create a sandbox with the given policy. Returns
    /// [`SandboxError::Unavailable`] if `sandbox-exec` isn't available on
    /// macOS or the current platform is unsupported.
    pub fn new(policy: Policy) -> Result<Self, SandboxError> {
        if !cfg!(target_os = "macos")
            || !Path::new(SANDBOX_EXEC)
                .try_exists()
                .map_err(SandboxError::Io)?
        {
            return Err(SandboxError::Unavailable);
        }
        let own = tempfile::Builder::new()
            .prefix("borzoi-sandbox-")
            .tempdir()
            .map_err(SandboxError::Io)?;
        let root = judged(own.path()).map_err(SandboxError::Io)?;
        Ok(Sandbox {
            policy,
            _own: own,
            root,
            started: 0,
        })
    }

    /// The directory containing each child's working and temporary
    /// directories, numbered from zero (`0/cwd`, `0/tmp`, `1/cwd`, …).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The original policy, before granting each child its own directory.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Run `program` with `args` and empty stdin. The returned [`Output`]
    /// includes the exit status, stdout and stderr, even for a nonzero exit.
    /// The sandbox stops waiting for descendants once they close the
    /// child's streams and the child exits.
    ///
    /// # Errors
    ///
    /// Returns [`SandboxError::NotAProgram`] without starting the program
    /// if it lacks a [`Policy::program`] entry. Also returns an error if
    /// setup fails or the child exceeds `timeout`.
    pub fn run<A: AsRef<OsStr>>(
        &mut self,
        program: &Path,
        args: &[A],
        timeout: Duration,
    ) -> Result<Output, SandboxError> {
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
            .env("TMPDIR", &tmp)
            .current_dir(&cwd);
        // The child needs its own streams. For instance, bash checks
        // its descriptors on startup and could be killed for inspecting
        // the parent's redirected output outside the policy.
        BoundedCommand::new(command)
            .timeout(timeout)
            .run()
            .map_err(SandboxError::Child)
    }
}
