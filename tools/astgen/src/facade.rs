//! Generate a typed syntax tree API (a *facade*) for each F# language version.
//!
//! The union contains the node types and accessors for all versions. A
//! facade exposes the ones a caller can use for a particular version.
//! For example, F# 8 introduced `while!`, so `v8::Expr` has a `WhileBang`
//! variant and `v7::Expr` doesn't.
//!
//! Each facade has a [lock file](crate::lock) in `crates/cst/facades/` that
//! lists its public API. Two versions can share an API. For example, `v10`
//! is an alias of `v9`, so a function that takes a `v9::Expr` can also take
//! a `v10::Expr`.
//!
//! Use [`facade_locks`] to check the locks or [`outputs_from`] to generate
//! the Rust source as well. Before publication, astgen derives a version's
//! API from the union and the language feature table on every run. After
//! publication, it uses the checked-in lock to keep existing callers working.
//! See “Publishing a facade” in `docs/ast-versioning-plan.md` for how to add
//! a version or update a published API.

use std::collections::{BTreeMap, BTreeSet};

use crate::consumer;
use crate::features::{self, FeatureRow};
use crate::lock::{self, Line, Lock, Payload};
use crate::shape::{Elem, Names, Shape};
use crate::wire;
use crate::{CATEGORIES, reformat};

/// An F# language version and the names used for it in the compiler and in Rust.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Version {
    /// Version in the feature table, such as `"4.6"` or `"preview"`.
    pub text: &'static str,
    /// Name of the `LanguageVersion` variant, such as `"V4_6"`.
    pub variant: &'static str,
    /// Number FCS uses to compare versions. Preview is `9999`.
    pub decimal: f64,
}

impl Version {
    /// Returns the Rust module name, such as `v4_6`, `v8` or `preview`.
    pub fn module(&self) -> String {
        if self.is_preview() {
            return "preview".to_string();
        }
        let text = self.text.strip_suffix(".0").unwrap_or(self.text);
        format!("v{}", text.replace('.', "_"))
    }

    /// Returns the Cargo feature that exposes this module. For numbered
    /// versions the feature has the module's name. For preview it's
    /// `unstable-preview`.
    pub fn cargo_feature(&self) -> String {
        if self.is_preview() {
            "unstable-preview".to_string()
        } else {
            self.module()
        }
    }

    /// Returns whether this version is F# preview.
    pub fn is_preview(&self) -> bool {
        self.text == "preview"
    }

    /// Returns the path to the lock file, relative to the repository root.
    pub fn lock_path(&self) -> String {
        format!("crates/cst/facades/{}.lock", self.module())
    }

    /// Returns the path to the generated Rust module, relative to the repository root.
    pub fn code_path(&self) -> String {
        format!(
            "crates/cst/src/syntax/generated/facades/{}.rs",
            self.module()
        )
    }
}

/// Lists the supported F# versions in ascending order, with preview last.
pub fn versions() -> Vec<Version> {
    features::VERSIONS
        .iter()
        .map(|&(text, variant, decimal)| Version {
            text,
            variant,
            decimal,
        })
        .collect()
}

/// Module names of the facades whose public APIs we promise to preserve.
///
/// To publish a numbered version, add it here and run the generator. It
/// writes a lock file and, for each distinct API, a [consumer fixture](crate::consumer).
/// Later runs use the published lock as input. Preview stays unpublished.
pub const PUBLISHED: &[&str] = &["v4_6", "v4_7", "v5", "v6", "v7", "v8", "v9", "v10", "v11"];

/// The epoch stamped on published locks and consumer fixtures.
///
/// Increasing this number makes the next run replace all published locks
/// and fixtures. CI then skips its usual compatibility checks. This reset
/// is allowed only before the first external release of `borzoi-cst`.
pub const FREEZE_EPOCH: u32 = 1;

/// A deliberate difference between a published API and the one astgen
/// would generate from the current union and feature table.
///
/// [`facade_locks`] reports an error if the difference goes away and the
/// entry remains.
#[derive(Debug, Clone, Copy)]
pub struct Accepted {
    /// Name of the facade module, such as `v8`.
    pub module: &'static str,
    /// Exact tab-separated lock record that differs.
    pub line: &'static str,
    /// Why the published API should stay as it is.
    pub reason: &'static str,
}

/// Differences we have reviewed and agreed to keep.
pub const ACCEPTED_DIVERGENCES: &[Accepted] = &[];

/// Publication settings for a run of the generator.
#[derive(Debug, Clone, Copy)]
pub struct Freeze<'a> {
    /// Names of the modules to publish or keep frozen.
    pub published: &'a [&'a str],
    /// Epoch to stamp on new locks and fixtures. See [`FREEZE_EPOCH`].
    pub epoch: u32,
    /// Differences to allow when checking the published locks.
    pub accepted: &'a [Accepted],
}

/// The repository's publication settings.
pub const CURRENT_FREEZE: Freeze<'static> = Freeze {
    published: PUBLISHED,
    epoch: FREEZE_EPOCH,
    accepted: ACCEPTED_DIVERGENCES,
};

/// How the generator gets a version's lock on this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The version is unpublished. Derive a fresh lock on every run.
    Derived,
    /// Publish a new lock because the existing lock is missing, has no
    /// epoch or has an older epoch. Also generate a consumer fixture if
    /// this version has its own types.
    Publishing,
    /// The published lock has the current epoch. Use it unchanged.
    Frozen,
}

/// Inputs for generating and checking the facades.
pub struct Inputs<'a> {
    /// Rows of the language feature table.
    pub rows: &'a [FeatureRow],
    /// Lock describing the syntax tree API across all F# versions.
    pub union: &'a Lock,
    /// F# versions to generate, in ascending order.
    pub versions: &'a [Version],
    /// Publication settings for these versions.
    pub freeze: Freeze<'a>,
    /// Returns the checked-in lock text for a version, or `None` if unavailable.
    pub on_disk: &'a dyn Fn(&Version) -> Option<String>,
}

/// Locks for all requested versions and the results of comparing the
/// published APIs with the current union and feature table.
#[derive(Debug, Clone, PartialEq)]
pub struct Generation {
    /// One lock per version in the order given by [`Inputs::versions`].
    pub locks: Vec<(Version, Lock)>,
    /// How each lock was obtained, in the same order as [`Self::locks`].
    pub standings: Vec<Standing>,
    /// Optional additions to a published API, as `(module, line)` pairs.
    /// For example, if the union gains an accessor that returns an existing
    /// type, you can add its record to the published lock to expose it.
    /// You can add all the records in this list together.
    pub opt_in: Vec<(String, Line)>,
    /// Records that the generator can derive but the published API cannot
    /// adopt, as `(module, line)` pairs. For example, a published lock
    /// cannot add a new enum, so it also cannot add an accessor that
    /// returns that enum.
    pub not_offered: Vec<(String, Line)>,
    /// Differences allowed by the publication settings, as `(module, line)`
    /// pairs. The property tests use [`exemptions`] to account for these.
    pub accepted: Vec<(String, Line)>,
}

/// Path to the file that declares the facade modules, relative to the repository root.
pub const FACADES_MOD_PATH: &str = "crates/cst/src/syntax/generated/facades/mod.rs";

/// Checks whether the feature table permits every kind of a node at `lang`.
fn all_kinds_available(rows: &[FeatureRow], kinds: &[&String], lang: f64) -> bool {
    kinds
        .iter()
        .all(|k| features::live_kind_introduced(rows, k).is_none_or(|intro| lang >= intro))
}

/// Derives the API for `lang` from the union and feature table, ignoring
/// any published lock.
///
/// A node is available only if `lang` supports all its syntax kinds. Enum
/// variants and accessors are available only if the version includes each
/// type they use. Every accessor calls the union method of the same name.
pub fn derived_lock(union: &Lock, rows: &[FeatureRow], lang: f64) -> Lock {
    let mut node_kinds: BTreeMap<&String, Vec<&String>> = BTreeMap::new();
    for line in &union.lines {
        if let Line::Node { node, kind } = line {
            node_kinds.entry(node).or_default().push(kind);
        }
    }
    let nodes: BTreeSet<&String> = node_kinds
        .iter()
        .filter(|(_, kinds)| all_kinds_available(rows, kinds, lang))
        .map(|(node, _)| *node)
        .collect();
    let mut lines: BTreeSet<Line> = union
        .lines
        .iter()
        .filter(|line| match line {
            Line::Node { node, .. } => nodes.contains(node),
            Line::Enum { node, .. } => nodes.contains(node),
            _ => false,
        })
        .cloned()
        .collect();
    // A variant can carry another value enum. Keep adding variants until
    // a pass through the table finds no more that can use the known types.
    loop {
        let names = Lock {
            lines: lines.clone(),
        }
        .names();
        let before = lines.len();
        for line in &union.lines {
            if let Line::Value { payload, .. } = line
                && payload_resolves(payload, &names)
            {
                lines.insert(line.clone());
            }
        }
        if lines.len() == before {
            break;
        }
    }
    let names = Lock {
        lines: lines.clone(),
    }
    .names();
    for line in &union.lines {
        match line {
            Line::Derive { name, .. } if names.values.contains(name) => {
                lines.insert(line.clone());
            }
            Line::Accessor {
                owner, name, shape, ..
            } if names.nodes.contains(owner) && names.resolves(shape) => {
                lines.insert(Line::Accessor {
                    owner: owner.clone(),
                    name: name.clone(),
                    shape: shape.clone(),
                    delegate: Some(name.clone()),
                });
            }
            _ => {}
        }
    }
    Lock { lines }
}

fn payload_resolves(payload: &Payload, names: &Names) -> bool {
    match payload {
        Payload::Unit => true,
        Payload::Tuple(shapes) => shapes.iter().all(|s| names.resolves(s)),
        Payload::Named(fields) => fields.iter().all(|(_, s)| names.resolves(s)),
    }
}

/// Reads a version's lock file. Returns `None` if the file is missing or unreadable.
pub fn checked_in_lock(version: &Version) -> Option<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(version.lock_path());
    std::fs::read_to_string(path).ok()
}

/// Why a lock record needs a decision from the maintainer of a published facade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drift {
    /// The parser accepts this syntax kind, but the facade would skip its nodes.
    Hole,
    /// Adding a variant would break exhaustive matches on a published enum.
    Blocked,
    /// The published lock contains a record that astgen no longer derives.
    Departed,
    /// An alias and the version it points to now have different APIs.
    AliasBroken,
}

/// Checks whether CI permits adding this kind of record to a published lock.
///
/// You can add nodes, syntax kinds for existing nodes, accessors and derived
/// traits. The resulting lock must still pass [`Lock::check`].
pub fn is_allowed_addition(line: &Line) -> bool {
    matches!(
        line,
        Line::Accessor { .. } | Line::Node { .. } | Line::Derive { .. }
    )
}

/// Checks whether a published facade can safely omit a new record or add it
/// without changing any other records.
///
/// For example, a new accessor that only mentions types in `locked` is
/// optional. A new syntax kind needs a decision because omitting it could
/// hide a child node from callers.
pub fn is_opt_in(line: &Line, locked: &Names) -> bool {
    match line {
        Line::Derive { name, .. } => locked.values.contains(name),
        Line::Accessor { owner, shape, .. } => {
            locked.nodes.contains(owner) && locked.resolves(shape)
        }
        _ => false,
    }
}

/// Checks whether an accessor keeps its published name while calling a
/// renamed method in the union.
fn calls_renamed_accessor(line: &Line) -> bool {
    matches!(line, Line::Accessor { name, delegate: Some(d), .. } if d != name)
}

/// Differences between a published lock and the current derivation for a
/// version that defines its own types.
struct HeadDrift {
    /// Records that require a decision.
    drift: Vec<(Line, Drift)>,
    /// Records that can be added independently.
    opt_in: Vec<Line>,
    /// Records that refer to types the published API doesn't expose.
    not_offered: Vec<Line>,
}

