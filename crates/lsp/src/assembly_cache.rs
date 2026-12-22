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
//! The cache serves only installed contents, the package-cache and
//! framework-pack DLLs an env's checks trust by D3's axiom
//! (`semantic::DllCache`); every other DLL is read, parsed and projected on
//! every build. Those are **immutable at their path** — the
//! absolute path already encodes package id+version+TFM
//! (`…/fantomas.fcs/6.3.15/lib/netstandard2.0/Fantomas.FCS.dll`) or the SDK
//! version (`…/Microsoft.NETCore.App/9.0.2/System.Runtime.dll`). So the
//! **canonical absolute path is the content key**. (Assembly *fullname* would be
//! weaker — `AssemblyVersion` rarely changes across rebuilds, and one fullname
//! resolves to several TFM variants that project differently.) Against an
//! in-place overwrite that breaks that immutability (a mutable local feed
//! republishing a version), the entry also carries the DLL's **size and mtime**
//! from a single near-free `stat`: a changed size or mtime is a miss, so a
//! same-length rewrite that size alone would miss is still caught by the mtime.
//! A benign mtime bump with unchanged content just recomputes once —
//! correctness-preserving, only a little slower.
//!
//! A package version can also be removed and extracted again, its DLLs given
//! the modification times its archive holds, which size and mtime do not
//! show. So an entry carries **what vouched for the DLL** ([`Vouched`]), for a
//! package's DLL the stamp of its version's commit marker, and serves only a
//! build in which the same thing does. An env build across whose reads that
//! marker moves removes the entries it may have left
//! ([`AssemblyCache::remove`]).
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
use crate::vfs::Stamp;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use borzoi_assembly::Entity;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Bump when the on-disk framing or the interpretation of a cached entry changes
/// in a way a stale entry would misread. The projected `Entity` *shape* is
/// covered separately by the binary-mtime component of [`AssemblyCache::tag`] (a
/// projector change means a rebuilt binary), so this only needs bumping for
/// changes to *this* module's framing.
const CACHE_SCHEMA: u32 = 5;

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
    /// The canonical DLL path this entry was computed from — a guard so a
    /// filename-hash collision cannot hand back another DLL's entities.
    path: String,
    /// The DLL's size in bytes when it was cached (a `stat`, no read) — cheap
    /// insurance against an in-place overwrite at the same path.
    size: u64,
    /// The DLL's mtime in nanoseconds since the Unix epoch when it was cached,
    /// or `None` where the platform/filesystem reports no mtime (or it predates
    /// the epoch). Together with `size`, a `stat`-only staleness guard: a same-
    /// length in-place overwrite (a mutable local feed republishing a version)
    /// slips past `size` but changes `mtime`, so a mismatch ⇒ a miss. A benign
    /// mtime bump with unchanged content just recomputes once — correctness-
    /// preserving, only a little slower.
    mtime: Option<u128>,
    /// What vouched for the DLL's contents when they were read. A hit asks
    /// that the same thing vouch for them now: a package version removed and
    /// extracted again has another commit marker, though an archive's
    /// entries give its DLLs the size and modification time they had.
    vouched: Vouched,
    /// The digest of the bytes the value was computed from
    /// (`borzoi_msbuild::observed::bytes_digest`): what a hit stands for, so
    /// that its reader records the whole-file read the computation made
    /// ([`Served::Cached`]). The digest is the running binary's hash, which
    /// the `tag` names.
    digest: u128,
}

