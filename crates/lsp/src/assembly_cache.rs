//! An on-disk cache of *projected* referenced assemblies, so a warm server
//! restart skips the parse+project of every referenced DLL (the bulk of a cold
//! project resolve — see `semantic::build_env_from_dll_paths`).
//!
//! The cached value for a DLL is exactly what `semantic::project_dll`
//! would compute for it: the projected `Vec<Entity>` (abbreviation markers
//! included) plus the per-assembly abbreviation-visibility flag fed to
//! [`borzoi_sema::AssemblyEnv`]. A hit returns that
//! identically, so the cache is **correctness-preserving**: it never changes a
//! resolution, only how fast the env is built.
//!
//! ## Keying
//!
//! The cache serves NuGet packages' DLLs and the reference packs' under a dotnet
//! root (`semantic::DllCache`); every other DLL is read, parsed and projected on
//! every build. An entry is found by the DLL's **path, by its exact bytes as
//! the build spells it**, and serves only the file it was read from: it carries
//! that file's **whole stamp** ([`SettledStamp`]: device, inode, size,
//! modification and change time), and a DLL with any other is a miss. Size and
//! modification time would not do. An archive gives its files their times, and
//! a rewrite can put one back; the change time is the kernel's, and moves with
//! every write.
//!
//! The stamp is the one the open file had before its bytes were read, and is
//! *settled*: no write that follows can leave it as it is, so while a DLL has
//! it, the DLL has those bytes. A racy stamp is neither asked under nor stored.
//! A change that leaves the bytes alone (a `chmod`, a copy, another device
//! number once a volume is mounted again) costs a projection, never an answer.
//! Two spellings of one DLL have an entry each.
//!
//! So a hit is what a read of the DLL would give, and its reader records that
//! read: the stamp, and the digest of the bytes the entry was computed from.
//! What that rests on is a settled stamp standing for a file's bytes, from one
//! server to the next. A watch event is what covers a change no stamp shows, and
//! the DLLs it puts in doubt are served no entry again ([`DoubtedDlls`]).
//!
//! The invalidation that *does* matter is a **projector change**: a stale entry
//! would then misrepresent the DLL. That is covered by the validity `tag` —
//! `CACHE_SCHEMA` plus the running binary's identity (its path, size, and mtime,
//! robust to reproducible-build mtime normalization), so a rebuilt LSP
//! auto-invalidates without a manual bump, while a released binary keeps its
//! cache across restarts.
//!
//! ## Disable / read-only
//!
//! Governed by `BORZOI_LSP_CACHE_DIR`: unset → a default under
//! `$XDG_CACHE_HOME`/`~/.cache`; **empty → disabled** (no reads, no writes); a
//! path → that directory. Everything is **best-effort**: a missing/corrupt entry
//! is a miss, and any write failure (a read-only filesystem, a full disk) is
//! silently skipped — the cache can never fail a request or crash the server, and
//! a read-only deployment can leave it entirely untouched.

use crate::observed::Unobserved;
use crate::paths::PathKey;
use crate::workspace::path_key;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use borzoi_msbuild::observed::FileStamp;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Bump when the on-disk framing or the interpretation of a cached entry changes
/// in a way a stale entry would misread. The projected `Entity` *shape* is
/// covered separately by the binary-mtime component of [`AssemblyCache::tag`] (a
/// projector change means a rebuilt binary), so this only needs bumping for
/// changes to *this* module's framing.
const CACHE_SCHEMA: u32 = 5;

/// A file's stamp, taken once the file had settled ([`FileStamp::racy`]): a
/// later write to the file moves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct SettledStamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
}

impl SettledStamp {
    /// `stamp`, unless it is racy, as one with no change time is.
    pub fn of(stamp: &FileStamp) -> Option<SettledStamp> {
        let ctime_ns = stamp.ctime_ns.filter(|_| !stamp.racy)?;
        Some(SettledStamp {
            dev: stamp.dev,
            ino: stamp.ino,
            size: stamp.len,
            mtime_ns: stamp.mtime_ns,
            ctime_ns,
        })
    }
}

/// Leading marker in every entry, as four little-endian bytes ahead of the
/// postcard-encoded parts — a corrupt/foreign file (or an entry in an earlier
/// framing) fails the check and is a miss rather than mis-deserialized.
const MAGIC: u32 = 0xDF5A_C0D3;

/// Bytes ahead of the header: [`MAGIC`] then the header's length, each a
/// little-endian `u32`.
const PREFIX_LEN: u64 = 8;

/// The environment variable selecting the cache directory. Empty disables the
/// cache entirely; unset falls back to a default location. Shared with the
/// SourceLink source cache ([`crate::handlers::definition`]), which reads the
/// same variable so one knob governs both on-disk caches.
pub(crate) const CACHE_DIR_ENV: &str = "BORZOI_LSP_CACHE_DIR";

/// An on-disk cache of projected assemblies. Cheap to construct and clone-free;
/// `dir == None` is the disabled state (the default, and what an empty
/// `BORZOI_LSP_CACHE_DIR` selects).
#[derive(Debug, Clone)]
pub struct AssemblyCache {
    /// The directory holding one entry file per DLL, or `None` when disabled.
    dir: Option<PathBuf>,
    /// Validity tag: schema + crate version + this binary's mtime. An entry whose
    /// stored tag differs is a miss (covers a projector change: rebuilt binary ⇒
    /// new mtime ⇒ new tag).
    tag: u64,
}