/// Classifies differences between the published lock and the API derived
/// from the current union and feature table.
fn compare_published_lock(
    locked: &Lock,
    derived: &Lock,
    accepted_enums: &BTreeSet<String>,
) -> HeadDrift {
    let names = locked.names();
    // If we already review this enum one variant at a time, each new
    // variant still needs a decision, even if the entire enum is absent.
    let new_enum = |name: &String| {
        !names.nodes.contains(name)
            && !names.enums.contains(name)
            && !names.values.contains(name)
            && !accepted_enums.contains(name)
    };
    let mut out = HeadDrift {
        drift: Vec::new(),
        opt_in: Vec::new(),
        not_offered: Vec::new(),
    };
    for line in derived.lines.difference(&locked.lines) {
        match line {
            Line::Node { .. } => out.drift.push((line.clone(), Drift::Hole)),
            Line::Enum { name, .. } | Line::Value { name, .. } if new_enum(name) => {
                out.not_offered.push(line.clone());
            }
            Line::Enum { .. } | Line::Value { .. } | Line::AliasOf { .. } => {
                out.drift.push((line.clone(), Drift::Blocked));
            }
            Line::Derive { .. } | Line::Accessor { .. } => {
                if is_opt_in(line, &names) {
                    out.opt_in.push(line.clone());
                } else {
                    out.not_offered.push(line.clone());
                }
            }
        }
    }
    for line in locked.lines.difference(&derived.lines) {
        if !calls_renamed_accessor(line) {
            out.drift.push((line.clone(), Drift::Departed));
        }
    }
    out
}

/// Lists enums whose variants appear in the accepted differences for `module`.
fn accepted_enums(accepted: &[Accepted], module: &str) -> BTreeSet<String> {
    accepted
        .iter()
        .filter(|a| a.module == module)
        .filter_map(|a| lock::parse(a.line).ok())
        .flat_map(|l| l.lines)
        .filter_map(|line| match line {
            Line::Enum { name, .. } | Line::Value { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

/// Explains how to resolve the differences for a single facade.
fn drift_report(version: &Version, alias_of: Option<&str>, drift: &[(Line, Drift)]) -> String {
    let module = version.module();
    let mut out = match alias_of {
        Some(head) => format!(
            "`{module}` is frozen as an alias of `{head}`, but astgen now derives \
             a different API for {}.\n",
            version_label(version)
        ),
        None => format!(
            "the published `{module}` API in {} differs from the API astgen derives for {}.\n",
            version.lock_path(),
            version_label(version)
        ),
    };
    for (kind, heading) in [
        (
            Drift::Hole,
            "The facade would silently skip these nodes. Insert the following records \
             into the lock in sorted order or explain why the nodes should be omitted.",
        ),
        (
            Drift::Blocked,
            "Adding these variants would break exhaustive matches in existing code.",
        ),
        (
            Drift::Departed,
            "The lock includes records that astgen no longer derives.",
        ),
        (
            Drift::AliasBroken,
            "These records appear in only one version.",
        ),
    ] {
        let lines: Vec<String> = drift
            .iter()
            .filter(|(_, d)| *d == kind)
            .map(|(l, _)| format!("    {}", l.render()))
            .collect();
        if !lines.is_empty() {
            out.push_str(&format!("  {heading}\n{}\n", lines.join("\n")));
        }
    }
    out.push_str(
        "  astgen reads the published lock without rewriting it. CI permits adding only \
         `accessor`, `node` and `derive` records.\n\
         If the union renamed an accessor, keep its published name and set its delegate \
         to `union.<new_name>`.\n\
         For each remaining difference, add an `Accepted` entry to `ACCEPTED_DIVERGENCES` \
         in tools/astgen/src/facade.rs explaining why the published API should stay \
         unchanged. See \"Publishing a facade\" in docs/ast-versioning-plan.md.",
    );
    out
}

/// Builds the locks for the requested versions and checks the published APIs.
///
/// A published lock decides which types and methods the facade exposes.
/// The generator also derives an API from the current union and feature
/// table to check whether it still agrees with that lock. For an alias it
/// compares the APIs derived for the two versions.
///
/// The result distinguishes [optional additions](Generation::opt_in) from
/// [items the frozen API cannot expose](Generation::not_offered).
///
/// # Errors
///
/// Returns a report if a lock is invalid, the publication settings are
/// inconsistent or a difference needs review. Every entry in
/// [`Freeze::accepted`] must still describe an actual difference.
pub fn facade_locks(inputs: &Inputs<'_>) -> Result<Generation, String> {
    let Inputs {
        rows,
        union,
        versions,
        freeze,
        on_disk,
    } = inputs;
    let mut errors: Vec<String> = Vec::new();
    for module in freeze.published {
        match versions.iter().find(|v| v.module() == *module) {
            None => errors.push(format!("PUBLISHED names `{module}`, an unknown facade")),
            Some(v) if v.is_preview() => {
                errors.push("`preview` is never published".to_string());
            }
            Some(_) => {}
        }
    }
    let mut locks: Vec<(Version, Lock)> = Vec::new();
    let mut standings: Vec<Standing> = Vec::new();
    let mut used_acceptances: BTreeSet<(String, String)> = BTreeSet::new();
    let mut reports: Vec<String> = Vec::new();
    let mut opt_in: Vec<(String, Line)> = Vec::new();
    let mut not_offered: Vec<(String, Line)> = Vec::new();
    let mut accepted_lines: Vec<(String, Line)> = Vec::new();
    // The first version in a sequence of versions that share one API.
    let mut head: Option<(String, Lock, Standing)> = None;
    for version in versions.iter() {
        let module = version.module();
        let text = on_disk(version);
        let epoch = match text.as_deref().map(lock::freeze_epoch).transpose() {
            Ok(epoch) => epoch.flatten(),
            Err(e) => {
                errors.push(format!("{}: {e}", version.lock_path()));
                None
            }
        };
        let published = freeze.published.contains(&module.as_str());
        let standing = match (published, epoch) {
            (true, Some(e)) if e == freeze.epoch => Standing::Frozen,
            (true, Some(e)) if e > freeze.epoch => {
                errors.push(format!(
                    "{} is stamped at freeze epoch {e}, after FREEZE_EPOCH ({})",
                    version.lock_path(),
                    freeze.epoch
                ));
                Standing::Publishing
            }
            (true, _) => Standing::Publishing,
            (false, Some(e)) if e >= freeze.epoch => {
                errors.push(format!(
                    "{} has freeze epoch {e}, but `{module}` is not in PUBLISHED. \
                     Withdrawing a published facade requires a new FREEZE_EPOCH.",
                    version.lock_path()
                ));
                Standing::Derived
            }
            (false, _) => Standing::Derived,
        };
        let derived = derived_lock(union, rows, version.decimal);
        let lock = match standing {
            Standing::Frozen => match lock::parse(text.as_deref().unwrap_or_default()) {
                Ok(lock) => lock,
                Err(e) => {
                    errors.push(format!("{}: {e}", version.lock_path()));
                    continue;
                }
            },
            Standing::Derived | Standing::Publishing => derived.clone(),
        };
        let incoherent = lock.check();
        if !incoherent.is_empty() {
            errors.push(format!(
                "the `{module}` facade's lock is incoherent:\n  {}",
                incoherent.join("\n  ")
            ));
            continue;
        }
        // An alias adds its version to the target's Facade::VERSIONS. Keep
        // unpublished versions independent so they can't change a frozen API.
        let alias = match standing {
            Standing::Frozen => lock.alias_of().map(str::to_string),
            Standing::Derived | Standing::Publishing => head
                .as_ref()
                .filter(|(_, head_lock, head_standing)| {
                    !version.is_preview()
                        && *head_lock == lock
                        && (standing == Standing::Publishing || *head_standing == Standing::Derived)
                })
                .map(|(module, _, _)| module.clone()),
        };
        if let Some(target) = &alias {
            let head_standing = locks
                .iter()
                .zip(&standings)
                .find(|((v, l), _)| v.module() == *target && l.alias_of().is_none());
            match head_standing {
                None => errors.push(format!(
                    "`{module}` can only alias an earlier version that defines its own types. \
                     Check the target `{target}`."
                )),
                Some((_, Standing::Derived)) if published => errors.push(format!(
                    "`{module}` re-exports types from `{target}`, which is not published. \
                     Publish both modules to keep those types stable."
                )),
                Some(_) => {}
            }
        }
        if standing == Standing::Frozen {
            let drift: Vec<(Line, Drift)> = match &alias {
                Some(target) => {
                    let head_version = versions.iter().find(|v| v.module() == *target);
                    match head_version {
                        Some(hv) => {
                            let head_derived = derived_lock(union, rows, hv.decimal);
                            derived
                                .lines
                                .symmetric_difference(&head_derived.lines)
                                .map(|l| (l.clone(), Drift::AliasBroken))
                                .collect()
                        }
                        None => Vec::new(),
                    }
                }
                None => {
                    let head = compare_published_lock(
                        &lock,
                        &derived,
                        &accepted_enums(freeze.accepted, &module),
                    );
                    opt_in.extend(head.opt_in.into_iter().map(|l| (module.clone(), l)));
                    not_offered.extend(head.not_offered.into_iter().map(|l| (module.clone(), l)));
                    head.drift
                }
            };
            let unaccepted: Vec<(Line, Drift)> = drift
                .into_iter()
                .filter(|(line, _)| {
                    let key = (module.clone(), line.render());
                    let accepted = freeze
                        .accepted
                        .iter()
                        .any(|a| a.module == key.0 && a.line == key.1);
                    if accepted {
                        used_acceptances.insert(key);
                        accepted_lines.push((module.clone(), line.clone()));
                    }
                    !accepted
                })
                .collect();
            if !unaccepted.is_empty() {
                reports.push(drift_report(version, alias.as_deref(), &unaccepted));
            }
        }
        match alias {
            Some(target) => locks.push((
                *version,
                Lock {
                    lines: [Line::AliasOf { target }].into(),
                },
            )),
            None => {
                head = Some((module.clone(), lock.clone(), standing));
                locks.push((*version, lock));
            }
        }
        standings.push(standing);
    }
    for a in freeze.accepted {
        if !used_acceptances.contains(&(a.module.to_string(), a.line.to_string())) {
            errors.push(format!(
                "remove the entry for `{}` {:?} from ACCEPTED_DIVERGENCES. \
                 It no longer describes a difference in a published facade.",
                a.module, a.line
            ));
        }
    }
    errors.extend(reports);
    if errors.is_empty() {
        Ok(Generation {
            locks,
            standings,
            opt_in,
            not_offered,
            accepted: accepted_lines,
        })
    } else {
        Err(errors.join("\n\n"))
    }
}

/// Lists the versions that share this module's types, including the version itself.
fn served_versions<'a>(module: &str, locks: &'a [(Version, Lock)]) -> Vec<&'a Version> {
    locks
        .iter()
        .filter(|(v, lock)| v.module() == module || lock.alias_of() == Some(module))
        .map(|(v, _)| v)
        .collect()
}

/// Generates the files for this repository using the checked-in facade locks.
/// Returns each file's path relative to the repository root and its contents.
///
/// # Panics
///
/// Panics if generation fails. Use [`outputs_from`] to handle errors instead.
pub fn outputs(rows: &[FeatureRow], union: &Lock) -> Vec<(String, String)> {
    let versions = versions();
    outputs_from(&Inputs {
        rows,
        union,
        versions: &versions,
        freeze: CURRENT_FREEZE,
        on_disk: &checked_in_lock,
    })
    .unwrap_or_else(|e| panic!("{e}"))
}

/// Checks the repository's facade locks against `rows` and `union` using
/// [`CURRENT_FREEZE`]. See [`facade_locks`] for the checks and error report.
pub fn checked_in_generation(rows: &[FeatureRow], union: &Lock) -> Result<Generation, String> {
    let versions = versions();
    facade_locks(&Inputs {
        rows,
        union,
        versions: &versions,
        freeze: CURRENT_FREEZE,
        on_disk: &checked_in_lock,
    })
}

/// Lists the module names found in the consumer fixture directory, in sorted order.
/// Returns an empty list if the directory can't be read.
pub fn checked_in_fixtures() -> Vec<String> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(consumer::FIXTURES_DIR);
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            let module = name.strip_suffix(".rs")?;
            (module != "mod").then(|| module.to_string())
        })
        .collect();
    out.sort();
    out
}