/// What vouches for the contents of an installed DLL the cache may serve
/// ([`crate::workspace::Workspace::installed_dlls`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum Vouched {
    /// It lies in a reference pack's version under the dotnet root, whose
    /// contents are what it shipped.
    Pack,
    /// It lies in a package version whose commit marker had this stamp
    /// before the build's reads.
    Package(Stamp),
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
    /// cache's atomic replace ([`Self::write`]) relies on `rename` overwriting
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

    /// The cached projection for `dll`, whose contents `vouched` vouches
    /// for, or `None` on a miss (disabled, absent, stale tag, changed size,
    /// vouched for by something else, corrupt, or an IO error). Never fails.
    pub fn get(&self, dll: &Path, vouched: Vouched) -> Option<Vec<Entity>> {
        self.read_entry(dll, vouched).map(|(value, _)| value)
    }

    /// Store the projection for `dll`, computed from bytes whose digest is
    /// `digest` and which `vouched` vouches for. Best-effort: any failure
    /// (disabled, unwritable directory, IO error) is silently dropped.
    pub fn put(&self, dll: &Path, vouched: Vouched, entities: &[Entity], digest: u128) {
        self.write(dll, vouched, entities, digest);
    }

    /// Remove the entry of `dll`, if there is one: what a build stored or
    /// was served of it cannot be trusted. Best-effort, as a write is: an
    /// entry that stays is a miss to every build whose DLLs something else
    /// vouches for.
    pub fn remove(&self, dll: &Path) {
        if self.dir.is_some()
            && let Some(entry) = self.entry_path(&canonical_string(dll))
        {
            let _ = std::fs::remove_file(entry);
        }
    }

    /// Return the cached value for `dll`, whose contents `vouched` vouches
    /// for, with the digest of the bytes it was computed from, or run `compute` to produce it and that digest and
    /// (best-effort) persist them for the next warm start.
    ///
    /// The staleness stat stored with a fresh entry is snapshotted *before*
    /// `compute` runs and the entry is persisted only if the DLL is still
    /// byte-identical (same size+mtime) afterwards — so a DLL overwritten *while*
    /// `compute` reads its bytes (a concurrent restore) is never cached with the
    /// post-overwrite metadata against the pre-overwrite value it would then hand
    /// back on a warm start. The snapshot itself is stored (not a later
    /// re-`stat`), so nothing that happens after the check can record mismatched
    /// metadata. `compute` returning `None` (an unreadable/unparseable DLL) is
    /// propagated and caches nothing.
    ///
    /// A disabled cache always misses, never `stat`s, and never writes, so this
    /// is exactly `compute()` with an off-by-default fast path.
    pub fn get_or_populate<T: Serialize + DeserializeOwned>(
        &self,
        dll: &Path,
        vouched: Vouched,
        compute: impl FnOnce() -> Option<(T, u128)>,
    ) -> Option<Served<T>> {
        if let Some((value, digest)) = self.read_entry::<T>(dll, vouched) {
            tracing::debug!(dll = %dll.display(), "assembly-cache hit");
            return Some(Served::Cached { value, digest });
        }
        // Only snapshot when the cache is live, so a disabled cache pays for no
        // `stat`. `None` here (disabled, or an unstattable DLL) ⇒ skip the write.
        let before = self.dir.as_ref().and_then(|_| dll_stat(dll));
        let (value, digest) = compute()?;
        if let Some(before) = before
            && dll_stat(dll) == Some(before)
        {
            self.write_with_stat(dll, before, vouched, &value, digest);
        }
        Some(Served::Computed(value))
    }

    /// The entry file path for a canonical DLL path — its hash under the cache
    /// dir. `None` when disabled.
    fn entry_path(&self, canonical: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        canonical.hash(&mut h);
        Some(dir.join(format!("{:016x}.bin", h.finish())))
    }

    /// Whether the cache holds an entry file for `dll`, whatever it serves.
    #[cfg(test)]
    pub(crate) fn has_entry(&self, dll: &Path) -> bool {
        use crate::observed::host_fs::HostPath as _;
        self.entry_path(&canonical_string(dll))
            .is_some_and(|entry| entry.host_exists())
    }

    /// The cached value for `dll`, whose contents `vouched` vouches for, and
    /// the digest of the bytes it was computed from.
    fn read_entry<T: DeserializeOwned>(&self, dll: &Path, vouched: Vouched) -> Option<(T, u128)> {
        // Disabled ⇒ miss without touching the filesystem: bail before
        // `canonical_string` (a `canonicalize` syscall per DLL) so the opt-out
        // path stays free, as the default for tests/embedders demands.
        self.dir.as_ref()?;
        let canonical = canonical_string(dll);
        let entry = self.entry_path(&canonical)?;
        let mut file = Unobserved::AssemblyCache.open(&entry).ok()?;
        // Every allocation is bounded by the entry's own byte length: the header
        // length is checked against it before its buffer is made, and postcard
        // decodes from a slice, checking each length prefix (the `path` string,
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
        if header.tag != self.tag || header.path != canonical || header.vouched != vouched {
            return None;
        }
        // Staleness guard: a single `stat` of the DLL (no read). A changed size
        // *or* mtime ⇒ the DLL was overwritten in place ⇒ recompute. mtime
        // catches a same-length rewrite that size alone would miss.
        let cur = dll_stat(dll)?;
        if header.size != cur.size || header.mtime != cur.mtime {
            return None;
        }
        let payload_len = usize::try_from(len - PREFIX_LEN - header_len).ok()?;
        let mut payload = Vec::with_capacity(payload_len);
        file.read_to_end(&mut payload).ok()?;
        decode_exact(&payload).map(|value| (value, header.digest))
    }

    /// Store `value` under `dll`, re-`stat`ing it now for the staleness header.
    /// Best-effort; a no-op when disabled or the DLL can't be `stat`ed. The
    /// populate path uses [`Self::write_with_stat`] instead so the header records
    /// the stat taken *before* the bytes were read, not a later re-`stat`.
    fn write<T: Serialize + ?Sized>(&self, dll: &Path, vouched: Vouched, value: &T, digest: u128) {
        if let Some(stat) = dll_stat(dll) {
            self.write_with_stat(dll, stat, vouched, value, digest);
        }
    }

    fn write_with_stat<T: Serialize + ?Sized>(
        &self,
        dll: &Path,
        stat: DllStat,
        vouched: Vouched,
        value: &T,
        digest: u128,
    ) {
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        let canonical = canonical_string(dll);
        let Some(entry) = self.entry_path(&canonical) else {
            return;
        };
        let header = Header {
            tag: self.tag,
            path: canonical,
            size: stat.size,
            mtime: stat.mtime,
            vouched,
            digest,
        };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        // Write to a per-process temp file then atomically rename, so a concurrent
        // reader (another server instance) never observes a half-written entry.
        let tmp = entry.with_extension(format!("{}.tmp", std::process::id()));
        let ok = (|| -> std::io::Result<()> {
            let header = postcard::to_allocvec(&header).map_err(std::io::Error::other)?;
            let header_len = u32::try_from(header.len()).map_err(std::io::Error::other)?;
            let file = std::fs::File::create(&tmp)?;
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
            w.into_inner().map_err(std::io::Error::other)?;
            Ok(())
        })();
        if ok.is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        // Atomic replace: on POSIX `rename` overwrites the destination, so a
        // stale entry (tag/size change) is replaced in place. This POSIX
        // dependency is enforced up front in `Self::enabled` (an enabled cache
        // degrades to disabled off-Unix, so a `dir` is only ever set on Unix),
        // so by here we are on Unix. A failure just leaves the temp file
        // (harmless — overwritten later) and skips this entry.
        let _ = std::fs::rename(&tmp, &entry);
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

/// The DLL's size and mtime — the cheap staleness signals stored in, and
/// re-checked against, every entry. `mtime` is `None` where the platform/
/// filesystem reports none (or it predates the epoch), in which case the entry
/// falls back to the size guard alone. Nanoseconds since the epoch fit `u128`
/// for any real timestamp, so no precision is lost.
#[derive(Clone, Copy, PartialEq, Eq)]
struct DllStat {
    size: u64,
    mtime: Option<u128>,
}

/// [`DllStat`] from a single `stat` of `dll`, or `None` when it can't be
/// `stat`ed at all (a write skips the entry; a read misses).
fn dll_stat(dll: &Path) -> Option<DllStat> {
    let meta = Unobserved::AssemblyCache.metadata(dll).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    Some(DllStat {
        size: meta.len(),
        mtime,
    })
}

/// The canonical string form of a DLL path, symlink-resolved for a stable
/// key. A path that names nothing, as a DLL's does once its package is
/// removed, is spelt from its nearest ancestor that exists, so that
/// [`AssemblyCache::remove`] finds the entry the DLL had.
fn canonical_string(dll: &Path) -> String {
    dll.ancestors()
        .find_map(|ancestor| {
            let canonical = Unobserved::AssemblyCache.canonicalize(ancestor).ok()?;
            let below = dll.strip_prefix(ancestor).ok()?;
            // Joining an empty path would end the spelling in a separator.
            Some(if below.as_os_str().is_empty() {
                canonical
            } else {
                canonical.join(below)
            })
        })
        .unwrap_or_else(|| dll.to_path_buf())
        .to_string_lossy()
        .into_owned()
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
    use crate::vfs::Nanos;

    /// A tiny stand-in payload — the cache's framing/validation logic is generic
    /// over the serialized type, so the `Entity`-specific `get`/`put` need no
    /// hand-built `Entity` to exercise the interesting paths.
    fn dll_fixture(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    /// Force a file's mtime to a known instant so the mtime staleness guard can
    /// be exercised deterministically (independent of filesystem timestamp
    /// resolution). Uses whole seconds far apart so any resolution preserves the
    /// distinction.
    fn set_mtime(path: &Path, secs_since_epoch: u64) {
        let f = crate::observed::host_fs::open_with(std::fs::File::options().write(true), path)
            .unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs_since_epoch))
            .unwrap();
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

    #[test]
    fn round_trips_a_payload() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"some bytes");

        cache.write(&dll, Vouched::Pack, &vec![1u32, 2, 3, 4], 7);
        assert_eq!(
            cache.read_entry::<Vec<u32>>(&dll, Vouched::Pack),
            Some((vec![1, 2, 3, 4], 7))
        );
    }

    #[test]
    fn miss_when_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"bytes");
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
    }

    #[test]
    fn miss_on_size_change() {
        // A DLL overwritten in place at the same path (different size) must not
        // return the stale entry — the size guard catches it without mtime.
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"original");
        cache.write(&dll, Vouched::Pack, &vec![9u32], 0);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            Some(vec![9])
        );

        std::fs::write(&dll, b"a different length entirely").unwrap();
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
    }

    #[test]
    fn miss_on_mtime_change() {
        // A DLL overwritten in place with the *same byte length* but new contents
        // (a mutable local feed republishing a version) slips past the size guard;
        // the mtime guard catches it. Modelled by moving the mtime directly, with
        // size/content held constant, so this isolates the mtime check.
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"identical length");
        set_mtime(&dll, 1_000);
        cache.write(&dll, Vouched::Pack, &vec![5u32], 0);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            Some(vec![5])
        );

        // Same size, new mtime ⇒ overwritten in place ⇒ recompute (a miss).
        set_mtime(&dll, 2_000);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
    }

    /// An entry serves only a DLL vouched for as it was when written: not a
    /// pack's as a package's, nor one of a package version whose commit
    /// marker differs in any part of its stamp.
    #[test]
    fn miss_when_something_else_vouches_for_the_dll() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"bytes");
        let stamp = Stamp {
            dev: 1,
            ino: 2,
            size: 3,
            mtime: Nanos(-4),
            ctime: Some(Nanos(5)),
        };
        let vouchers: Vec<Vouched> = [
            stamp,
            Stamp { dev: 9, ..stamp },
            Stamp { ino: 9, ..stamp },
            Stamp { size: 9, ..stamp },
            Stamp {
                mtime: Nanos(9),
                ..stamp
            },
            Stamp {
                ctime: Some(Nanos(9)),
                ..stamp
            },
            Stamp {
                ctime: None,
                ..stamp
            },
        ]
        .into_iter()
        .map(Vouched::Package)
        .chain([Vouched::Pack])
        .collect();
        for written in &vouchers {
            cache.write(&dll, *written, &vec![1u32], 0);
            for asked in &vouchers {
                assert_eq!(
                    cache.read_entry::<Vec<u32>>(&dll, *asked).is_some(),
                    asked == written,
                    "written {written:?}, asked {asked:?}"
                );
            }
        }
    }

    #[test]
    fn get_or_populate_caches_a_miss_and_hits_the_next_time() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"stable bytes");
        set_mtime(&dll, 1_000);

        // Miss ⇒ compute runs and the result is persisted.
        assert_eq!(
            cache.get_or_populate(&dll, Vouched::Pack, || Some((vec![7u32], 3))),
            Some(Served::Computed(vec![7]))
        );
        // Warm hit ⇒ compute must not run again (the file is unchanged), and
        // the hit carries the digest the computation gave.
        assert_eq!(
            cache.get_or_populate::<Vec<u32>>(&dll, Vouched::Pack, || panic!(
                "should have hit the cache"
            )),
            Some(Served::Cached {
                value: vec![7],
                digest: 3
            })
        );
    }

    #[test]
    fn get_or_populate_does_not_persist_a_mid_compute_overwrite() {
        // TOCTOU: a DLL overwritten *while* its bytes are read+parsed yields a
        // value from the *old* bytes, but a stat-at-store would record the *new*
        // file's metadata — a warm start would then hand back the stale value.
        // `get_or_populate` snapshots the stat before compute and refuses to
        // persist when the file moved, which we drive from inside compute.
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"old contents..");
        set_mtime(&dll, 1_000);

        let got = cache.get_or_populate(&dll, Vouched::Pack, || {
            // A concurrent restore rewrites the DLL (same length, new mtime)
            // during the read+parse this closure stands in for.
            std::fs::write(&dll, b"new contents..").unwrap();
            set_mtime(&dll, 2_000);
            Some((vec![42u32], 0)) // "projected from the old bytes"
        });
        assert_eq!(
            got,
            Some(Served::Computed(vec![42])),
            "the computed value is still returned"
        );

        // Nothing was persisted: a fresh read misses, so a warm start recomputes
        // rather than trusting an entry whose metadata never matched its value.
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None,
            "a mid-compute overwrite must not be cached"
        );
    }

    #[test]
    fn miss_on_tag_change() {
        // An entry written under one tag is not read back under another (models a
        // projector change ⇒ new binary mtime ⇒ new tag).
        let tmp = tempfile::tempdir().unwrap();
        let dll = dll_fixture(tmp.path(), "a.dll", b"bytes");
        let dir = tmp.path().join("cache");

        let old = AssemblyCache {
            dir: Some(dir.clone()),
            tag: 111,
        };
        old.write(&dll, Vouched::Pack, &vec![7u32], 0);
        assert_eq!(
            old.read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            Some(vec![7])
        );

        let new = AssemblyCache {
            dir: Some(dir),
            tag: 222,
        };
        assert_eq!(
            new.read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
    }

    #[test]
    fn corrupt_entry_is_a_miss_not_a_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = enabled_cache(tmp.path().join("cache"));
        let dll = dll_fixture(tmp.path(), "a.dll", b"bytes");
        cache.write(&dll, Vouched::Pack, &vec![1u32], 0);

        // Truncate/garble the entry file.
        let entry = cache.entry_path(&canonical_string(&dll)).unwrap();
        std::fs::write(&entry, b"garbage").unwrap();
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
    }

    /// The postcard varint encoding of `u64::MAX`: an absurd length prefix.
    const HUGE_VARINT: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01];

    /// A cache, a DLL, and the bytes of a valid entry for it (a two-element
    /// `Vec<u32>` payload), split at the end of the header.
    fn valid_entry(tmp: &Path) -> (AssemblyCache, PathBuf, Vec<u8>, usize) {
        let cache = enabled_cache(tmp.join("cache"));
        let dll = dll_fixture(tmp, "a.dll", b"bytes");
        cache.write(&dll, Vouched::Pack, &vec![1u32, 2], 0);
        let entry = cache.entry_path(&canonical_string(&dll)).unwrap();
        let bytes = crate::observed::host_fs::read(&entry).unwrap();
        let header_len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        (cache, dll, bytes, PREFIX_LEN as usize + header_len)
    }

    fn overwrite_entry(cache: &AssemblyCache, dll: &Path, bytes: &[u8]) {
        std::fs::write(cache.entry_path(&canonical_string(dll)).unwrap(), bytes).unwrap();
    }

    #[test]
    fn huge_length_prefix_is_a_bounded_miss_not_an_oom() {
        // Each length prefix in the framing claims far more than the file
        // holds; each must be a miss before allocating, not a multi-exabyte
        // allocation.
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, bytes, header_end) = valid_entry(tmp.path());
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            Some(vec![1, 2])
        );

        // The raw header length.
        let mut huge_header = bytes.clone();
        huge_header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        overwrite_entry(&cache, &dll, &huge_header);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );

        // The header's `path` string, after the varint `tag`.
        let mut huge_path = MAGIC.to_le_bytes().to_vec();
        let header = [&[0u8][..], &HUGE_VARINT].concat();
        huge_path.extend_from_slice(&(header.len() as u32).to_le_bytes());
        huge_path.extend_from_slice(&header);
        overwrite_entry(&cache, &dll, &huge_path);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );

        // The payload `Vec`, behind a header that validates.
        let mut huge_vec = bytes[..header_end].to_vec();
        huge_vec.extend_from_slice(&HUGE_VARINT);
        overwrite_entry(&cache, &dll, &huge_vec);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
    }

    #[test]
    fn every_truncation_and_any_trailing_byte_is_a_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, bytes, _) = valid_entry(tmp.path());
        for len in 0..bytes.len() {
            overwrite_entry(&cache, &dll, &bytes[..len]);
            assert_eq!(
                cache
                    .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                    .map(|(value, _)| value),
                None,
                "truncated to {len}"
            );
        }
        overwrite_entry(&cache, &dll, &[&bytes[..], &[0]].concat());
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None,
            "one trailing byte"
        );
        overwrite_entry(&cache, &dll, &bytes);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            Some(vec![1, 2])
        );
    }

    #[test]
    fn entry_in_another_framing_is_a_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let (cache, dll, mut bytes, _) = valid_entry(tmp.path());
        bytes[..4].copy_from_slice(&0xDF5A_C0DEu32.to_le_bytes());
        overwrite_entry(&cache, &dll, &bytes);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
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
        let tmp = tempfile::tempdir().unwrap();
        let dll = dll_fixture(tmp.path(), "a.dll", b"bytes");
        let cache = AssemblyCache::disabled();
        cache.write(&dll, Vouched::Pack, &vec![1u32], 0);
        assert_eq!(
            cache
                .read_entry::<Vec<u32>>(&dll, Vouched::Pack)
                .map(|(value, _)| value),
            None
        );
        assert!(cache.entry_path("anything").is_none());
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