/// The front matter of an entry, deserialized and validated before the (larger)
/// entity payload is read, so a stale/foreign/mismatched entry is rejected
/// cheaply.
///
/// An entry is `MAGIC (u32 LE) | header length (u32 LE) | Header | payload`,
/// both parts postcard-encoded. The explicit length lets a read stop after the
/// header without touching the payload.
#[derive(Serialize, serde::Deserialize)]
struct Header {
    tag: u64,
    /// The bytes of the DLL path this entry was computed from — a guard so a
    /// filename-hash collision cannot hand back another DLL's entities.
    path: Vec<u8>,
    /// The stamp of the file the value was computed from ([the module's
    /// docs](self)).
    stamp: SettledStamp,
    /// The digest of the bytes the value was computed from
    /// (`borzoi_msbuild::observed::bytes_digest`): what a hit stands for, so
    /// that its reader records the whole-file read the computation made
    /// ([`Served::Cached`]). The digest is the running binary's hash, which
    /// the `tag` names.
    digest: u128,
}

/// A value and the whole-file read it was computed from.
#[derive(Debug)]
pub struct ComputedFrom<T> {
    pub value: T,
    /// The stamp the open file had before it was read.
    pub stamp: FileStamp,
    /// The digest of the bytes read.
    pub digest: u128,
}

/// What [`AssemblyCache::get_or_populate`] serves.
#[derive(Debug, PartialEq, Eq)]
pub enum Served<T> {
    /// A cached value, computed from bytes whose digest is `digest`.
    Cached { value: T, digest: u128 },
    /// A value the computation returned.
    Computed(T),
}

impl<T> Served<T> {
    pub fn value(self) -> T {
        match self {
            Served::Cached { value, .. } | Served::Computed(value) => value,
        }
    }
}

/// The DLLs whose entries are served no more, for as long as a server runs: a
/// watch event named the DLL, or came while an env confirmed the DLL by its
/// bytes, or such an env did not hold. An entry stands on the DLL's stamp, and
/// an event is what covers a change its stamp does not show
/// (`docs/incremental-lsp-plan.md`, D3), so such a DLL is read.
///
/// A path is kept folded as an env's own match of an event's path is
/// ([`crate::workspace::EnvChecks::named_by`]): in any case the platform folds,
/// and with each `.` and `..` taken by name. An event that reaches the DLL by
/// another path, through a link, or names a directory above it, is no match.
///
/// None is ever removed: storing the entry of a DLL read again can fail (a
/// read-only cache), and leaves the old one there. The set is bounded by the
/// distinct files that events name and the DLLs that envs confirm so.
#[derive(Debug, Default)]
pub struct DoubtedDlls {
    named: HashSet<PathKey>,
    /// Every DLL is in doubt.
    every: bool,
}

impl DoubtedDlls {
    /// Serve no entry of any DLL from now on.
    pub fn doubt_every(&mut self) {
        self.every = true;
    }

    /// Serve no entry of `path` from now on.
    pub fn doubt(&mut self, path: &Path) {
        if is_compile_asset(path) {
            self.named.insert(path_key(path));
        }
    }

    /// What a build may do with the entry of `dll`.
    pub fn entry_use(&self, dll: &Path) -> EntryUse {
        if !is_compile_asset(dll) {
            EntryUse::Never
        } else if self.every || self.named.contains(&path_key(dll)) {
            EntryUse::WriteOnly
        } else {
            EntryUse::Serve
        }
    }
}

/// What a build may do with a DLL's entry ([`DoubtedDlls::entry_use`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryUse {
    /// Serve it, or write one where there is none that serves.
    Serve,
    /// Read the DLL, whatever entry it has, and write that entry over: the DLL
    /// is in doubt.
    WriteOnly,
    /// Read the DLL and write no entry, as none is ever served: the file is not
    /// named as a compile asset. An assets file can name any file as one, and
    /// [`DoubtedDlls::doubt`] keeps no event that names such a file.
    Never,
}

/// Whether `path` is named as NuGet names a compile asset.
fn is_compile_asset(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["dll", "exe", "winmd"]
            .iter()
            .any(|asset| extension.eq_ignore_ascii_case(asset))
    })
}

impl Default for AssemblyCache {
    /// Disabled — so a `#[derive(Default)]` holder (e.g. `SemanticState`) stays
    /// off-disk until the server explicitly opts in via [`Self::from_env`].
    fn default() -> Self {
        Self::disabled()
    }
}

impl AssemblyCache {
    /// A disabled cache — every `get` misses and every `put` is a no-op. The
    /// default for [`crate::semantic::SemanticState::new`], so tests and any
    /// consumer that has not opted in stay off-disk.
    pub fn disabled() -> Self {
        AssemblyCache { dir: None, tag: 0 }
    }

    /// Resolve the cache from the environment (the server's opt-in). `unset` →
    /// default directory; empty `BORZOI_LSP_CACHE_DIR` → [`Self::disabled`];
    /// a path → that directory.
    pub fn from_env() -> Self {
        match std::env::var_os(CACHE_DIR_ENV) {
            Some(v) if v.is_empty() => Self::disabled(),
            Some(v) => Self::enabled(PathBuf::from(v)),
            None => match default_cache_dir() {
                Some(dir) => Self::enabled(dir),
                None => Self::disabled(),
            },
        }
    }