/// Lists the fixture and wire format files to remove after a reset of the
/// freeze epoch. Paths are relative to the repository root.
///
/// For example, a version that becomes an alias now shares the earlier
/// version's fixture, schema, reader and writer. Pass the module names from
/// [`checked_in_fixtures`] as `present` to find the obsolete files.
pub fn obsolete_fixtures(generation: &Generation, present: &[String]) -> Vec<String> {
    let heads: BTreeSet<String> = generation
        .locks
        .iter()
        .zip(&generation.standings)
        .filter(|((_, lock), standing)| {
            **standing != Standing::Derived && lock.alias_of().is_none()
        })
        .map(|((v, _), _)| v.module())
        .collect();
    present
        .iter()
        .filter(|m| !heads.contains(*m))
        .flat_map(|m| std::iter::once(consumer::fixture_path(m)).chain(wire::paths_of(m)))
        .collect()
}

/// Lists optional additions to the published APIs, grouped by module.
/// Returns an empty list if the locks fail validation. Use
/// [`checked_in_generation`] to see any errors.
pub fn opt_in(rows: &[FeatureRow], union: &Lock) -> Vec<(String, Line)> {
    checked_in_generation(rows, union)
        .map(|g| g.opt_in)
        .unwrap_or_default()
}

/// Generates each file's contents and path relative to the repository root.
/// The caller decides where to write the files.
///
/// The result includes the facade modules, test tables and code and schemas
/// for sending syntax trees to generators. It also includes a fresh lock for
/// each unpublished version. A published version gets a new lock and, if it
/// defines its own types, a consumer fixture only when [`Standing::Publishing`]
/// applies.
///
/// # Errors
///
/// Returns a report if [`facade_locks`] fails, if the union can't implement
/// a published API or if the wire format generator rejects a lock.
pub fn outputs_from(inputs: &Inputs<'_>) -> Result<Vec<(String, String)>, String> {
    let Generation {
        locks,
        standings,
        accepted,
        ..
    } = facade_locks(inputs)?;
    let epoch = inputs.freeze.epoch;
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let mut fixtures: Vec<String> = Vec::new();
    for ((version, lock), standing) in locks.iter().zip(&standings) {
        let module = version.module();
        match standing {
            Standing::Derived => out.push((version.lock_path(), lock::render(&module, lock))),
            Standing::Publishing => out.push((
                version.lock_path(),
                lock::render_published(&module, lock, epoch),
            )),
            Standing::Frozen => {}
        }
        let is_head = lock.alias_of().is_none();
        if is_head && *standing != Standing::Derived {
            fixtures.push(module.clone());
            if *standing == Standing::Publishing {
                out.push((
                    consumer::fixture_path(&module),
                    consumer::generate_fixture(version, lock, epoch),
                ));
            }
        }
        let code = match lock.alias_of() {
            Some(target) => generate_alias(version, target),
            None => match generate_facade(
                version,
                lock,
                inputs.union,
                &served_versions(&module, &locks),
            ) {
                Ok(code) => code,
                Err(reasons) => {
                    errors.push(format!(
                        "the `{module}` facade cannot be generated from its lock:\n  {}",
                        reasons.join("\n  ")
                    ));
                    continue;
                }
            },
        };
        out.push((version.code_path(), code));
    }
    if !errors.is_empty() {
        return Err(errors.join("\n\n"));
    }
    out.push((FACADES_MOD_PATH.to_string(), generate_mod(&locks)));
    out.push((
        consumer::FIXTURES_MOD_PATH.to_string(),
        consumer::generate_fixtures_mod(&fixtures),
    ));
    out.push((
        MATRIX_PATH.to_string(),
        generate_matrix(
            &locks,
            inputs.union,
            &exemptions(&locks, inputs.union, &accepted),
        ),
    ));
    out.extend(wire_outputs(&locks, &standings)?);
    Ok(out)
}

/// Generates the schemas, readers, writers and tests for the published versions.
fn wire_outputs(
    locks: &[(Version, Lock)],
    standings: &[Standing],
) -> Result<Vec<(String, String)>, String> {
    let (published, unpublished): (Vec<_>, Vec<_>) = locks
        .iter()
        .zip(standings)
        .partition(|(_, standing)| **standing != Standing::Derived);
    let heads: Vec<wire::Head<'_>> = published
        .iter()
        .filter(|((_, lock), _)| lock.alias_of().is_none())
        .map(|((version, lock), _)| wire::Head {
            module: version.module(),
            lock,
            serves: served_versions(&version.module(), locks),
        })
        .collect();
    let unpublished: Vec<&Version> = unpublished.iter().map(|((v, _), _)| v).collect();
    wire::outputs(&heads, &unpublished)
}

/// Exceptions to the property tests that compare one facade with the union
/// and the feature table. Each exception comes from an [`Accepted`] record.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Exemption {
    /// Syntax kinds for which the facade may accept a different set of nodes
    /// or omit a variant of a dispatch enum.
    pub kinds: BTreeSet<String>,
    /// Value enums that may differ from the union's. The tests skip comparisons
    /// for accessors whose return types mention one of these enums.
    pub values: BTreeSet<String>,
}

/// Groups the exceptions for the property tests by module. A difference
/// accepted for an alias applies to the module that defines its types.
///
/// A node record exempts its syntax kind. A dispatch enum variant exempts
/// all the kinds of its node in either API. A value enum variant exempts
/// the entire value enum. Accessor and derive records add no exceptions.
pub fn exemptions(
    locks: &[(Version, Lock)],
    union: &Lock,
    accepted: &[(String, Line)],
) -> BTreeMap<String, Exemption> {
    let node_kinds = |lock: &Lock, node: &str| -> Vec<String> {
        lock.lines
            .iter()
            .filter_map(|l| match l {
                Line::Node { node: n, kind } if n == node => Some(kind.clone()),
                _ => None,
            })
            .collect()
    };
    let mut out: BTreeMap<String, Exemption> = BTreeMap::new();
    for (module, line) in accepted {
        let Some((_, lock)) = locks.iter().find(|(v, _)| v.module() == *module) else {
            continue;
        };
        let head = lock.alias_of().unwrap_or(module).to_string();
        let head_lock = locks
            .iter()
            .find(|(v, _)| v.module() == head)
            .map(|(_, l)| l);
        let entry = out.entry(head).or_default();
        match line {
            Line::Node { kind, .. } => {
                entry.kinds.insert(kind.clone());
            }
            Line::Enum { node, .. } => {
                entry.kinds.extend(node_kinds(union, node));
                if let Some(head_lock) = head_lock {
                    entry.kinds.extend(node_kinds(head_lock, node));
                }
            }
            Line::Value { name, .. } => {
                entry.values.insert(name.clone());
            }
            Line::AliasOf { .. } | Line::Derive { .. } | Line::Accessor { .. } => {}
        }
    }
    out
}

/// Path to the table used by the facade property tests, relative to the repository root.
pub const MATRIX_PATH: &str = "crates/cst/tests/all/facade_properties/matrix.rs";

/// Generates test cases for each version and pairs each facade's casts and
/// accessors with the corresponding operations in the union.
fn generate_matrix(
    locks: &[(Version, Lock)],
    union: &Lock,
    exemptions: &BTreeMap<String, Exemption>,
) -> String {
    let mut out = format!(
        "{HEADER}\n\
         //! The property tests use this table to compare each facade's node types,\n\
         //! dispatch enums and accessors with their counterparts in the union.\n\n\
         use borzoi_cst::language_version::LanguageVersion;\n\n\
         use super::{{Accessor, Cast, FacadeCase, UnionNode, View}};\n\n"
    );
    out.push_str("pub const VIEWS: &[View] = &[\n");
    for (version, lock) in locks {
        let module = version.module();
        let head = lock.alias_of().map_or(module.clone(), str::to_string);
        out.push_str(&format!(
            "view_case!({module}, {head}, LanguageVersion::{}),\n",
            version.variant
        ));
    }
    out.push_str("];\n\n");
    out.push_str("pub const UNION_NODES: &[UnionNode] = &[\n");
    for node in union.names().nodes {
        out.push_str(&format!("union_node!({node}),\n"));
    }
    out.push_str("];\n\n");
    out.push_str("pub const FACADES: &[FacadeCase] = &[\n");
    for (version, lock) in locks {
        if lock.alias_of().is_some() {
            continue;
        }
        let module = version.module();
        let served: Vec<String> = served_versions(&module, locks)
            .iter()
            .map(|v| format!("LanguageVersion::{}", v.variant))
            .collect();
        let names = lock.names();
        out.push_str(&format!(
            "FacadeCase {{\nmodule: \"{module}\",\nversions: &[{}],\ncasts: &[\n",
            served.join(", ")
        ));
        for name in names.nodes.iter().chain(&names.enums) {
            out.push_str(&format!("cast_case!({module}, {name}),\n"));
        }
        out.push_str("],\naccessors: &[\n");
        for line in &lock.lines {
            if let Line::Accessor {
                owner,
                name,
                shape,
                delegate,
            } = line
            {
                let form = if matches!(shape, Shape::Iter(_)) {
                    "iter"
                } else {
                    "one"
                };
                let delegate = delegate.as_deref().unwrap_or(name);
                out.push_str(&format!(
                    "accessor_case!({module}, {owner}, {name}, {delegate}, {form}, \"{}\"),\n",
                    shape.render()
                ));
            }
        }
        let exemption = exemptions.get(&module).cloned().unwrap_or_default();
        let kinds: Vec<String> = exemption
            .kinds
            .iter()
            .map(|k| format!("::borzoi_cst::syntax::SyntaxKind::{k}"))
            .collect();
        let values: Vec<String> = exemption
            .values
            .iter()
            .map(|v| format!("\"{v}\""))
            .collect();
        out.push_str(&format!(
            "],\nexempt_kinds: &[{}],\nexempt_values: &[{}],\n}},\n",
            kinds.join(", "),
            values.join(", ")
        ));
    }
    out.push_str("];\n");
    reformat(&out)
}

const HEADER: &str = "// Generated by `tools/astgen`. Do not edit by hand.\n\
                      // Regenerate with `cargo run -p borzoi-astgen --example generate`.\n";

/// Formats a version for display, such as `F# 8.0` or `F# preview`.
fn version_label(version: &Version) -> String {
    format!("F# {}", version.text)
}

/// Declares one module per version and enables each alias's target whenever
/// the alias is enabled.
fn generate_mod(locks: &[(Version, Lock)]) -> String {
    let mut out = format!(
        "{HEADER}\n\
         //! Typed syntax trees for each F# language version.\n\
         //!\n\
         //! Enable the Cargo feature with the module's name, such as `v8` for F# 8.\n\
         //! Use `unstable-preview` for `preview`. Enabling an alias also exposes the\n\
         //! module that defines its types.\n\n"
    );
    for (version, lock) in locks {
        let module = version.module();
        let features: Vec<String> = if lock.alias_of().is_some() {
            vec![version.cargo_feature()]
        } else {
            locks
                .iter()
                .filter(|(v, l)| v.module() == module || l.alias_of() == Some(module.as_str()))
                .map(|(v, _)| v.cargo_feature())
                .collect()
        };
        let cfg = if let [one] = &features[..] {
            format!("feature = \"{one}\"")
        } else {
            let all: Vec<String> = features
                .iter()
                .map(|f| format!("feature = \"{f}\""))
                .collect();
            format!("any({})", all.join(", "))
        };
        out.push_str(&format!("#[cfg({cfg})]\npub mod {module};\n"));
    }
    reformat(&out)
}

