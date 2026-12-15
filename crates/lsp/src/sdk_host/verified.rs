//! The hostfxr versions the resident server ([`super::SERVE_SUBCOMMAND`])
//! answers for in its own process rather than in a fork: those on the
//! checked-in list `verified_hostfxr.txt`.
//!
//! A version reaches the list only by being graded: the `sdk_host_verified`
//! tests hold a server's in-process answers to a fresh helper's over
//! generated sequences of changes to installs and workspaces, against each
//! hostfxr in the flake's grading set (`nix/hostfxr-grading.nix`: the
//! devshell's own, and Microsoft's builds of the other versions it pins),
//! and the list is exactly that set's versions
//! (`the_verified_list_is_the_graded_set`). The list has no platform
//! dimension: each gate run grades the set on its own OS and holds the one
//! list to what it graded. Every other library is answered in a fork, as
//! before.
//!
//! Why a server's own process can answer as a fresh helper does, for these
//! versions: `hostfxr_resolve_sdk2` builds its resolver afresh on each call,
//! reading the file system each time (`sdk_resolver.cpp`), and the only
//! process-wide state it reaches is tracing's (`trace.cpp`), which the
//! environment turns on and which changes only what is printed; the server
//! has no environment, as the helper has none. What a call could leave
//! behind in the process (a descriptor, a thread) the server checks after
//! each call, ending rather than answering where it finds any. The tests
//! grade the claim; this paragraph is why it is expected to hold.
//!
//! A library's version is the name of the `host/fxr/<version>` directory it
//! stands in, read from its path alone. That layout is trusted as the
//! muxer trusts it, which picks a hostfxr by that same name (#1304): the
//! library is not hashed, so a different build installed under a listed
//! name is answered in-process.

use super::{HOSTFXR_LIBRARY, HostfxrPath, canonical_version};

/// The checked-in list, in the manifest format of
/// `borzoi_oracle_harness::manifest`: comment lines start with `#`, and every
/// other line is one canonical version.
const VERIFIED: &str = include_str!("verified_hostfxr.txt");

/// The verified list: every hostfxr version the server answers for in its
/// own process.
pub fn verified_hostfxr_versions() -> impl Iterator<Item = &'static str> {
    VERIFIED
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Whether the server answers for `library` in its own process: where its
/// path ends `host/fxr/<version>/` and [`HOSTFXR_LIBRARY`], byte for byte,
/// with `<version>` a canonical version on the verified list. Read from the
/// path alone; see the module docs for what that trusts.
pub fn answered_in_server(library: &HostfxrPath) -> bool {
    // The layout is read from the bytes, so a `.`, a `..` or a doubled `/`
    // inside it is away from it: such a library is answered in a fork.
    let mut components = library.as_c_str().to_bytes().rsplit(|&b| b == b'/');
    let (Some(file), Some(version), Some(fxr), Some(host)) = (
        components.next(),
        components.next(),
        components.next(),
        components.next(),
    ) else {
        return false;
    };
    file == HOSTFXR_LIBRARY.as_bytes()
        && fxr == b"fxr"
        && host == b"host"
        && std::str::from_utf8(version).is_ok_and(|version| {
            canonical_version(version).is_some()
                && verified_hostfxr_versions().any(|listed| listed == version)
        })
}

#[cfg(test)]
mod tests;