    /// Enabled at an explicit directory, ignoring the environment. For an
    /// embedder that manages its own cache location (and for tests that want an
    /// isolated temp dir); the server itself uses [`Self::from_env`].
    pub fn at(dir: PathBuf) -> Self {
        Self::enabled(dir)
    }

    /// Construct an *enabled* cache — the one path that requires POSIX. The
    /// cache's atomic replace ([`publish`]) relies on `rename` overwriting
    /// its destination, which Windows refuses (a stale entry would silently
    /// persist). Rather than misbehave there, degrade to a [`Self::disabled`]
    /// cache off-Unix: the server runs everywhere, simply without the cache, and
    /// the on-disk format never risks a stale entry on an OS whose `rename` can't
    /// overwrite one.
    fn enabled(dir: PathBuf) -> Self {
        Self::enabled_when(dir, cfg!(unix))
    }

    /// [`Self::enabled`] with the POSIX gate injected, so both outcomes are
    /// exercisable on any host (`cfg!(unix)` compiles one branch out). When
    /// `posix_rename` is false the cache degrades to [`Self::disabled`].
    fn enabled_when(dir: PathBuf, posix_rename: bool) -> Self {
        if !posix_rename {
            return Self::disabled();
        }
        AssemblyCache {
            dir: Some(dir),
            tag: compute_tag(),
        }
    }

    /// Return the cached value for `dll`, a file whose stamp is `stamp`, with
    /// the digest of the bytes it was computed from, or run `compute` to
    /// produce it and (best-effort) persist it for the next warm start.
    ///
    /// What is persisted is under the stamp of the file `compute` read, not
    /// under `stamp`: the DLL can have been replaced since that was taken. If
    /// the file was racy nothing is persisted. If it is written while it is
    /// read, its change time moves past the settled stamp for good, so nothing
    /// asks for the entry that leaves. `compute` returning `None` (an
    /// unreadable/unparseable DLL) is propagated and caches nothing.
    ///
    /// A disabled cache always misses and never writes, so this is exactly
    /// `compute()` with an off-by-default fast path.
    pub fn get_or_populate<T: Serialize + DeserializeOwned>(
        &self,
        dll: &Path,
        stamp: SettledStamp,
        compute: impl FnOnce() -> Option<ComputedFrom<T>>,
    ) -> Option<Served<T>> {
        if let Some((value, digest)) = self.read_entry::<T>(dll, stamp) {
            tracing::debug!(dll = %dll.display(), "assembly-cache hit");
            return Some(Served::Cached { value, digest });
        }
        self.populate(dll, compute)
    }

    /// [`Self::get_or_populate`] of a DLL whose entry, if it has one, is not to
    /// be served ([`DoubtedDlls`]): what `compute` produces, which takes that
    /// entry's place.
    pub fn populate<T: Serialize>(
        &self,
        dll: &Path,
        compute: impl FnOnce() -> Option<ComputedFrom<T>>,
    ) -> Option<Served<T>> {
        let computed = compute()?;
        if let Some(read) = SettledStamp::of(&computed.stamp) {
            self.write_entry(dll, read, &computed.value, computed.digest);
        }
        Some(Served::Computed(computed.value))
    }

    /// The entry file path for a DLL path — the hash of its bytes under the
    /// cache dir. `None` when disabled.
    fn entry_path(&self, dll: &Path) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        path_bytes(dll).hash(&mut h);
        Some(dir.join(format!("{:016x}.bin", h.finish())))
    }

    /// The cached value for `dll`, a file whose stamp is `stamp`, and the
    /// digest of the bytes it was computed from; or `None` on a miss
    /// (disabled, absent, stale tag, another stamp, corrupt, or an IO error).
    fn read_entry<T: DeserializeOwned>(
        &self,
        dll: &Path,
        stamp: SettledStamp,
    ) -> Option<(T, u128)> {
        let entry = self.entry_path(dll)?;
        let mut file = Unobserved::AssemblyCache.open(&entry).ok()?;
        // Every allocation is bounded by the entry's own byte length: the header
        // length is checked against it before its buffer is made, and postcard
        // decodes from a slice, checking each length prefix (the `path` bytes,
        // a payload `Vec`) against the bytes left. So a corrupt/foreign entry
        // with a bogus huge length is a miss, not an OOM on a bad file in the
        // cache dir.
        let len = file.metadata().ok()?.len();
        let mut prefix = [0u8; PREFIX_LEN as usize];
        file.read_exact(&mut prefix).ok()?;
        let [m0, m1, m2, m3, l0, l1, l2, l3] = prefix;
        if u32::from_le_bytes([m0, m1, m2, m3]) != MAGIC {
            return None;
        }
        let header_len = u64::from(u32::from_le_bytes([l0, l1, l2, l3]));
        if header_len > len - PREFIX_LEN {
            return None;
        }
        let mut header_bytes = vec![0u8; usize::try_from(header_len).ok()?];
        file.read_exact(&mut header_bytes).ok()?;
        let header: Header = decode_exact(&header_bytes)?;
        if header.tag != self.tag || header.path != path_bytes(dll) || header.stamp != stamp {
            return None;
        }
        let payload_len = usize::try_from(len - PREFIX_LEN - header_len).ok()?;
        let mut payload = Vec::with_capacity(payload_len);
        file.read_to_end(&mut payload).ok()?;
        decode_exact(&payload).map(|value| (value, header.digest))
    }

    /// Store `value`, computed from the file at `dll` when its stamp was
    /// `stamp`, and the digest of the bytes read. Best-effort: any failure
    /// (disabled, unwritable directory, IO error) is silently dropped.
    fn write_entry<T: Serialize + ?Sized>(
        &self,
        dll: &Path,
        stamp: SettledStamp,
        value: &T,
        digest: u128,
    ) {
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        let Some(entry) = self.entry_path(dll) else {
            return;
        };
        let header = Header {
            tag: self.tag,
            path: path_bytes(dll).to_vec(),
            stamp,
            digest,
        };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        // A name of this write's own: two workers may write one entry at once,
        // for one DLL or for two whose names hash alike.
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        let tmp = entry.with_extension(format!("{}.{write}.tmp", std::process::id()));
        publish(&tmp, &entry, &header, value);
    }
}