/// Generates a module that re-exports the types of an earlier version.
fn generate_alias(version: &Version, target: &str) -> String {
    reformat(&format!(
        "{HEADER}\n\
         //! Typed syntax trees for {fsharp}.\n\
         //!\n\
         //! Call `parse.view::<syntax::{module}::ParsedInput>()` to read a file parsed\n\
         //! with this language version. This module re-exports [`{target}`](super::{target}),\n\
         //! so you can pass its nodes directly to code that uses `{target}`.\n\n\
         pub use super::{target}::*;\n",
        fsharp = version_label(version),
        module = version.module(),
    ))
}

/// The union's node kinds, variants and accessor signatures, indexed by name.
struct Union<'a> {
    node_kinds: BTreeMap<&'a str, BTreeSet<&'a str>>,
    enum_variants: BTreeMap<&'a str, BTreeMap<&'a str, &'a str>>,
    value_variants: BTreeMap<&'a str, BTreeMap<&'a str, &'a Payload>>,
    accessors: BTreeMap<(&'a str, &'a str), &'a Shape>,
}

impl<'a> Union<'a> {
    fn new(lock: &'a Lock) -> Self {
        let mut u = Union {
            node_kinds: BTreeMap::new(),
            enum_variants: BTreeMap::new(),
            value_variants: BTreeMap::new(),
            accessors: BTreeMap::new(),
        };
        for line in &lock.lines {
            match line {
                Line::Node { node, kind } => {
                    u.node_kinds.entry(node).or_default().insert(kind);
                }
                Line::Enum {
                    name,
                    variant,
                    node,
                } => {
                    u.enum_variants
                        .entry(name)
                        .or_default()
                        .insert(variant, node);
                }
                Line::Value {
                    name,
                    variant,
                    payload,
                } => {
                    u.value_variants
                        .entry(name)
                        .or_default()
                        .insert(variant, payload);
                }
                Line::Accessor {
                    owner, name, shape, ..
                } => {
                    u.accessors.insert((owner, name), shape);
                }
                Line::AliasOf { .. } | Line::Derive { .. } => {}
            }
        }
        u
    }
}

/// The types and accessors that the facade's lock requires us to generate.
struct FacadeTypes<'a> {
    node_kinds: BTreeMap<&'a str, Vec<&'a str>>,
    enum_variants: BTreeMap<&'a str, Vec<(&'a str, &'a str)>>,
    value_variants: BTreeMap<&'a str, Vec<(&'a str, &'a Payload)>>,
    derives: BTreeMap<&'a str, Vec<&'a str>>,
    /// `(owner, [(method, shape, delegate)])`.
    accessors: BTreeMap<&'a str, Vec<(&'a str, &'a Shape, &'a str)>>,
}

impl<'a> FacadeTypes<'a> {
    fn new(lock: &'a Lock) -> Self {
        let mut own = FacadeTypes {
            node_kinds: BTreeMap::new(),
            enum_variants: BTreeMap::new(),
            value_variants: BTreeMap::new(),
            derives: BTreeMap::new(),
            accessors: BTreeMap::new(),
        };
        for line in &lock.lines {
            match line {
                Line::Node { node, kind } => own.node_kinds.entry(node).or_default().push(kind),
                Line::Enum {
                    name,
                    variant,
                    node,
                } => own
                    .enum_variants
                    .entry(name)
                    .or_default()
                    .push((variant, node)),
                Line::Value {
                    name,
                    variant,
                    payload,
                } => own
                    .value_variants
                    .entry(name)
                    .or_default()
                    .push((variant, payload)),
                Line::Derive { name, trait_ } => own.derives.entry(name).or_default().push(trait_),
                Line::Accessor {
                    owner,
                    name,
                    shape,
                    delegate,
                } => own.accessors.entry(owner).or_default().push((
                    name,
                    shape,
                    delegate.as_deref().unwrap_or(name),
                )),
                Line::AliasOf { .. } => {}
            }
        }
        own
    }
}

/// How to convert one element from the union to the facade.
#[derive(Clone)]
struct Conversion {
    /// Rust function or closure to call. `None` means the types already match.
    func: Option<String>,
    /// Whether the conversion can fail and therefore returns an `Option`.
    partial: bool,
}

/// Tracks the conversions the generated accessors need and which ones can fail.
struct ConversionPlan<'a> {
    union: &'a Union<'a>,
    own: &'a FacadeTypes<'a>,
    partial: BTreeMap<String, bool>,
    needed: BTreeSet<String>,
    errors: Vec<String>,
}

impl ConversionPlan<'_> {
    /// Returns whether conversion from the union to `name` can fail.
    fn conversion_can_fail(&mut self, name: &str) -> bool {
        if let Some(&p) = self.partial.get(name) {
            return p;
        }
        // Mark the conversion as fallible before visiting its fields in
        // case we encounter the same type recursively.
        self.partial.insert(name.to_string(), true);
        let p = if let Some(variants) = self.own.value_variants.get(name) {
            let union_count = self.union.value_variants.get(name).map_or(0, BTreeMap::len);
            let variants = variants.clone();
            union_count != variants.len()
                || variants.iter().any(|(_, payload)| {
                    payload_shapes(payload)
                        .into_iter()
                        .any(|s| self.field_conversion_can_fail(s))
                })
        } else {
            // A future union can add node kinds and dispatch variants that
            // the facade can't represent. Always generate a fallible cast
            // so such additions leave published code unchanged.
            true
        };
        self.partial.insert(name.to_string(), p);
        p
    }

    /// Checks whether a failed element conversion also prevents conversion of
    /// its enclosing field.
    fn field_conversion_can_fail(&mut self, s: &Shape) -> bool {
        match s {
            Shape::One(e) => self.element_conversion(e).partial,
            Shape::Option(_) | Shape::Iter(_) | Shape::Vec(_) => false,
        }
    }

    /// Plans the conversion of one element and records any required `from_union` methods.
    fn element_conversion(&mut self, e: &Elem) -> Conversion {
        match e {
            Elem::Node(n) => {
                self.needed.insert(n.clone());
                Conversion {
                    func: Some(format!("{n}::from_union")),
                    partial: true,
                }
            }
            Elem::Enum(n) | Elem::Value(n) => {
                self.needed.insert(n.clone());
                Conversion {
                    func: Some(format!("{n}::from_union")),
                    partial: self.conversion_can_fail(n),
                }
            }
            Elem::Tuple(items) => {
                let convs: Vec<Conversion> =
                    items.iter().map(|i| self.element_conversion(i)).collect();
                if convs.iter().all(|c| c.func.is_none()) {
                    return Conversion {
                        func: None,
                        partial: false,
                    };
                }
                let partial = convs.iter().any(|c| c.partial);
                let vars: Vec<String> = (0..convs.len()).map(|i| format!("x{i}")).collect();
                let parts: Vec<String> = convs
                    .iter()
                    .zip(&vars)
                    .map(|(c, v)| apply_conversion(c, v, partial))
                    .collect();
                let body = format!("({})", parts.join(", "));
                let body = if partial {
                    format!("Some({body})")
                } else {
                    body
                };
                Conversion {
                    func: Some(format!("|({})| {body}", vars.join(", "))),
                    partial,
                }
            }
            Elem::Token
            | Elem::Bool
            | Elem::Usize
            | Elem::I32
            | Elem::TextRange
            | Elem::StaticStr
            | Elem::String => Conversion {
                func: None,
                partial: false,
            },
        }
    }

    /// Builds the expression that converts `input` into a value of the facade's
    /// corresponding type. Set `inside_option` if the enclosing function can
    /// propagate a failed conversion with `?`.
    fn convert_field(
        &mut self,
        shape: &Shape,
        input: &str,
        inside_option: bool,
        what: &str,
    ) -> String {
        match shape {
            Shape::One(e) => {
                let conv = self.element_conversion(e);
                if conv.partial && !inside_option {
                    self.errors.push(format!(
                        "{what} requires a `{}` value, but this facade may be unable \
                         to represent it. Provide a handwritten conversion.",
                        shape.render()
                    ));
                }
                apply_conversion(&conv, input, inside_option)
            }
            Shape::Option(e) => {
                let conv = self.element_conversion(e);
                match conv.func {
                    None => input.to_string(),
                    Some(f) if conv.partial => format!("{input}.and_then({f})"),
                    Some(f) => format!("{input}.map({f})"),
                }
            }
            Shape::Iter(e) => {
                let conv = self.element_conversion(e);
                match conv.func {
                    None => input.to_string(),
                    Some(f) if conv.partial => format!("{input}.filter_map({f})"),
                    Some(f) => format!("{input}.map({f})"),
                }
            }
            Shape::Vec(e) => {
                let conv = self.element_conversion(e);
                match conv.func {
                    None => input.to_string(),
                    Some(f) if conv.partial => {
                        format!("{input}.into_iter().filter_map({f}).collect()")
                    }
                    Some(f) => format!("{input}.into_iter().map({f}).collect()"),
                }
            }
        }
    }
}

/// Applies the conversion to `input`. Adds `?` when the caller propagates failure.
fn apply_conversion(conv: &Conversion, input: &str, propagate: bool) -> String {
    match &conv.func {
        None => input.to_string(),
        Some(f) if f.starts_with('|') => {
            let call = format!("({f})({input})");
            if conv.partial && propagate {
                format!("{call}?")
            } else {
                call
            }
        }
        Some(f) if conv.partial && propagate => format!("{f}({input})?"),
        Some(f) => format!("{f}({input})"),
    }
}

fn payload_shapes(payload: &Payload) -> Vec<&Shape> {
    match payload {
        Payload::Unit => Vec::new(),
        Payload::Tuple(shapes) => shapes.iter().collect(),
        Payload::Named(fields) => fields.iter().map(|(_, s)| s).collect(),
    }
}

/// Returns the Rust type of an element in the generated module.
fn elem_type(e: &Elem) -> String {
    match e {
        Elem::Node(n) | Elem::Enum(n) | Elem::Value(n) => n.clone(),
        Elem::Token => "crate::syntax::SyntaxToken".to_string(),
        Elem::Bool => "bool".to_string(),
        Elem::Usize => "usize".to_string(),
        Elem::I32 => "i32".to_string(),
        Elem::TextRange => "crate::syntax::TextRange".to_string(),
        Elem::StaticStr => "&'static str".to_string(),
        Elem::String => "String".to_string(),
        Elem::Tuple(items) => {
            let items: Vec<String> = items.iter().map(elem_type).collect();
            format!("({})", items.join(", "))
        }
    }
}

/// Returns the Rust return type of an accessor in the generated module.
fn shape_type(s: &Shape) -> String {
    match s {
        Shape::One(e) => elem_type(e),
        Shape::Option(e) => format!("Option<{}>", elem_type(e)),
        Shape::Iter(e) => format!("impl Iterator<Item = {}> + '_", elem_type(e)),
        Shape::Vec(e) => format!("Vec<{}>", elem_type(e)),
    }
}

/// Looks up the documentation for a value enum and its variants in the generator's tables.
pub(super) fn value_docs(name: &str) -> Option<&'static crate::ValueEnum> {
    CATEGORIES
        .iter()
        .flat_map(|c| c.value_enums)
        .find(|v| v.name == name)
}

