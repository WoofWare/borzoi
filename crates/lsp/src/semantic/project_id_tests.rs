//! Two spellings of a project's path are one [`ProjectId`] exactly when MSBuild
//! takes both ([`borzoi_msbuild::full_path`]) and makes one path of them, or
//! when they are the same bytes; and a project is evaluated by the path
//! MSBuild makes of its spelling, or by the spelling itself where MSBuild
//! refuses it.
//!
//! The spellings are every hostile one
//! ([`borzoi_oracle_harness::hostile::spelling`]) of one project, written from
//! a base and relative to the working directory, and every path of at most
//! three of [`PIECES`], rooted and not. Every pair is compared. Nothing is on
//! disk: an identity reads no file.

use borzoi_oracle_harness::hostile::spelling::{self, PLAIN};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

use super::*;

/// What a path is made of, a separator between each two.
const PIECES: [&[u8]; 10] = [
    b"w",
    b"W",
    b"App.fsproj",
    b"app.fsproj",
    b"..",
    b".",
    b"",
    b"a\\b",
    b"n\0l",
    b"\xff",
];

/// Every path of at most three of [`PIECES`], rooted and not.
fn made_of_pieces() -> Vec<OsString> {
    let mut paths: Vec<Vec<u8>> = vec![Vec::new()];
    let mut last = PIECES.map(<[u8]>::to_vec).to_vec();
    for _ in 1..3 {
        paths.extend(last.iter().cloned());
        last = last
            .iter()
            .flat_map(|path| PIECES.map(|piece| [path.as_slice(), piece].join(&b'/')))
            .collect();
    }
    paths.extend(last);
    let rooted: Vec<Vec<u8>> = paths
        .iter()
        .map(|p| [b"/", p.as_slice()].concat())
        .collect();
    paths
        .into_iter()
        .chain(rooted)
        .map(OsString::from_vec)
        .collect()
}

/// Every hostile spelling of `src/App.fsproj`, from a base and relative.
fn hostile_spellings() -> Vec<(BTreeSet<Dimension>, OsString)> {
    let entries = spelling::alphabet().entries();
    std::iter::once((BTreeSet::new(), PLAIN))
        .chain(
            entries
                .iter()
                .map(|entry| (BTreeSet::from([entry.dimension]), entry.value)),
        )
        .flat_map(|(dimensions, spelling)| {
            [
                spelling.relative("src", "App.fsproj"),
                spelling.absolute(Path::new("/w"), "src", "App.fsproj"),
            ]
            .map(|path| (dimensions.clone(), path))
        })
        .collect()
}

#[test]
fn a_project_is_the_path_msbuild_makes_of_its_spelling() {
    let census = coverage::open(file!(), "project_id_spellings", &[]);
    let current = std::env::current_dir().expect("working directory");
    let paths = hostile_spellings()
        .into_iter()
        .chain(made_of_pieces().into_iter().map(|p| (BTreeSet::new(), p)));
    // Each spelling from the working directory, its identity, and what MSBuild
    // makes of it.
    let mut projects: Vec<(PathBuf, ProjectId, Option<PathBuf>)> = Vec::new();
    for (dimensions, path) in paths {
        let path = PathBuf::from(path);
        let spelt = current.join(&path);
        let id = ProjectId::new(&path);
        let taken = borzoi_msbuild::full_path(&spelt).ok();
        census.reached(
            &dimensions,
            if taken.is_some() { "taken" } else { "refused" },
        );
        assert_eq!(
            id.as_path().as_os_str(),
            taken.as_ref().unwrap_or(&spelt).as_os_str(),
            "{path:?} is evaluated by"
        );
        projects.push((spelt, id, taken.map(|full| full.to_path_buf())));
    }
    for (i, (a, a_id, a_taken)) in projects.iter().enumerate() {
        for (b, b_id, b_taken) in &projects[i..] {
            let one = match (a_taken, b_taken) {
                (Some(a), Some(b)) => crate::paths::paths_equal(a, b),
                _ => a.as_os_str() == b.as_os_str(),
            };
            assert_eq!(a_id == b_id, one, "{a:?} and {b:?} are one project");
        }
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --lib semantic::project_id_tests",
    );
}