/// Write the entry `header` and `value` make to a new file at `tmp`, then
/// rename it to `entry`. So a published entry is the whole output of one
/// writer, and a concurrent reader (another server instance) never observes a
/// half-written one.
///
/// A file already at `tmp` is another writer's, perhaps one a killed process
/// with this process's ID left behind: nothing is written, and it is left
/// alone. Best-effort: any later failure removes `tmp` and publishes nothing.
fn publish<T: Serialize + ?Sized>(tmp: &Path, entry: &Path, header: &Header, value: &T) {
    let Ok(file) = std::fs::File::create_new(tmp) else {
        return;
    };
    let published = (|| -> std::io::Result<()> {
        let header = postcard::to_allocvec(header).map_err(std::io::Error::other)?;
        let header_len = u32::try_from(header.len()).map_err(std::io::Error::other)?;
        let mut w = std::io::BufWriter::new(file);
        w.write_all(&MAGIC.to_le_bytes())?;
        w.write_all(&header_len.to_le_bytes())?;
        w.write_all(&header)?;
        postcard::to_io(value, &mut w).map_err(std::io::Error::other)?;
        w.flush()?;
        // No `fsync`: the atomic rename gives crash-consistency (a torn temp
        // never becomes the entry), and durability is pointless for a cache —
        // a lost write just recomputes. Fsyncing all ~212 entries would add
        // real latency to the cold build we are trying to speed up.
        drop(w.into_inner().map_err(std::io::Error::other)?);
        // Atomic replace: on POSIX `rename` overwrites the destination, so a
        // stale entry (tag/stamp change) is replaced in place. This POSIX
        // dependency is enforced up front in `AssemblyCache::enabled` (an
        // enabled cache degrades to disabled off-Unix, so a `dir` is only ever
        // set on Unix), so by here we are on Unix.
        std::fs::rename(tmp, entry)
    })();
    if published.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
}

/// Decode one postcard value that must occupy all of `bytes`. `None` on a decode
/// error or trailing bytes, so a truncated or overlong entry is a miss.
fn decode_exact<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    match postcard::take_from_bytes(bytes) {
        Ok((value, [])) => Some(value),
        _ => None,
    }
}

/// The bytes of `dll`'s path, as it is spelt.
fn path_bytes(dll: &Path) -> &[u8] {
    dll.as_os_str().as_encoded_bytes()
}

/// The shared cache **root** selected by the environment, *without* a per-cache
/// sub-namespace: `$XDG_CACHE_HOME/borzoi`, else
/// `$HOME/.cache/borzoi`, else `None` (nowhere to put a cache). Both env
/// vars are treated as unset when empty. A single global location (not
/// per-project) so a file shared across projects (e.g. `FSharp.Core`) is cached
/// once.
///
/// The assembly-projection cache and the SourceLink source cache
/// ([`crate::handlers::definition`]) live in sibling sub-namespaces under this
/// root (`entities` / `sources`), so the XDG/HOME base governs both together.
pub(crate) fn default_cache_root() -> Option<PathBuf> {
    default_cache_root_from(std::env::var_os("XDG_CACHE_HOME"), std::env::var_os("HOME"))
}

/// Pure form of [`default_cache_root`] (the two env values injected), so the
/// XDG-then-HOME precedence is unit-testable without mutating process env.
fn default_cache_root_from(
    xdg_cache_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let root = |base: PathBuf| base.join("borzoi");
    if let Some(x) = xdg_cache_home.filter(|v| !v.is_empty()) {
        return Some(root(PathBuf::from(x)));
    }
    if let Some(home) = home.filter(|v| !v.is_empty()) {
        return Some(root(PathBuf::from(home).join(".cache")));
    }
    None
}

/// The default cache directory for projected assemblies —
/// `<cache-root>/entities` ([`default_cache_root`]) — or `None` when there is no
/// rootable location (disabled: nowhere to put it).
fn default_cache_dir() -> Option<PathBuf> {
    default_cache_root().map(|root| root.join("entities"))
}