/// Lists the types, variants and accessors that the union can't supply for this facade.
fn check_against_union(own: &FacadeTypes<'_>, union: &Union<'_>, errors: &mut Vec<String>) {
    for (node, kinds) in &own.node_kinds {
        match union.node_kinds.get(node) {
            None => errors.push(format!("node `{node}` is not in the union")),
            Some(u) => {
                for kind in kinds {
                    if !u.contains(kind) {
                        errors.push(format!(
                            "the facade accepts `{kind}` as `{node}`, but the union rejects that cast"
                        ));
                    }
                }
            }
        }
    }
    for (name, variants) in &own.enum_variants {
        for (variant, node) in variants {
            if union.enum_variants.get(name).and_then(|v| v.get(variant)) != Some(node) {
                errors.push(format!(
                    "`{name}::{variant}({node})` is not a variant of the union's `{name}`"
                ));
            }
        }
    }
    for (name, variants) in &own.value_variants {
        for (variant, payload) in variants {
            if union.value_variants.get(name).and_then(|v| v.get(variant)) != Some(payload) {
                errors.push(format!(
                    "the union has no `{name}::{variant}` variant with the required fields"
                ));
            }
        }
    }
    for (owner, accessors) in &own.accessors {
        for (name, shape, delegate) in accessors {
            if union.accessors.get(&(*owner, *delegate)) != Some(shape) {
                errors.push(format!(
                    "accessor `{owner}::{name}` calls `{owner}::{delegate}` in the union, \
                     but that method is missing or returns a different type"
                ));
            }
        }
    }
}

/// Generates a Rust module for a version that defines its own types.
/// Pass the version itself first in `served`, followed by any aliases.
/// You can then call `Parse::view` on files parsed at any of those versions.
///
/// An accessor returns `None` for an optional child the facade can't
/// represent. An iterator or vector skips such children.
///
/// # Errors
///
/// Returns the reasons the union cannot implement this API. For example,
/// if an accessor must return a single node, there is no way to report a
/// missing child. Such an accessor needs a handwritten conversion.
pub fn generate_facade(
    version: &Version,
    lock: &Lock,
    union_lock: &Lock,
    served: &[&Version],
) -> Result<String, Vec<String>> {
    let union = Union::new(union_lock);
    let own = FacadeTypes::new(lock);
    let mut errors = Vec::new();
    check_against_union(&own, &union, &mut errors);
    if !own.enum_variants.contains_key("ParsedInput") {
        errors.push("the facade needs a `ParsedInput` enum for `Parse::view`".into());
    }
    let mut plan = ConversionPlan {
        union: &union,
        own: &own,
        partial: BTreeMap::new(),
        needed: BTreeSet::new(),
        errors: Vec::new(),
    };

    // Accessors first: they decide which types' `from_union` the code needs.
    let mut accessors = String::new();
    for (owner, methods) in &own.accessors {
        accessors.push_str(&format!("impl {owner} {{\n"));
        for (name, shape, delegate) in methods {
            let body = plan.convert_field(
                shape,
                &format!("self.0.{delegate}()"),
                false,
                &format!("accessor `{owner}::{name}`"),
            );
            accessors.push_str(&format!(
                "pub fn {name}(&self) -> {} {{ {body} }}\n",
                shape_type(shape)
            ));
        }
        accessors.push_str("}\n\n");
    }

    // A conversion can itself need another conversion. Keep generating
    // methods until all the required types have a `from_union` method.
    let mut conversions = String::new();
    let mut done: BTreeSet<String> = BTreeSet::new();
    while let Some(name) = plan.needed.iter().find(|n| !done.contains(*n)).cloned() {
        done.insert(name.clone());
        let partial = plan.conversion_can_fail(&name);
        let ret = if partial { "Option<Self>" } else { "Self" };
        let wrap = |body: String| {
            if partial {
                format!("Some({body})")
            } else {
                body
            }
        };
        if own.node_kinds.contains_key(name.as_str()) {
            // Every node conversion can fail (see `ConversionPlan::conversion_can_fail`).
            conversions.push_str(&format!(
                "impl {name} {{\n\
                 pub(crate) fn from_union(node: u::{name}) -> Option<Self> {{\n\
                 Self::can_cast(node.syntax().kind()).then_some(Self(node))\n}}\n}}\n\n"
            ));
        } else if let Some(variants) = own.enum_variants.get(name.as_str()) {
            let mut arms = String::new();
            for (variant, node) in variants {
                let conv = plan.element_conversion(&Elem::Node(node.to_string()));
                arms.push_str(&format!(
                    "u::{name}::{variant}(n) => {name}::{variant}({}),\n",
                    apply_conversion(&conv, "n", partial)
                ));
            }
            // Keep the fallback even if the union currently has no extra variants.
            arms.push_str("#[allow(unreachable_patterns)]\n_ => return None,\n");
            conversions.push_str(&format!(
                "impl {name} {{\n\
                 pub(crate) fn from_union(value: u::{name}) -> {ret} {{\n{}\n}}\n}}\n\n",
                wrap(format!("match value {{\n{arms}}}"))
            ));
        } else if let Some(variants) = own.value_variants.get(name.as_str()) {
            let mut arms = String::new();
            for (variant, payload) in variants {
                let what = format!("value `{name}::{variant}`");
                match payload {
                    Payload::Unit => {
                        arms.push_str(&format!("u::{name}::{variant} => {name}::{variant},\n"));
                    }
                    Payload::Tuple(shapes) => {
                        let vars: Vec<String> =
                            (0..shapes.len()).map(|i| format!("x{i}")).collect();
                        let exprs: Vec<String> = shapes
                            .iter()
                            .zip(&vars)
                            .map(|(s, v)| plan.convert_field(s, v, partial, &what))
                            .collect();
                        arms.push_str(&format!(
                            "u::{name}::{variant}({}) => {name}::{variant}({}),\n",
                            vars.join(", "),
                            exprs.join(", ")
                        ));
                    }
                    Payload::Named(fields) => {
                        let names: Vec<&str> = fields.iter().map(|(f, _)| f.as_str()).collect();
                        let exprs: Vec<String> = fields
                            .iter()
                            .map(|(f, s)| {
                                let expr = plan.convert_field(s, f, partial, &what);
                                if expr == *f {
                                    f.clone()
                                } else {
                                    format!("{f}: {expr}")
                                }
                            })
                            .collect();
                        arms.push_str(&format!(
                            "u::{name}::{variant} {{ {} }} => {name}::{variant} {{ {} }},\n",
                            names.join(", "),
                            exprs.join(", ")
                        ));
                    }
                }
            }
            if union
                .value_variants
                .get(name.as_str())
                .map_or(0, BTreeMap::len)
                != variants.len()
            {
                arms.push_str("_ => return None,\n");
            }
            conversions.push_str(&format!(
                "impl {name} {{\n\
                 pub(crate) fn from_union(value: u::{name}) -> {ret} {{\n{}\n}}\n}}\n\n",
                wrap(format!("match value {{\n{arms}}}"))
            ));
        }
    }
    errors.append(&mut plan.errors);
    if !errors.is_empty() {
        return Err(errors);
    }

    let module = version.module();
    let served_text: Vec<String> = served.iter().map(|v| version_label(v)).collect();
    let aliases: Vec<String> = served[1..]
        .iter()
        .map(|v| format!("`{}`", v.module()))
        .collect();
    let alias_note = if aliases.is_empty() {
        String::new()
    } else {
        format!(
            "\n//! {} {} this module's types.",
            aliases.join(" and "),
            if aliases.len() == 1 {
                "re-exports"
            } else {
                "re-export"
            },
        )
    };
    let mut out = format!(
        "{HEADER}// Inputs include `crates/cst/facades/{module}.lock` and the union's lock.\n\n\
         //! Typed syntax trees for {fsharp}.\n\
         //!\n\
         //! Call `parse.view::<syntax::{module}::ParsedInput>()` to read the root of a\n\
         //! parsed file. [`Parse::view`](crate::parser::Parse::view) accepts files\n\
         //! parsed with {served}.{alias_note}\n\
         //!\n\
         //! If the file uses syntax this API can't represent, an accessor for an\n\
         //! optional child returns `None` and a list of children skips that node.\n\
         //! Check [`Parse::errors`](crate::parser::Parse::errors) for diagnostics.\n\n\
         use crate::language_version::LanguageVersion;\n\
         use crate::syntax::union as u;\n\
         use crate::syntax::{{AstNode, SyntaxKind, SyntaxNode}};\n\n",
        fsharp = version_label(version),
        served = served_text.join(" or "),
    );

    for (node, kinds) in &own.node_kinds {
        out.push_str(&format!(
            "crate::syntax::facade_support::facade_node!({node}: {});\n",
            kinds.join(" | ")
        ));
    }
    out.push('\n');

    for (name, variants) in &own.enum_variants {
        let with_kinds: Vec<(&str, &str, Vec<String>)> = variants
            .iter()
            .map(|(variant, node)| {
                let kinds = own.node_kinds[node].iter().map(|k| k.to_string()).collect();
                (*variant, *node, kinds)
            })
            .collect();
        crate::gen_enum_with_kinds(name, &with_kinds, &mut out);
        let arms: Vec<String> = variants
            .iter()
            .map(|(variant, _)| {
                format!("{name}::{variant}(n) => u::{name}::{variant}(n.to_union()),")
            })
            .collect();
        out.push_str(&format!(
            "\nimpl {name} {{\n\
             /// Converts this value to the [`{name}`](crate::syntax::{name}) type shared by all versions.\n\
             #[cfg(feature = \"unstable-union\")]\n\
             pub fn to_union(&self) -> u::{name} {{\nmatch self {{\n{}\n}}\n}}\n}}\n\n",
            arms.join("\n")
        ));
    }

    for (name, variants) in &own.value_variants {
        let docs = value_docs(name);
        if let Some(docs) = docs {
            crate::push_doc(docs.doc, "", &mut out);
        }
        out.push_str(&format!(
            "#[derive({})]\npub enum {name} {{\n",
            own.derives
                .get(name)
                .map(|d| d.join(", "))
                .unwrap_or_default()
        ));
        for (variant, payload) in variants {
            if let Some(v) = docs.and_then(|d| d.variants.iter().find(|v| v.name == *variant)) {
                crate::push_doc(v.doc, "    ", &mut out);
            }
            match payload {
                Payload::Unit => out.push_str(&format!("    {variant},\n")),
                Payload::Tuple(shapes) => {
                    let types: Vec<String> = shapes.iter().map(shape_type).collect();
                    out.push_str(&format!("    {variant}({}),\n", types.join(", ")));
                }
                Payload::Named(fields) => {
                    let fields: Vec<String> = fields
                        .iter()
                        .map(|(f, s)| format!("{f}: {}", shape_type(s)))
                        .collect();
                    out.push_str(&format!("    {variant} {{ {} }},\n", fields.join(", ")));
                }
            }
        }
        out.push_str("}\n\n");
    }

    out.push_str(&conversions);
    out.push_str(&accessors);

    let versions: Vec<String> = served
        .iter()
        .map(|v| format!("LanguageVersion::{}", v.variant))
        .collect();
    out.push_str(&format!(
        "impl crate::syntax::view::Sealed for ParsedInput {{}}\n\n\
         impl crate::syntax::Facade for ParsedInput {{\n\
         const VERSIONS: &'static [LanguageVersion] = &[{}];\n}}\n",
        versions.join(", ")
    ));
    Ok(reformat(&out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::{Effect, Engaged, Modelling, Stage};

    fn union() -> Lock {
        crate::union_lock()
    }

    /// Builds publication settings with no accepted differences.
    fn freeze<'a>(published: &'a [&'a str], epoch: u32) -> Freeze<'a> {
        Freeze {
            published,
            epoch,
            accepted: &[],
        }
    }

    /// Checks all supported versions against the lock files in `disk`, keyed by module name.
    fn generation(
        rows: &[FeatureRow],
        union: &Lock,
        freeze: Freeze<'_>,
        disk: &BTreeMap<String, String>,
    ) -> Result<Generation, String> {
        let versions = versions();
        facade_locks(&Inputs {
            rows,
            union,
            versions: &versions,
            freeze,
            on_disk: &|v: &Version| disk.get(&v.module()).cloned(),
        })
    }

    /// Calls [`outputs_from`] and indexes the generated files by path.
    fn outputs_with(
        rows: &[FeatureRow],
        union: &Lock,
        versions: &[Version],
        freeze: Freeze<'_>,
        disk: &dyn Fn(&Version) -> Option<String>,
    ) -> Result<BTreeMap<String, String>, String> {
        outputs_from(&Inputs {
            rows,
            union,
            versions,
            freeze,
            on_disk: disk,
        })
        .map(|out| out.into_iter().collect())
    }

    /// Returns the lock files from the generator's output, keyed by module name.
    fn generated_locks(out: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        versions()
            .iter()
            .filter_map(|v| {
                out.get(&v.lock_path())
                    .map(|text| (v.module(), text.clone()))
            })
            .collect()
    }

    /// Simulates the first publication of these versions and returns the lock files.
    fn published_disk(published: &[&str], epoch: u32) -> BTreeMap<String, String> {
        let rows = features::feature_table();
        let out = outputs_with(
            &rows,
            &union(),
            &versions(),
            freeze(published, epoch),
            &|_| None,
        )
        .unwrap();
        generated_locks(&out)
    }

    const UP_TO_V8: &[&str] = &["v4_6", "v4_7", "v5", "v6", "v7", "v8"];

    #[test]
    fn version_modules_and_features() {
        let names: Vec<(String, String)> = versions()
            .iter()
            .map(|v| (v.module(), v.cargo_feature()))
            .collect();
        let modules: Vec<&str> = names.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            modules,
            [
                "v4_6", "v4_7", "v5", "v6", "v7", "v8", "v9", "v10", "v11", "preview"
            ]
        );
        assert_eq!(names.last().unwrap().1, "unstable-preview");
        for v in versions() {
            assert_eq!(v.decimal, features::version_decimal(v.text), "{}", v.text);
        }
    }

    /// Publish the facades, then generate them again from the saved locks.
    /// The Rust code must be identical and the second run must leave the
    /// published locks and fixtures untouched.
    #[test]
    fn a_published_lock_round_trips() {
        let rows = features::feature_table();
        let union = union();
        let versions = versions();
        let derived = outputs_with(&rows, &union, &versions, freeze(&[], 1), &|_| None).unwrap();
        let publishing =
            outputs_with(&rows, &union, &versions, freeze(UP_TO_V8, 1), &|_| None).unwrap();
        let disk = generated_locks(&publishing);
        let frozen = outputs_with(&rows, &union, &versions, freeze(UP_TO_V8, 1), &|v| {
            disk.get(&v.module()).cloned()
        })
        .unwrap();
        for v in &versions {
            let module = v.module();
            let published = UP_TO_V8.contains(&module.as_str());
            let lock = &publishing[&v.lock_path()];
            assert_eq!(
                lock::freeze_epoch(lock).unwrap(),
                published.then_some(1),
                "{module}"
            );
            assert_eq!(
                lock::parse(lock).unwrap(),
                lock::parse(&derived[&v.lock_path()]).unwrap()
            );
            assert_eq!(frozen.contains_key(&v.lock_path()), !published, "{module}");
            assert_eq!(derived[&v.code_path()], frozen[&v.code_path()], "{module}");
            assert_eq!(publishing[&v.code_path()], frozen[&v.code_path()]);
        }
        let fixtures: Vec<&String> = publishing
            .keys()
            .filter(|p| p.starts_with(consumer::FIXTURES_DIR) && !p.ends_with("mod.rs"))
            .collect();
        // One per distinct published facade: each published lock that is not
        // an alias.
        let mut heads: Vec<String> = versions
            .iter()
            .filter(|v| UP_TO_V8.contains(&v.module().as_str()))
            .filter(|v| {
                lock::parse(&publishing[&v.lock_path()])
                    .unwrap()
                    .alias_of()
                    .is_none()
            })
            .map(|v| consumer::fixture_path(&v.module()))
            .collect();
        heads.sort();
        assert!(heads.len() > 1, "{heads:?}");
        assert_eq!(fixtures, heads.iter().collect::<Vec<_>>());
        assert!(
            !frozen
                .keys()
                .any(|p| p.starts_with(consumer::FIXTURES_DIR) && !p.ends_with("mod.rs"))
        );
        assert_eq!(
            frozen[consumer::FIXTURES_MOD_PATH],
            publishing[consumer::FIXTURES_MOD_PATH]
        );
    }

    /// Check that each version exposes a subset of the union. For example,
    /// `WhileBangExpr` appears in F# 8 and is absent from F# 7.
    #[test]
    fn derived_locks_restrict_the_union() {
        let rows = features::feature_table();
        let union = union();
        let undelegated = |line: &Line| match line {
            Line::Accessor {
                owner, name, shape, ..
            } => Line::Accessor {
                owner: owner.clone(),
                name: name.clone(),
                shape: shape.clone(),
                delegate: None,
            },
            other => other.clone(),
        };
        let generation = generation(&rows, &union, freeze(&[], 1), &BTreeMap::new()).unwrap();
        assert!(generation.standings.iter().all(|s| *s == Standing::Derived));
        for (version, lock) in generation.locks {
            for line in &lock.lines {
                if !matches!(line, Line::AliasOf { .. }) {
                    assert!(
                        union.lines.contains(&undelegated(line)),
                        "{}: the union has no record matching {line:?}",
                        version.module()
                    );
                }
            }
        }
        let v8 = derived_lock(&union, &rows, 8.0);
        assert!(!v8.names().nodes.contains("WithNullType"));
        assert!(v8.names().nodes.contains("IntersectionType"));
        assert!(v8.names().nodes.contains("DotLambdaExpr"));
        let v7 = derived_lock(&union, &rows, 7.0);
        assert!(!v7.names().nodes.contains("WhileBangExpr"));
        assert!(!v7.names().nodes.contains("DotLambdaExpr"));
        assert!(v7.names().nodes.contains("InterpStringExpr"));
        let v4_7 = derived_lock(&union, &rows, 4.7);
        assert!(!v4_7.names().nodes.contains("InterpStringExpr"));
        let v9 = derived_lock(&union, &rows, 9.0);
        assert!(!v9.names().nodes.contains("IndexFromEndExpr"));
        let preview = derived_lock(&union, &rows, 9999.0);
        assert!(preview.names().nodes.contains("IndexFromEndExpr"));
        assert!(v9.lines.is_subset(&preview.lines));
    }

    /// Compare an existing lock with an older, equal or newer generator epoch.
    /// Also check whether a version can be withdrawn.
    #[test]
    fn freeze_epoch_controls_when_locks_are_rewritten() {
        let rows = features::feature_table();
        let union = union();
        let disk = published_disk(UP_TO_V8, 2);
        let standing = |epoch: u32| {
            let g = generation(&rows, &union, freeze(UP_TO_V8, epoch), &disk).unwrap();
            g.standings[5]
        };
        assert_eq!(standing(2), Standing::Frozen);
        assert_eq!(standing(3), Standing::Publishing);
        let newer = generation(&rows, &union, freeze(UP_TO_V8, 1), &disk).unwrap_err();
        assert!(newer.contains("after FREEZE_EPOCH"), "{newer}");
        let withdrawn = generation(&rows, &union, freeze(&["v4_6"], 2), &disk).unwrap_err();
        assert!(
            withdrawn.contains("`v8` is not in PUBLISHED"),
            "{withdrawn}"
        );
        // A bump withdraws a facade without complaint.
        let bumped = generation(&rows, &union, freeze(&["v4_6"], 3), &disk).unwrap();
        assert_eq!(bumped.standings[5], Standing::Derived);
    }

    /// Reject an alias of an unpublished version, preview and unknown versions.
    #[test]
    fn publication_rejects_invalid_versions_and_aliases() {
        let rows = features::feature_table();
        let union = union();
        let none = BTreeMap::new();
        for (published, needle) in [
            (&["v4_7"][..], "which is not published"),
            (&["preview"][..], "`preview` is never published"),
            (&["v99"][..], "PUBLISHED names `v99`"),
        ] {
            let e = generation(&rows, &union, freeze(published, 1), &none).unwrap_err();
            assert!(e.contains(needle), "{published:?}: {e}");
        }
    }

    /// Returns published locks through F# 8 with `edit` applied to the F# 8 lock.
    fn v8_disk(edit: impl FnOnce(&mut Lock)) -> BTreeMap<String, String> {
        let mut disk = published_disk(UP_TO_V8, 1);
        let mut lock = lock::parse(&disk["v8"]).unwrap();
        edit(&mut lock);
        disk.insert("v8".to_string(), lock::render_published("v8", &lock, 1));
        disk
    }

    /// Builds two related enums and accessors for them on `ParenType`.
    /// `SyntheticItem` wraps an existing node and optionally a new node.
    /// `SyntheticValue` carries a `SyntheticItem` and derives two traits.
    fn new_enum_lines(old_node: &str, new_node: Option<&str>) -> BTreeSet<Line> {
        let s = String::from;
        let mut lines: BTreeSet<Line> = [
            Line::Enum {
                name: s("SyntheticItem"),
                variant: s("Old"),
                node: s(old_node),
            },
            Line::Value {
                name: s("SyntheticValue"),
                variant: s("Plain"),
                payload: Payload::Unit,
            },
            Line::Value {
                name: s("SyntheticValue"),
                variant: s("Item"),
                payload: Payload::Tuple(vec![Shape::One(Elem::Enum(s("SyntheticItem")))]),
            },
            Line::Derive {
                name: s("SyntheticValue"),
                trait_: s("Debug"),
            },
            Line::Derive {
                name: s("SyntheticValue"),
                trait_: s("Clone"),
            },
            Line::Accessor {
                owner: s("ParenType"),
                name: s("synthetic_items"),
                shape: Shape::Iter(Elem::Enum(s("SyntheticItem"))),
                delegate: None,
            },
            Line::Accessor {
                owner: s("ParenType"),
                name: s("synthetic_value"),
                shape: Shape::Option(Elem::Value(s("SyntheticValue"))),
                delegate: None,
            },
        ]
        .into();
        if let Some(node) = new_node {
            lines.insert(Line::Enum {
                name: s("SyntheticItem"),
                variant: s("New"),
                node: s(node),
            });
        }
        lines
    }

    /// Gives an accessor the same delegate it would get in a derived lock.
    fn delegated(line: &Line) -> Line {
        match line {
            Line::Accessor {
                owner, name, shape, ..
            } => Line::Accessor {
                owner: owner.clone(),
                name: name.clone(),
                shape: shape.clone(),
                delegate: Some(name.clone()),
            },
            other => other.clone(),
        }
    }

    /// Selects the records for one module.
    fn lines_of(list: &[(String, Line)], module: &str) -> BTreeSet<Line> {
        list.iter()
            .filter(|(m, _)| m == module)
            .map(|(_, l)| l.clone())
            .collect()
    }

    /// Checks that only frozen versions with their own types have optional or
    /// unavailable records. Adding all optional records must leave each lock
    /// valid, and no record can appear on both lists.
    fn assert_optional_additions_are_valid(g: &Generation) {
        let heads: BTreeMap<String, &Lock> = g
            .locks
            .iter()
            .zip(&g.standings)
            .filter(|((_, l), s)| **s == Standing::Frozen && l.alias_of().is_none())
            .map(|((v, l), _)| (v.module(), l))
            .collect();
        for (module, _) in g.opt_in.iter().chain(&g.not_offered) {
            assert!(
                heads.contains_key(module),
                "{module} must be a frozen facade with its own types"
            );
        }
        for (module, lock) in heads {
            let opt_in = lines_of(&g.opt_in, &module);
            let not_offered = lines_of(&g.not_offered, &module);
            let both: Vec<&Line> = opt_in.intersection(&not_offered).collect();
            assert!(
                both.is_empty(),
                "{module} lists {both:?} as both optional and unavailable"
            );
            let mut appended = lock.clone();
            appended.lines.extend(opt_in);
            assert_eq!(appended.check(), Vec::<String>::new(), "{module}");
        }
    }

    #[test]
    fn checked_in_locks_can_accept_all_optional_additions() {
        let g = checked_in_generation(&features::feature_table(), &union())
            .unwrap_or_else(|e| panic!("{e}"));
        assert_optional_additions_are_valid(&g);
    }

    /// Remove every accessor and derive record from the frozen F# 8 lock.
    /// The generator should list exactly those records as optional additions.
    #[test]
    fn removed_accessors_and_derives_reappear_as_optional_additions() {
        let rows = features::feature_table();
        let union = union();
        let mut removed = BTreeSet::new();
        let disk = v8_disk(|lock| {
            lock.lines.retain(|l| {
                let keep = !matches!(l, Line::Accessor { .. } | Line::Derive { .. });
                if !keep {
                    removed.insert(l.clone());
                }
                keep
            });
        });
        assert!(removed.len() > 100, "{}", removed.len());
        let g =
            generation(&rows, &union, freeze(UP_TO_V8, 1), &disk).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(lines_of(&g.opt_in, "v8"), removed);
        assert_eq!(lines_of(&g.not_offered, "v8"), BTreeSet::new());
        assert_optional_additions_are_valid(&g);
    }

    fn first_paren_type_accessor(lock: &Lock) -> Line {
        lock.lines
            .iter()
            .find(|l| matches!(l, Line::Accessor { owner, .. } if owner == "ParenType"))
            .cloned()
            .unwrap()
    }

    /// Check which differences require a decision, what the diagnostic says
    /// and when an entry in `ACCEPTED_DIVERGENCES` becomes obsolete.
    #[test]
    fn generation_requires_review_of_incompatible_changes() {
        let rows = features::feature_table();
        let union = union();
        let run = |union: &Lock, disk: &BTreeMap<String, String>, accepted: &[Accepted]| {
            generation(
                &rows,
                union,
                Freeze {
                    published: UP_TO_V8,
                    epoch: 1,
                    accepted,
                },
                disk,
            )
        };
        let clean = published_disk(UP_TO_V8, 1);

        // Existing callers can ignore a new accessor or derived trait.
        let mut missing = None;
        let disk = v8_disk(|lock| {
            let line = first_paren_type_accessor(lock);
            lock.lines.remove(&line);
            missing = Some(line);
        });
        let g = run(&union, &disk, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(g.opt_in, [("v8".to_string(), missing.unwrap())]);
        let mut grown = union.clone();
        grown.lines.insert(Line::Derive {
            name: "TupleSegment".to_string(),
            trait_: "Ord".to_string(),
        });
        let g = run(&grown, &clean, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert!(
            g.opt_in
                .iter()
                .any(|(m, l)| m == "v8"
                    && matches!(l, Line::Derive { trait_, .. } if trait_ == "Ord")),
            "{:?}",
            g.opt_in
        );

        // A kind the frozen lock does not cast: a new one for its node, or a
        // new node type in the union.
        let disk = v8_disk(|lock| {
            lock.lines.remove(&Line::Node {
                node: "AppExpr".to_string(),
                kind: "INFIX_APP_EXPR".to_string(),
            });
        });
        let e = run(&union, &disk, &[]).unwrap_err();
        assert!(e.contains("facade would silently skip these nodes"), "{e}");
        assert!(e.contains("node\tAppExpr\tINFIX_APP_EXPR"), "{e}");
        let mut grown = union.clone();
        grown.lines.insert(Line::Node {
            node: "FreshNode".to_string(),
            kind: "FRESH_NODE".to_string(),
        });
        let e = run(&grown, &clean, &[]).unwrap_err();
        assert!(e.contains("node\tFreshNode\tFRESH_NODE"), "{e}");

        // Callers may match every variant of Expr. Omitting a new variant
        // in this facade needs an explicit explanation.
        let disk = v8_disk(|lock| {
            lock.lines
                .retain(|l| !matches!(l, Line::Enum { variant, .. } if variant == "WhileBang"));
        });
        let blocked = "enum\tExpr\tWhileBang\tWhileBangExpr";
        let e = run(&union, &disk, &[]).unwrap_err();
        assert!(e.contains("would break exhaustive matches"), "{e}");
        assert!(e.contains(blocked), "{e}");
        let accepted = [Accepted {
            module: "v8",
            line: blocked,
            reason: "test",
        }];
        assert!(run(&union, &disk, &accepted).is_ok());

        // An entirely new enum has no callers in any frozen facade. Keep
        // that enum and any methods returning it out of all frozen locks.
        let fresh = new_enum_lines("AppExpr", None);
        let mut grown = union.clone();
        grown.lines.extend(fresh.iter().cloned());
        let g = run(&grown, &clean, &[]).unwrap_or_else(|e| panic!("{e}"));
        let expected: BTreeSet<Line> = fresh.iter().map(delegated).collect();
        for module in ["v4_6", "v5", "v8"] {
            assert_eq!(lines_of(&g.not_offered, module), expected, "{module}");
            assert_eq!(lines_of(&g.opt_in, module), BTreeSet::new(), "{module}");
        }
        assert_optional_additions_are_valid(&g);
        // Once we record a decision about one of the variants, we must
        // review each additional variant as well.
        let accepted_enum = [Accepted {
            module: "v8",
            line: "enum\tSyntheticItem\tOld\tAppExpr",
            reason: "test",
        }];
        let g = run(&grown, &clean, &accepted_enum).unwrap_or_else(|e| panic!("{e}"));
        assert!(
            !lines_of(&g.not_offered, "v8")
                .iter()
                .any(|l| matches!(l, Line::Enum { .. })),
            "{:?}",
            g.not_offered
        );
        let mut two = grown.clone();
        two.lines.insert(Line::Enum {
            name: "SyntheticItem".to_string(),
            variant: "Paren".to_string(),
            node: "ParenExpr".to_string(),
        });
        let e = run(&two, &clean, &accepted_enum).unwrap_err();
        assert!(e.contains("enum\tSyntheticItem\tParen\tParenExpr"), "{e}");
        assert!(run(&two, &clean, &[]).is_ok());

        // Only the F# 8 property tests should skip this syntax kind.
        let out = outputs_with(
            &rows,
            &union,
            &versions(),
            Freeze {
                published: UP_TO_V8,
                epoch: 1,
                accepted: &accepted,
            },
            &|v| disk.get(&v.module()).cloned(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let matrix = &out[MATRIX_PATH];
        assert_eq!(
            matrix
                .matches("::borzoi_cst::syntax::SyntaxKind::WHILE_BANG_EXPR")
                .count(),
            1,
            "{matrix}"
        );
        let v8_case = &matrix[matrix.find("module: \"v8\"").unwrap()..];
        let v8_case = &v8_case[..v8_case.find("FacadeCase {").unwrap_or(v8_case.len())];
        assert!(v8_case.contains("SyntaxKind::WHILE_BANG_EXPR"), "{v8_case}");

        // The F# 9 lock exposes types that F# 8 should omit.
        let v9 = derived_lock(&union, &rows, 9.0);
        let disk = v8_disk(|lock| *lock = v9.clone());
        let e = run(&union, &disk, &[]).unwrap_err();
        assert!(
            e.contains("lock includes records that astgen no longer derives"),
            "{e}"
        );
        assert!(e.contains("node\tWithNullType\tWITH_NULL_TYPE"), "{e}");

        // An accessor the lock names whose union delegate changed shape.
        let mut reshaped = union.clone();
        let Line::Accessor {
            owner, name, shape, ..
        } = first_paren_type_accessor(&lock::parse(&clean["v8"]).unwrap())
        else {
            unreachable!()
        };
        reshaped.lines.remove(&Line::Accessor {
            owner: owner.clone(),
            name: name.clone(),
            shape: shape.clone(),
            delegate: None,
        });
        reshaped.lines.insert(Line::Accessor {
            owner: owner.clone(),
            name: name.clone(),
            shape: Shape::One(Elem::Bool),
            delegate: None,
        });
        let e = run(&reshaped, &clean, &[]).unwrap_err();
        assert!(
            e.contains("lock includes records that astgen no longer derives"),
            "{e}"
        );
        assert!(e.contains(&format!("accessor\t{owner}\t{name}")), "{e}");

        // A stale acceptance.
        let e = run(&union, &clean, &accepted).unwrap_err();
        assert!(e.contains("no longer describes a difference"), "{e}");

        // A published accessor can delegate to a renamed union method.
        let disk = v8_disk(|lock| {
            let Line::Accessor {
                owner, name, shape, ..
            } = first_paren_type_accessor(lock)
            else {
                unreachable!()
            };
            lock.lines.insert(Line::Accessor {
                owner,
                name: format!("old_{name}"),
                shape,
                delegate: Some(name),
            });
        });
        assert!(run(&union, &disk, &[]).is_ok());
    }

    /// Check the alias between F# 9 and F# 10 with neither, one or both versions published.
    #[test]
    fn unpublished_versions_cannot_alias_published_versions() {
        let rows = features::feature_table();
        let union = union();
        let disk = published_disk(UP_TO_V8, 1);
        let g = generation(&rows, &union, freeze(UP_TO_V8, 1), &disk).unwrap();
        let alias_of = |g: &Generation, module: &str| {
            g.locks
                .iter()
                .find(|(v, _)| v.module() == module)
                .and_then(|(_, l)| l.alias_of().map(str::to_string))
        };
        // F# 9 adds `WithNull`. F# 10 uses the same types as F# 9.
        assert_eq!(alias_of(&g, "v10"), Some("v9".to_string()));
        let published = &["v4_6", "v4_7", "v5", "v6", "v7", "v8", "v9"];
        let disk = published_disk(published, 1);
        let g = generation(&rows, &union, freeze(published, 1), &disk).unwrap();
        assert_eq!(alias_of(&g, "v10"), None, "an unpublished v10");
        let mut one_more = published.to_vec();
        one_more.push("v10");
        let g = generation(&rows, &union, freeze(&one_more, 1), &disk).unwrap();
        assert_eq!(g.standings[7], Standing::Publishing);
        assert_eq!(alias_of(&g, "v10"), Some("v9".to_string()), "v10 published");
    }

    /// Reset the epoch and make `v9` an alias of `v8`. Only `v9`'s fixture
    /// and wire format files should become obsolete.
    #[test]
    fn turning_a_facade_into_an_alias_retires_its_fixture_and_wire_files() {
        let mut rows = features::feature_table();
        let union = union();
        let published = &["v4_6", "v4_7", "v5", "v6", "v7", "v8", "v9"];
        let disk = published_disk(published, 1);
        let present: Vec<String> = ["v4_6", "v5", "v8", "v9"].map(String::from).into();
        let g = generation(&rows, &union, freeze(published, 1), &disk).unwrap();
        assert_eq!(obsolete_fixtures(&g, &present), Vec::<String>::new());
        // Without nullness checking, F# 9 and F# 8 have the same API.
        let row = rows
            .iter_mut()
            .find(|r| r.kinds().any(|k| k == "WITH_NULL_TYPE"))
            .unwrap();
        row.engaged = Engaged::Deferred("test".to_string());
        let g = generation(&rows, &union, freeze(published, 2), &disk).unwrap();
        assert_eq!(
            g.locks[6].1.alias_of(),
            Some("v8"),
            "{:?}",
            g.locks[6].1.alias_of()
        );
        assert_eq!(
            obsolete_fixtures(&g, &present),
            [
                "crates/cst/tests/all/facade_consumers/v9.rs",
                "crates/syntax-wire/schemas/v9.txt",
                "crates/syntax-wire/src/generated/v9.rs",
                "crates/syntax-wire/src/generated/write/v9.rs",
            ]
        );
    }

    /// Check that the property table pairs an old accessor name in the facade
    /// with its new name in the union.
    #[test]
    fn property_tests_use_the_renamed_union_accessor() {
        let rows = features::feature_table();
        let union = union();
        let disk = v8_disk(|lock| {
            let Line::Accessor {
                owner, name, shape, ..
            } = first_paren_type_accessor(lock)
            else {
                unreachable!()
            };
            lock.lines.insert(Line::Accessor {
                owner,
                name: format!("old_{name}"),
                shape,
                delegate: Some(name),
            });
        });
        let out = outputs_with(&rows, &union, &versions(), freeze(UP_TO_V8, 1), &|v| {
            disk.get(&v.module()).cloned()
        })
        .unwrap_or_else(|e| panic!("{e}"));
        let Line::Accessor { owner, name, .. } =
            first_paren_type_accessor(&lock::parse(&disk["v8"]).unwrap())
        else {
            unreachable!()
        };
        let needle = format!("accessor_case!(v8, {owner}, old_{name}, {name}, ");
        assert!(out[MATRIX_PATH].contains(&needle), "no {needle:?}");
    }

    /// Make a feature available in F# 4.7 but absent in F# 4.6. That should
    /// invalidate the alias between the two versions.
    #[test]
    fn frozen_aliases_must_still_have_matching_apis() {
        let mut rows = features::feature_table();
        let union = union();
        let disk = published_disk(UP_TO_V8, 1);
        assert!(generation(&rows, &union, freeze(UP_TO_V8, 1), &disk).is_ok());
        let row = rows
            .iter_mut()
            .find(|r| r.kinds().any(|k| k == "WHILE_BANG_EXPR"))
            .unwrap();
        row.introduced = "4.7".to_string();
        let e = generation(&rows, &union, freeze(UP_TO_V8, 1), &disk).unwrap_err();
        assert!(e.contains("frozen as an alias of `v4_6`"), "{e}");
        assert!(e.contains("WhileBangExpr"), "{e}");
    }

    /// Simulate F# 12 by adding an expression kind, an accessor for an existing
    /// type and two enums with accessors. F# 12 and preview should expose the
    /// new syntax. Every published facade should keep exactly the same code
    /// and offer the new accessor for the existing type as an optional addition.
    #[test]
    fn a_new_language_version_leaves_every_published_facade_byte_identical() {
        let rows = features::feature_table();
        let union = union();
        let versions = versions();
        let real = outputs_with(&rows, &union, &versions, CURRENT_FREEZE, &checked_in_lock)
            .unwrap_or_else(|e| panic!("{e}"));

        let mut fake_rows = rows.clone();
        fake_rows.push(FeatureRow {
            name: "SyntheticFeature".to_string(),
            introduced: "12.0".to_string(),
            retired: None,
            stages: vec![Stage::Parse],
            effects: vec![Effect::Diagnose],
            borzoi: vec![Modelling::Kind("SYNTHETIC_EXPR".to_string())],
            engaged: Engaged::Live,
            sites: Vec::new(),
            display_name: "synthetic feature".to_string(),
            notes: String::new(),
        });
        let new_variant = Line::Enum {
            name: "SyntheticItem".to_string(),
            variant: "New".to_string(),
            node: "SyntheticExpr".to_string(),
        };
        let added: BTreeSet<Line> = [
            Line::Node {
                node: "SyntheticExpr".to_string(),
                kind: "SYNTHETIC_EXPR".to_string(),
            },
            Line::Enum {
                name: "Expr".to_string(),
                variant: "Synthetic".to_string(),
                node: "SyntheticExpr".to_string(),
            },
            new_variant.clone(),
        ]
        .into();
        let new_enums = new_enum_lines("AppExpr", Some("SyntheticExpr"));
        let mut fake_union = union.clone();
        fake_union.lines.extend(added.iter().cloned());
        fake_union.lines.extend(new_enums.iter().cloned());
        let accessor = |delegate: Option<String>| Line::Accessor {
            owner: "ParenType".to_string(),
            name: "synthetic_child".to_string(),
            shape: Shape::Option(Elem::Enum("Expr".to_string())),
            delegate,
        };
        fake_union.lines.insert(accessor(None));
        let v12 = Version {
            text: "12.0",
            variant: "V12_0",
            decimal: 12.0,
        };
        let mut fake_versions = versions.clone();
        fake_versions.insert(versions.len() - 1, v12);
        let fake = outputs_with(
            &fake_rows,
            &fake_union,
            &fake_versions,
            CURRENT_FREEZE,
            &checked_in_lock,
        )
        .unwrap_or_else(|e| panic!("{e}"));

        assert!(!PUBLISHED.is_empty());
        for module in PUBLISHED {
            let v = versions.iter().find(|v| v.module() == *module).unwrap();
            for path in [v.code_path(), v.lock_path(), consumer::fixture_path(module)] {
                assert_eq!(
                    real.get(&path),
                    fake.get(&path),
                    "{path} moved with a new language version"
                );
            }
        }

        let generation_of = |rows: &[FeatureRow], union: &Lock, versions: &[Version]| {
            facade_locks(&Inputs {
                rows,
                union,
                versions,
                freeze: CURRENT_FREEZE,
                on_disk: &checked_in_lock,
            })
            .unwrap()
        };
        let real_generation = generation_of(&rows, &union, &versions);
        let fake_generation = generation_of(&fake_rows, &fake_union, &fake_versions);
        let new_enums_derived: BTreeSet<Line> = new_enums.iter().map(delegated).collect();
        // Compare F# 12 with the latest numbered version using the same
        // union. Compare preview with its API before adding F# 12.
        let latest = derived_lock(
            &fake_union,
            &fake_rows,
            versions[versions.len() - 2].decimal,
        );
        for (module, before) in [
            ("v12", &latest),
            ("preview", resolved_lock(&real_generation, "preview")),
        ] {
            let lock = resolved_lock(&fake_generation, module);
            let mut expected = added.clone();
            if module == "preview" {
                expected.insert(accessor(Some("synthetic_child".to_string())));
                expected.extend(new_enums_derived.iter().cloned());
            }
            assert_eq!(
                lock.lines
                    .difference(&before.lines)
                    .cloned()
                    .collect::<BTreeSet<_>>(),
                expected,
                "{module}"
            );
            assert!(before.lines.is_subset(&lock.lines), "{module}");
            assert!(new_enums_derived.is_subset(&lock.lines), "{module}");
        }
        let v12_code = &fake[&v12.code_path()];
        for needle in [
            "Synthetic(SyntheticExpr)",
            "Old(AppExpr)",
            "New(SyntheticExpr)",
            "pub enum SyntheticValue",
            "pub fn synthetic_items(",
            "pub fn synthetic_value(",
        ] {
            assert!(
                v12_code.contains(needle),
                "the v12 facade has no {needle:?}"
            );
        }
        let frozen_heads: BTreeSet<String> = fake_generation
            .locks
            .iter()
            .zip(&fake_generation.standings)
            .filter(|((_, l), s)| **s == Standing::Frozen && l.alias_of().is_none())
            .map(|((v, _), _)| v.module())
            .collect();
        assert!(!frozen_heads.is_empty());
        let mut not_offered = new_enums_derived.clone();
        not_offered.remove(&new_variant);
        for module in &frozen_heads {
            let opt_in = lines_of(&fake_generation.opt_in, module);
            assert!(
                opt_in.contains(&accessor(Some("synthetic_child".to_string()))),
                "{module}"
            );
            assert!(opt_in.is_disjoint(&new_enums_derived), "{module}");
            // The newly unavailable records should all belong to the new enums.
            let mut expected = lines_of(&real_generation.not_offered, module);
            expected.extend(not_offered.iter().cloned());
            assert_eq!(
                lines_of(&fake_generation.not_offered, module),
                expected,
                "{module}"
            );
        }
        assert_optional_additions_are_valid(&fake_generation);
    }

    /// Compare the output before and after retiring features. Try the actual
    /// retirements, retiring `WhileBang` and retiring every feature at once.
    #[test]
    fn a_retired_feature_leaves_every_facade_byte_identical() {
        let checked_in = features::feature_table();
        let union = union();
        let versions = versions();
        let generate = |rows: &[FeatureRow]| {
            outputs_with(rows, &union, &versions, CURRENT_FREEZE, &checked_in_lock)
                .unwrap_or_else(|e| panic!("{e}"))
        };
        let mut unretired = checked_in.clone();
        unretired.iter_mut().for_each(|r| r.retired = None);
        let real = generate(&unretired);
        let retire = |row: &mut FeatureRow| {
            row.retired = Some(format!(
                "{}c3c01c991d17643700d343cee5c5a1e20c06ce03",
                features::RETIRED_PREFIX
            ));
        };

        let mut one = unretired.clone();
        let while_bang = one.iter_mut().find(|r| r.name == "WhileBang").unwrap();
        assert!(while_bang.is_live() && while_bang.kinds().eq(["WHILE_BANG_EXPR"]));
        retire(while_bang);
        let mut all = unretired.clone();
        all.iter_mut().for_each(retire);

        assert!(!PUBLISHED.is_empty());
        for module in PUBLISHED {
            let v = versions.iter().find(|v| v.module() == *module).unwrap();
            assert!(real.contains_key(&v.code_path()), "{module}");
        }
        for (what, retired_rows) in [
            ("the checked-in retirements", &checked_in),
            ("WhileBang", &one),
            ("every row", &all),
        ] {
            let fake = generate(retired_rows);
            assert_eq!(
                real.keys().collect::<Vec<_>>(),
                fake.keys().collect::<Vec<_>>(),
                "retiring {what} changed which files are generated"
            );
            for (path, text) in &real {
                assert!(fake[path] == *text, "{path} moved with {what}");
            }
        }
        assert_ne!(
            features::generate_features(&unretired),
            features::generate_features(&one),
            "the feature module records a retirement"
        );
    }

    /// Returns the lock that defines this module's types, following an alias if needed.
    fn resolved_lock<'a>(generation: &'a Generation, module: &str) -> &'a Lock {
        let lock = |module: &str| {
            &generation
                .locks
                .iter()
                .find(|(v, _)| v.module() == module)
                .unwrap_or_else(|| panic!("no facade {module}"))
                .1
        };
        let own = lock(module);
        own.alias_of().map_or(own, lock)
    }

    #[test]
    fn generation_names_the_accessor_whose_delegate_is_missing() {
        let rows = features::feature_table();
        let union = union();
        let version = versions()[5];
        let mut lock = derived_lock(&union, &rows, version.decimal);
        // A renamed delegate the union lacks.
        let accessor = lock
            .lines
            .iter()
            .find(|l| matches!(l, Line::Accessor { .. }))
            .cloned()
            .unwrap();
        lock.lines.remove(&accessor);
        let Line::Accessor {
            owner, name, shape, ..
        } = accessor
        else {
            unreachable!()
        };
        lock.lines.insert(Line::Accessor {
            owner: owner.clone(),
            name: name.clone(),
            shape,
            delegate: Some("no_such_accessor".to_string()),
        });
        let errors = generate_facade(&version, &lock, &union, &[&version]).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.contains(&format!("{owner}::{name}"))),
            "{errors:#?}"
        );
    }

    /// An accessor returning `Type` directly cannot use `None` for a node
    /// that the facade doesn't recognise.
    #[test]
    fn a_required_node_needs_a_conversion_that_always_succeeds() {
        let rows = features::feature_table();
        let mut union = union();
        union.lines.insert(Line::Accessor {
            owner: "ParenType".to_string(),
            name: "bare_inner".to_string(),
            shape: Shape::One(Elem::Enum("Type".to_string())),
            delegate: None,
        });
        let version = versions()[5];
        let lock = derived_lock(&union, &rows, version.decimal);
        let errors = generate_facade(&version, &lock, &union, &[&version]).unwrap_err();
        assert!(
            errors.iter().any(
                |e| e.contains("ParenType::bare_inner") && e.contains("handwritten conversion")
            ),
            "{errors:#?}"
        );
    }
}