/// The per-entry validity tag: the format schema, the crate version, and the
/// running binary's identity. A rebuilt projector ⇒ a new tag ⇒ stale entries
/// miss, so no manual [`CACHE_SCHEMA`] bump is needed for a projection change.
///
/// The binary identity mixes three cheap signals so it is robust across the two
/// real deployment modes without hashing the whole executable:
/// - **path** — under a content/input-addressed packager (Nix: `/nix/store/
///   <hash>-…/bin/…`) the store hash embeds the build, so a changed projector
///   lands at a different path even though such packagers normalize mtimes;
/// - **size** and **mtime** — a plain `cargo` rebuild at a stable path keeps the
///   path but changes these.
///
/// Best-effort: if the executable can't be located/`stat`ed, the schema + crate
/// version still guard framing changes (bump [`CACHE_SCHEMA`] for a projection
/// change that somehow leaves all three unchanged — not expected in practice).
fn compute_tag() -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    CACHE_SCHEMA.hash(&mut h);
    env!("CARGO_PKG_VERSION").hash(&mut h);
    if let Ok(exe) = std::env::current_exe() {
        exe.hash(&mut h);
        if let Ok(meta) = Unobserved::AssemblyCache.metadata(&exe) {
            meta.len().hash(&mut h);
            if let Ok(mtime) = meta.modified()
                && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
            {
                dur.as_nanos().hash(&mut h);
            }
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cache's framing/validation logic is generic over the serialized type,
    // so a `Vec<u32>` stands in for a projection.

    /// The stamp of a file, of no one in particular.
    const STAMP: SettledStamp = SettledStamp {
        dev: 1,
        ino: 2,
        size: 3,
        mtime_ns: -4,
        ctime_ns: 5,
    };

    /// `stamp` as a read of a settled file has it.
    fn settled(stamp: SettledStamp) -> FileStamp {
        FileStamp {
            dev: stamp.dev,
            ino: stamp.ino,
            len: stamp.size,
            mtime_ns: stamp.mtime_ns,
            ctime_ns: Some(stamp.ctime_ns),
            racy: false,
        }
    }

    fn read(cache: &AssemblyCache, dll: &Path) -> Option<Vec<u32>> {
        cache.read_entry(dll, STAMP).map(|(value, _)| value)
    }

    /// An enabled cache at `dir`, bypassing the platform gate that `at` applies
    /// so the framing/serialization machinery is exercised on every host — the
    /// gate itself is covered by `off_posix_rename_degrades_to_disabled`. The
    /// round-trips below each write an entry at most once (a create, never the
    /// overwrite-on-`rename` that only POSIX guarantees), so they hold off-Unix
    /// too; going through `at` instead would make them silently pass by getting a
    /// disabled cache on such a host.
    fn enabled_cache(dir: PathBuf) -> AssemblyCache {
        AssemblyCache::enabled_when(dir, true)
    }

    /// A DLL is doubted once an event has named it, whatever `.`, `..` or case
    /// the event spells its path with, and no other is with it; and a file not
    /// named as a compile asset, which an event leaves no trace of, has no entry
    /// to doubt.
    #[test]
    fn a_dll_is_doubted_under_every_spelling_of_its_path() {
        let dlls = ["/p/foo/1.0.0/F.dll", "/p/foo/1.0.0/F.EXE", "/p/f.winmd"];
        let mut spellings = vec![
            "/p/foo/1.0.0/F.dll",
            "/p/./foo//1.0.0/F.dll",
            "/p/bar/../foo/1.0.0/F.dll",
        ];
        if crate::paths::paths_equal(Path::new("a"), Path::new("A")) {
            spellings.push("/P/FOO/1.0.0/f.DLL");
        }
        for spelling in &spellings {
            let mut doubted = DoubtedDlls::default();
            let uses = |doubted: &DoubtedDlls| dlls.map(|dll| doubted.entry_use(Path::new(dll)));
            assert_eq!(uses(&doubted), [EntryUse::Serve; 3]);
            doubted.doubt(Path::new(spelling));
            assert_eq!(
                uses(&doubted),
                [EntryUse::WriteOnly, EntryUse::Serve, EntryUse::Serve],
                "{spelling}"
            );
            for of_dll in &spellings {
                let of_dll = Path::new(of_dll);
                assert_eq!(doubted.entry_use(of_dll), EntryUse::WriteOnly, "{spelling}");
            }
        }
        let mut doubted = DoubtedDlls::default();
        for path in ["/p/foo/1.0.0/F.bin", "/p/foo/1.0.0/F", "/p/foo/1.0.0/.dll"] {
            assert_eq!(
                doubted.entry_use(Path::new(path)),
                EntryUse::Never,
                "{path}"
            );
            doubted.doubt(Path::new(path));
        }
        assert!(doubted.named.is_empty());
    }

    #[test]
    fn round_trips_a_payload() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = Path::new("/a.dll");
        assert_eq!(read(&cache, dll), None, "absent");
        cache.write_entry(dll, STAMP, &vec![1u32, 2, 3, 4], 7);
        assert_eq!(
            cache.read_entry::<Vec<u32>>(dll, STAMP),
            Some((vec![1, 2, 3, 4], 7))
        );
    }

    /// An entry serves only the file whose whole stamp is the one it was read
    /// under.
    #[test]
    fn miss_when_any_part_of_the_stamp_differs() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = Path::new("/a.dll");
        let stamps = [
            STAMP,
            SettledStamp { dev: 9, ..STAMP },
            SettledStamp { ino: 9, ..STAMP },
            SettledStamp { size: 9, ..STAMP },
            SettledStamp {
                mtime_ns: 9,
                ..STAMP
            },
            SettledStamp {
                ctime_ns: 9,
                ..STAMP
            },
        ];
        for written in stamps {
            cache.write_entry(dll, written, &vec![1u32], 0);
            for asked in stamps {
                assert_eq!(
                    cache.read_entry::<Vec<u32>>(dll, asked).is_some(),
                    asked == written,
                    "written {written:?}, asked {asked:?}"
                );
            }
        }
    }

    /// A stamp is settled with every part it had, and not at all where it is
    /// racy or has no change time.
    #[test]
    fn a_racy_stamp_is_not_settled() {
        let stamp = settled(STAMP);
        assert_eq!(SettledStamp::of(&stamp), Some(STAMP));
        assert_eq!(
            SettledStamp::of(&FileStamp {
                racy: true,
                ..stamp
            }),
            None
        );
        assert_eq!(
            SettledStamp::of(&FileStamp {
                ctime_ns: None,
                ..stamp
            }),
            None
        );
    }

    #[test]
    fn get_or_populate_caches_a_miss_and_hits_the_next_time() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = Path::new("/a.dll");

        // Miss ⇒ compute runs and the result is persisted.
        assert_eq!(
            cache.get_or_populate(dll, STAMP, || Some(ComputedFrom {
                value: vec![7u32],
                stamp: settled(STAMP),
                digest: 3
            })),
            Some(Served::Computed(vec![7]))
        );
        // Warm hit ⇒ compute must not run again, and the hit carries the
        // digest the computation gave.
        assert_eq!(
            cache.get_or_populate::<Vec<u32>>(dll, STAMP, || panic!("should have hit the cache")),
            Some(Served::Cached {
                value: vec![7],
                digest: 3
            })
        );
    }

    /// A value is kept for the file it was computed from: one put at the
    /// DLL's path after the stamp asked under was taken, and not the one that
    /// stamp was of; and for none, if that file was racy.
    #[test]
    fn a_value_is_stored_under_the_stamp_of_the_file_read() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = Path::new("/a.dll");
        let other = SettledStamp { ino: 9, ..STAMP };
        let compute = |stamp: FileStamp| {
            cache.get_or_populate(dll, STAMP, || {
                Some(ComputedFrom {
                    value: vec![1u32],
                    stamp,
                    digest: 0,
                })
            })
        };
        let racy = FileStamp {
            racy: true,
            ..settled(STAMP)
        };
        assert_eq!(compute(racy), Some(Served::Computed(vec![1])));
        assert!(files(&tmp.path().join("cache")).is_empty(), "racy");
        assert_eq!(compute(settled(other)), Some(Served::Computed(vec![1])));
        assert_eq!(read(&cache, dll), None, "the file asked under");
        assert_eq!(
            cache.read_entry::<Vec<u32>>(dll, other),
            Some((vec![1], 0)),
            "the file read"
        );
    }

    /// An entry in the file another DLL's path names serves neither: the file
    /// names are hashes, which may collide.
    #[test]
    fn an_entry_of_another_path_is_a_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let (dll, other) = (Path::new("/a.dll"), Path::new("/b.dll"));
        cache.write_entry(dll, STAMP, &vec![1u32], 0);
        std::fs::rename(
            cache.entry_path(dll).unwrap(),
            cache.entry_path(other).unwrap(),
        )
        .unwrap();
        assert_eq!(read(&cache, dll), None);
        assert_eq!(read(&cache, other), None);
    }

    /// Paths that differ in bytes have entries of their own, though they are
    /// one path as text or as components.
    #[test]
    fn each_spelling_of_a_path_has_an_entry_of_its_own() {
        use std::os::unix::ffi::OsStrExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dlls = [
            &b"/a\xff.dll"[..],
            b"/a\xe9.dll",
            "/a\u{fffd}.dll".as_bytes(),
            b"/d/a.dll",
            b"/d/./a.dll",
            b"/d//a.dll",
        ]
        .map(|dll| Path::new(std::ffi::OsStr::from_bytes(dll)));
        for (i, dll) in dlls.iter().enumerate() {
            cache.write_entry(dll, STAMP, &vec![i as u32], 0);
        }
        for (i, dll) in dlls.iter().enumerate() {
            assert_eq!(read(&cache, dll), Some(vec![i as u32]), "{dll:?}");
        }
    }

    /// A list that runs `then` once `at` of its items have been serialised:
    /// where another writer acts while this one's entry is half written.
    struct Interrupted<'a> {
        items: &'a [u32],
        at: usize,
        then: std::cell::RefCell<Option<Box<dyn FnOnce() + 'a>>>,
    }

    impl Serialize for Interrupted<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq as _;
            let mut seq = serializer.serialize_seq(Some(self.items.len()))?;
            for i in 0..=self.items.len() {
                if i == self.at
                    && let Some(then) = self.then.borrow_mut().take()
                {
                    then();
                }
                if let Some(item) = self.items.get(i) {
                    seq.serialize_element(item)?;
                }
            }
            seq.end()
        }
    }

    /// The digest of the writer whose header the entry at `entry` carries,
    /// and the payload, decoded whole.
    fn published(entry: &Path) -> (u128, Option<Vec<u32>>) {
        let bytes = crate::observed::host_fs::read(entry).unwrap();
        let header_len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let (header, payload) = bytes[PREFIX_LEN as usize..].split_at(header_len);
        let header: Header = decode_exact(header).expect("a whole header");
        (header.digest, decode_exact(payload))
    }

    /// The names of the files in `dir`.
    fn files(dir: &Path) -> Vec<std::ffi::OsString> {
        crate::observed::host_fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name())
            .collect()
    }

    /// Two writers of one entry file in one process, the second writing its
    /// whole entry while the first is part of the way through: every entry
    /// published is one writer's, whole, and no temporary file is left. The
    /// payloads' items all encode in two bytes, so one spliced into the other
    /// still decodes.
    #[test]
    fn a_published_entry_is_one_writers_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let dll = Path::new("/a.dll");
        // Past the writer's buffer, so that part of an entry reaches the file.
        const LEN: usize = 20_000;
        let first_items = vec![300u32; LEN];
        let mut case = 0;
        for second_len in [LEN, LEN / 2, 2 * LEN] {
            for at in [0, LEN / 4, LEN / 2, LEN - 1, LEN] {
                case += 1;
                let dir = tmp.path().join(format!("cache{case}"));
                let cache = enabled_cache(dir.clone());
                let context = format!("{second_len} items, at {at}");
                let entry = cache.entry_path(dll).unwrap();
                let second_items = vec![400u32; second_len];
                let value = Interrupted {
                    items: &first_items,
                    at,
                    then: std::cell::RefCell::new(Some(Box::new(|| {
                        cache.write_entry(dll, STAMP, &second_items, 2);
                        assert_eq!(
                            published(&entry),
                            (2, Some(second_items.clone())),
                            "the second's; {context}"
                        );
                    }))),
                };
                cache.write_entry(dll, STAMP, &value, 1);
                let (writer, payload) = published(&entry);
                let own = match writer {
                    1 => &first_items,
                    2 => &second_items,
                    other => panic!("no writer {other}; {context}"),
                };
                assert!(
                    payload.as_ref() == Some(own),
                    "writer {writer}'s header is over another payload, which decodes: {}; {context}",
                    payload.is_some()
                );
                assert_eq!(writer, 1, "the first published last; {context}");
                assert_eq!(files(&dir), [entry.file_name().unwrap()], "{context}");
            }
        }
    }

    /// The header of an entry no DLL is asked for.
    fn header() -> Header {
        Header {
            tag: 0,
            path: b"/a.dll".to_vec(),
            stamp: STAMP,
            digest: 0,
        }
    }

    /// A temporary file already there is another writer's: it is left as it
    /// is, and nothing is published.
    #[test]
    fn a_temporary_file_already_there_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (temporary, entry) = (tmp.path().join("e.tmp"), tmp.path().join("e.bin"));
        std::fs::write(&temporary, b"another writer's").unwrap();
        publish(&temporary, &entry, &header(), &vec![1u32]);
        assert_eq!(
            crate::observed::host_fs::read(&temporary).unwrap(),
            b"another writer's"
        );
        assert_eq!(files(tmp.path()), ["e.tmp"]);
    }

    /// A write that fails once it has made its temporary file removes it:
    /// one that cannot be serialised, and one that cannot take the entry's
    /// place (a directory has it).
    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        struct Fails;
        impl Serialize for Fails {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("no value"))
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let (temporary, entry) = (tmp.path().join("e.tmp"), tmp.path().join("e.bin"));
        publish(&temporary, &entry, &header(), &Fails);
        assert!(files(tmp.path()).is_empty(), "{:?}", files(tmp.path()));
        std::fs::create_dir(&entry).unwrap();
        publish(&temporary, &entry, &header(), &vec![1u32]);
        assert_eq!(files(tmp.path()), ["e.bin"]);
    }

    #[test]
    fn miss_on_tag_change() {
        // An entry written under one tag is not read back under another (models a
        // projector change ⇒ new binary mtime ⇒ new tag).
        let tmp = tempfile::tempdir().unwrap();
        let dll = Path::new("/a.dll");
        let tagged = |tag| AssemblyCache {
            dir: Some(tmp.path().join("cache")),
            tag,
        };
        tagged(111).write_entry(dll, STAMP, &vec![7u32], 0);
        assert_eq!(read(&tagged(111), dll), Some(vec![7]));
        assert_eq!(read(&tagged(222), dll), None);
    }

    #[test]
    fn corrupt_entry_is_a_miss_not_a_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, ..) = valid_entry(tmp.path());
        overwrite_entry(&cache, dll, b"garbage");
        assert_eq!(read(&cache, dll), None);
    }

    /// The postcard varint encoding of `u64::MAX`: an absurd length prefix.
    const HUGE_VARINT: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01];

    /// A cache, a DLL, and the bytes of a valid entry for it (a two-element
    /// `Vec<u32>` payload), split at the end of the header.
    fn valid_entry(tmp: &Path) -> (AssemblyCache, &'static Path, Vec<u8>, usize) {
        let cache = enabled_cache(tmp.join("cache"));
        let dll = Path::new("/a.dll");
        cache.write_entry(dll, STAMP, &vec![1u32, 2], 0);
        let entry = cache.entry_path(dll).unwrap();
        let bytes = crate::observed::host_fs::read(&entry).unwrap();
        let header_len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        (cache, dll, bytes, PREFIX_LEN as usize + header_len)
    }

    fn overwrite_entry(cache: &AssemblyCache, dll: &Path, bytes: &[u8]) {
        std::fs::write(cache.entry_path(dll).unwrap(), bytes).unwrap();
    }

    #[test]
    fn huge_length_prefix_is_a_bounded_miss_not_an_oom() {
        // Each length prefix in the framing claims far more than the file
        // holds; each must be a miss before allocating, not a multi-exabyte
        // allocation.
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, bytes, header_end) = valid_entry(tmp.path());
        assert_eq!(read(&cache, dll), Some(vec![1, 2]));

        // The raw header length.
        let mut huge_header = bytes.clone();
        huge_header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        overwrite_entry(&cache, dll, &huge_header);
        assert_eq!(read(&cache, dll), None);

        // The header's `path`, after the varint `tag`.
        let mut huge_path = MAGIC.to_le_bytes().to_vec();
        let header = [&[0u8][..], &HUGE_VARINT].concat();
        huge_path.extend_from_slice(&(header.len() as u32).to_le_bytes());
        huge_path.extend_from_slice(&header);
        overwrite_entry(&cache, dll, &huge_path);
        assert_eq!(read(&cache, dll), None);

        // The payload `Vec`, behind a header that validates.
        let mut huge_vec = bytes[..header_end].to_vec();
        huge_vec.extend_from_slice(&HUGE_VARINT);
        overwrite_entry(&cache, dll, &huge_vec);
        assert_eq!(read(&cache, dll), None);
    }

    #[test]
    fn every_truncation_and_any_trailing_byte_is_a_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, bytes, _) = valid_entry(tmp.path());
        for len in 0..bytes.len() {
            overwrite_entry(&cache, dll, &bytes[..len]);
            assert_eq!(read(&cache, dll), None, "truncated to {len}");
        }
        overwrite_entry(&cache, dll, &[&bytes[..], &[0]].concat());
        assert_eq!(read(&cache, dll), None, "one trailing byte");
        overwrite_entry(&cache, dll, &bytes);
        assert_eq!(read(&cache, dll), Some(vec![1, 2]));
    }

    #[test]
    fn entry_in_another_framing_is_a_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, mut bytes, _) = valid_entry(tmp.path());
        bytes[..4].copy_from_slice(&0xDF5A_C0DEu32.to_le_bytes());
        overwrite_entry(&cache, dll, &bytes);
        assert_eq!(read(&cache, dll), None);
    }

    #[test]
    fn off_posix_rename_degrades_to_disabled() {
        // On an OS whose `rename` can't overwrite (Windows), an enabled cache
        // must degrade to disabled rather than risk a stale entry the atomic
        // replace can't overwrite. The POSIX gate is injected so this exercises
        // the non-Unix branch on a Unix host.
        let dir = PathBuf::from("/some/cache/dir");
        assert!(
            AssemblyCache::enabled_when(dir.clone(), false)
                .dir
                .is_none(),
            "off-POSIX an enabled cache must be disabled (no dir)"
        );
        assert_eq!(
            AssemblyCache::enabled_when(dir.clone(), true).dir,
            Some(dir),
            "on POSIX the cache keeps its directory"
        );
    }

    #[test]
    fn disabled_never_touches_disk() {
        let cache = AssemblyCache::disabled();
        let dll = Path::new("/a.dll");
        cache.write_entry(dll, STAMP, &vec![1u32], 0);
        assert_eq!(read(&cache, dll), None);
        assert!(cache.entry_path(dll).is_none());
    }

    #[test]
    fn empty_env_var_disables() {
        // Can't safely mutate process env in parallel tests; assert the mapping
        // directly on the resolver instead.
        assert_eq!(default_cache_dir_from(Some(String::new())), None);
        assert_eq!(
            default_cache_dir_from(Some("/x".to_string())),
            Some(PathBuf::from("/x"))
        );
    }

    /// Pure form of the `from_env` directory decision, for the env-mapping test
    /// (the real `from_env` reads the process environment).
    fn default_cache_dir_from(var: Option<String>) -> Option<PathBuf> {
        match var {
            Some(v) if v.is_empty() => None,
            Some(v) => Some(PathBuf::from(v)),
            None => default_cache_dir(),
        }
    }

    #[test]
    fn cache_root_prefers_xdg_then_home() {
        use std::ffi::OsString;
        // XDG wins when present.
        assert_eq!(
            default_cache_root_from(
                Some(OsString::from("/xdg")),
                Some(OsString::from("/home/u"))
            ),
            Some(PathBuf::from("/xdg/borzoi"))
        );
        // Falls back to `$HOME/.cache` when XDG is unset (or empty).
        assert_eq!(
            default_cache_root_from(None, Some(OsString::from("/home/u"))),
            Some(PathBuf::from("/home/u/.cache/borzoi"))
        );
        assert_eq!(
            default_cache_root_from(Some(OsString::new()), Some(OsString::from("/home/u"))),
            Some(PathBuf::from("/home/u/.cache/borzoi"))
        );
        // Nothing rootable → no cache root.
        assert_eq!(default_cache_root_from(None, None), None);
        assert_eq!(
            default_cache_root_from(Some(OsString::new()), Some(OsString::new())),
            None
        );
        // The assembly cache's `entities` leaf hangs off the shared root, a
        // sibling of the source cache's `sources`.
        assert_eq!(
            default_cache_root_from(Some(OsString::from("/xdg")), None).map(|r| r.join("entities")),
            Some(PathBuf::from("/xdg/borzoi/entities"))
        );
    }
}
