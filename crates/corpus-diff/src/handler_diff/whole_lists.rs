//! Find-references held to F# for **whole lists**: asked without the
//! declaration from each project symbol's declaration, every list the server
//! gives is compared with every use FCS reports of the symbol.
//!
//! A symbol a signature file declares has two declarations, the signature's
//! and its implementation's, and FCS keys each use by one of them: a later
//! file's by the signature's, the implementation file's own by the
//! implementation's. Both are one symbol to a user, so a list is held to the
//! uses keyed by either.
//!
//! What must hold, as a [`HandlerDivergence`] otherwise:
//! - an error is a refusal (`RequestFailed`), as `grade_error`
//!   grades one, and an answer is a list of locations in the project;
//! - no location is empty, and none is listed twice.
//!
//! Every list that leaves out a use FCS reports, an empty one included, or
//! names a place that no record of the symbol ends at and holds, is recorded
//! item by item in the exact manifest ([`PartialList`]), marked where a
//! signature file declares the symbol, so the lists left partial can only be
//! fixed, never added to, without the manifest moving. A refusal makes no
//! claim and is not graded here.
//!
//! A symbol the check cannot name surely is not graded, and is listed as
//! such ([`Ungraded`]) rather than guessed at: one whose signature and
//! implementation declarations cannot be joined one to one; a parameter a
//! signature file declares, which FCS reports with no kind, so it is not
//! joined by kind; and a member's or a constructor's parameter in a file a
//! signature file pairs with, which the signature may name otherwise (F#
//! warns, FS3218, and keys a later file's named argument by the
//! signature's name). Parameters are not matched by position.
//!
//! Each symbol is asked once, from a declaration in an implementation file
//! where it has one and from its signature file's otherwise, at its last
//! character, and only in a source the server answers as this project's and
//! FCS checked without an error.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::{AstNode as _, Expr, SyntaxKind, TextRange, TextSize};
use borzoi_sema::{FcsRange as _, ProjectFile, signature_partners};
use serde_json::{Value, json};

use super::{Handler, HandlerDivergence, Probe, Variant, contested, grade_error, probe_byte};
use crate::lsp_client::{LspClient, file_uri};
use crate::utf16::{line_starts, offset_of, position_of};
use crate::{FileUses, ProjectUse, UseDecl};

/// A list that leaves out uses FCS reports (`left_out` of FCS's `uses` of
/// the symbol), or that names `extra` places no record of the symbol ends at
/// and holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialList {
    /// The declaration it was asked from.
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub left_out: usize,
    pub uses: usize,
    pub extra: usize,
    /// Whether a signature file declares the symbol.
    pub signature: bool,
}

/// Why a symbol is not graded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UngradedWhy {
    /// Its signature declaration matches more than one implementation
    /// declaration by full name, kind and documentation signature, or the
    /// reverse.
    AmbiguousJoin,
    /// It is a parameter a signature file declares (FCS gives it no kind),
    /// or a member's or a constructor's parameter in a file a signature file
    /// pairs with.
    Parameter,
}

impl UngradedWhy {
    pub fn label(self) -> &'static str {
        match self {
            UngradedWhy::AmbiguousJoin => "ambiguous join",
            UngradedWhy::Parameter => "a parameter with a signature",
        }
    }
}

/// A symbol the check does not grade, by a declaration of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ungraded {
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub why: UngradedWhy,
}

/// What the check records for one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WholeLists {
    pub partial: Vec<PartialList>,
    pub ungraded: Vec<Ungraded>,
}

/// A declaration site: a source's index and the declaration's byte range.
type Site = (usize, usize, usize);

/// A declaration site by its source's path and its byte range.
pub type NamedSite = (PathBuf, usize, usize);

/// A declaration's [`join_key`].
type JoinKey<'u> = (&'u str, Option<&'u str>, Option<&'u str>);

/// The project's symbols as FCS declares them: each declaration site, joined
/// with every other site of the same symbol.
struct Symbols {
    /// The representative of each site's symbol (union–find parents).
    parent: HashMap<Site, Site>,
}

impl Symbols {
    fn find(&mut self, site: Site) -> Site {
        let parent = *self.parent.entry(site).or_insert(site);
        if parent == site {
            return site;
        }
        let root = self.find(parent);
        self.parent.insert(site, root);
        root
    }

    fn join(&mut self, a: Site, b: Site) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.parent.insert(a, b);
        }
    }
}

/// Whether `path` names a signature file, its extension read without regard
/// to case.
fn is_signature(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fsi"))
}

/// Whether `u` is a use a list should hold: not a definition, not
/// compiler-generated, and not empty.
fn is_a_use(u: &ProjectUse) -> bool {
    !u.is_from_definition && !u.is_compiler_generated && u.start < u.end
}

/// What joins a signature declaration to its implementation's where FCS
/// does not: the full name, the kind and the documentation signature, which
/// tells overloads apart. `None` where FCS gives no full name.
fn join_key(u: &ProjectUse) -> Option<JoinKey<'_>> {
    Some((
        u.full_name.as_deref()?,
        u.symbol_kind.as_deref(),
        u.xml_doc_sig.as_deref(),
    ))
}

/// Whether the declaration `u` at `range` of `file` is a parameter of a
/// member or of a constructor: it stands under a member's or a primary
/// constructor's definition, not inside an expression, and FCS names it by
/// itself alone, as it names a local, where a member's own name is
/// qualified.
fn is_members_parameter(file: &ProjectFile, u: &ProjectUse, range: (usize, usize)) -> bool {
    if u.full_name.as_deref().is_some_and(|n| n != u.name) {
        return false;
    }
    let (Ok(start), Ok(end)) = (u32::try_from(range.0), u32::try_from(range.1)) else {
        return false;
    };
    let range = TextRange::new(TextSize::new(start), TextSize::new(end));
    let Some(token) = file
        .file
        .syntax()
        .token_at_offset(range.start())
        .find(|token| token.fcs_range() == range)
    else {
        return false;
    };
    for node in token.parent_ancestors() {
        if Expr::can_cast(node.kind()) {
            return false;
        }
        match node.kind() {
            SyntaxKind::MEMBER_DEFN | SyntaxKind::IMPLICIT_CTOR => return true,
            SyntaxKind::MEMBER_LET_BINDINGS | SyntaxKind::LET_DECL => return false,
            _ => {}
        }
    }
    false
}

/// FCS's symbols over `files`, the project's sources in Compile order: every
/// declaration site with the record that declares it, the representative of
/// its symbol, and the sites of symbols not graded.
///
/// A signature declaration and an implementation declaration are one symbol
/// where FCS keys the implementation's definition by the signature's
/// declaration, and where, in an implementation file the signature file
/// pairs with ([`signature_partners`], the server's own pairing: the first
/// later implementation of the signature's qualified name), exactly one
/// declaration has the signature's [`join_key`], and the signature file
/// exactly one with the implementation's. Where either has more, neither is
/// joined, and both are not graded. A signature declaration FCS gives no
/// kind (a parameter, `x` of `member M: x:int -> int`) is not graded, nor is
/// a member's or a constructor's parameter in the implementation file it
/// pairs with: the two are not matched by position.
fn symbols<'f>(
    paths: &[PathBuf],
    files: &[ProjectFile],
    fcs: &'f [FileUses],
    index_of: &dyn Fn(&Path) -> Option<usize>,
) -> (
    BTreeMap<Site, &'f ProjectUse>,
    Symbols,
    BTreeMap<Site, UngradedWhy>,
) {
    let site_of = |u: &ProjectUse| -> Option<Site> {
        match &u.decl {
            UseDecl::InProject(d) => Some((index_of(&d.file)?, d.start, d.end)),
            _ => None,
        }
    };
    let partners = signature_partners(files);
    let mut symbols = Symbols {
        parent: HashMap::new(),
    };
    let mut declarations: BTreeMap<Site, &ProjectUse> = BTreeMap::new();
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in file.uses.iter().filter(|u| u.is_from_definition) {
            if let Some(site) = site_of(u)
                && site == (fi, u.start, u.end)
            {
                declarations.insert(site, u);
                symbols.find(site);
            }
        }
    }
    let mut ungraded: BTreeMap<Site, UngradedWhy> = BTreeMap::new();
    for (&site, u) in &declarations {
        let signature = is_signature(&paths[site.0]);
        let unkinded_in_a_signature = signature && u.symbol_kind.is_none();
        let parameter_beside_one = !signature
            && partners.get(site.0).copied().flatten().is_some()
            && files
                .get(site.0)
                .is_some_and(|file| is_members_parameter(file, u, (site.1, site.2)));
        if unkinded_in_a_signature || parameter_beside_one {
            ungraded.insert(site, UngradedWhy::Parameter);
        }
    }
    // FCS's own link: the implementation's definition keyed by the
    // signature's declaration.
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in file.uses.iter().filter(|u| u.is_from_definition) {
            let here = (fi, u.start, u.end);
            if let Some(site) = site_of(u)
                && site != here
                && declarations.contains_key(&here)
                && declarations.contains_key(&site)
            {
                symbols.join(site, here);
            }
        }
    }
    // The paired files' declarations, by their join key.
    let mut by_key: BTreeMap<(usize, JoinKey<'_>), Vec<Site>> = BTreeMap::new();
    for (&site, u) in &declarations {
        if let Some(key) = join_key(u) {
            by_key.entry((site.0, key)).or_default().push(site);
        }
    }
    for ((file, key), sites) in &by_key {
        let Some(partner) = partners.get(*file).copied().flatten() else {
            continue;
        };
        if !is_signature(&paths[*file]) {
            continue;
        }
        let Some(others) = by_key.get(&(partner, *key)) else {
            continue;
        };
        if sites.len() == 1 && others.len() == 1 {
            symbols.join(sites[0], others[0]);
        } else {
            for site in sites.iter().chain(others) {
                ungraded.entry(*site).or_insert(UngradedWhy::AmbiguousJoin);
            }
        }
    }
    (declarations, symbols, ungraded)
}

/// Grade the locations of one list, each a source's index and a byte range,
/// against `uses`, FCS's uses of the symbol, and `records`, every record FCS
/// keys by it (its uses, its definitions): how many uses it leaves out, and
/// how many places it lists that no record holds. A location is a record's
/// where it ends where the record ends and lies in it, as the sampled
/// grading holds one (`grade_references`). An empty location, or one listed
/// twice, is wrong.
pub fn grade_list(
    listed: &[(usize, usize, usize)],
    uses: &BTreeSet<(usize, usize, usize)>,
    records: &BTreeSet<(usize, usize, usize)>,
) -> Result<(usize, usize), String> {
    let mut seen = BTreeSet::new();
    for &(file, start, end) in listed {
        if start >= end {
            return Err(format!("an empty location: {file}:{start}..{end}"));
        }
        if !seen.insert((file, start, end)) {
            return Err(format!("{file}:{start}..{end} twice"));
        }
    }
    let holds = |(f, s, e): (usize, usize, usize), (lf, ls, le): (usize, usize, usize)| {
        f == lf && e == le && s <= ls
    };
    let extra = seen
        .iter()
        .filter(|&&l| !records.iter().any(|&r| holds(r, l)))
        .count();
    let left_out = uses
        .iter()
        .filter(|&&r| !seen.iter().any(|&l| holds(r, l)))
        .count();
    Ok((left_out, extra))
}

/// Which declarations the check takes for one symbol, and which it does
/// not grade, by file and byte range: for the fixture tests that hold the
/// join to F#.
pub fn joins(
    paths: &[PathBuf],
    files: &[ProjectFile],
    fcs: &[FileUses],
) -> (Vec<BTreeSet<NamedSite>>, BTreeMap<NamedSite, UngradedWhy>) {
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let index_of = |p: &Path| indices.get(p).copied();
    let (declarations, mut symbols, ungraded) = symbols(paths, files, fcs, &index_of);
    let named = |(i, s, e): Site| (paths[i].clone(), s, e);
    let mut by_root: BTreeMap<Site, BTreeSet<NamedSite>> = BTreeMap::new();
    for site in declarations.keys() {
        by_root
            .entry(symbols.find(*site))
            .or_default()
            .insert(named(*site));
    }
    (
        by_root.into_values().filter(|s| s.len() > 1).collect(),
        ungraded.into_iter().map(|(s, w)| (named(s), w)).collect(),
    )
}

/// Hold every list the server gives from a declaration to FCS's uses of its
/// symbol, adding to `divergences` and `out`. `paths`, `texts` and `files`
/// are the project's sources in Compile order, `owned` whether the server
/// answers each as this project's, and `fcs` FCS's records, which name each
/// file by the path it was handed ([`crate::parse_project_uses`]).
#[allow(clippy::too_many_arguments)]
pub fn check(
    paths: &[PathBuf],
    texts: &[Arc<str>],
    files: &[ProjectFile],
    owned: &[bool],
    fcs: &[FileUses],
    start_server: &dyn Fn() -> LspClient,
    divergences: &mut Vec<HandlerDivergence>,
    out: &mut WholeLists,
) {
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let index_of = |p: &Path| indices.get(p).copied();
    let site_of = |u: &ProjectUse| -> Option<Site> {
        match &u.decl {
            UseDecl::InProject(d) => Some((index_of(&d.file)?, d.start, d.end)),
            _ => None,
        }
    };
    let (declarations, mut symbols, ungraded) = symbols(paths, files, fcs, &index_of);

    // Each symbol's sites, and FCS's records and uses of it.
    let mut sites: BTreeMap<Site, Vec<Site>> = BTreeMap::new();
    for site in declarations.keys() {
        let root = symbols.find(*site);
        sites.entry(root).or_default().push(*site);
    }
    let mut uses: HashMap<Site, BTreeSet<(usize, usize, usize)>> = HashMap::new();
    let mut records: HashMap<Site, BTreeSet<(usize, usize, usize)>> = HashMap::new();
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in &file.uses {
            if let Some(site) = site_of(u)
                && declarations.contains_key(&site)
            {
                let root = symbols.find(site);
                records
                    .entry(root)
                    .or_default()
                    .insert((fi, u.start, u.end));
                if is_a_use(u) {
                    uses.entry(root).or_default().insert((fi, u.start, u.end));
                }
            }
        }
    }

    let fcs_of: Vec<Option<&FileUses>> = paths
        .iter()
        .map(|p| fcs.iter().find(|f| f.path == *p))
        .collect();
    let mut client = start_server();
    for (path, text) in paths.iter().zip(texts) {
        client.open(path, text);
    }
    let starts: Vec<Vec<usize>> = texts.iter().map(|t| line_starts(t)).collect();
    for (root, mut members) in sites {
        // An implementation's declaration first.
        members.sort_by_key(|site| (is_signature(&paths[site.0]), *site));
        if let Some((site, why)) = members
            .iter()
            .find_map(|site| ungraded.get(site).map(|why| (*site, *why)))
        {
            let u = declarations[&site];
            out.ungraded.push(Ungraded {
                file: paths[site.0].clone(),
                range: (u.start, u.end),
                name: u.name.clone(),
                why,
            });
            continue;
        }
        let Some(&asked) = members.iter().find(|site| {
            owned[site.0] && fcs_of[site.0].is_some_and(|f| !f.has_error_diagnostics())
        }) else {
            continue;
        };
        let file = fcs_of[asked.0].expect("checked above");
        let u = declarations[&asked];
        let text = &texts[asked.0];
        let Some(byte) = probe_byte(text, u, Probe::Last) else {
            continue;
        };
        if contested(file, u, byte) {
            continue;
        }
        let (line, character) = position_of(text, &starts[asked.0], byte).expect("a position");
        let answer = client.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": file_uri(&paths[asked.0]) },
                "position": { "line": line, "character": character },
                "context": { "includeDeclaration": false },
            }),
        );
        let signature = members.iter().any(|site| is_signature(&paths[site.0]));
        let expected = uses.remove(&root).unwrap_or_default();
        let known = records.remove(&root).unwrap_or_default();
        let diverge = |detail: String| HandlerDivergence {
            variant: Variant::Plain,
            file: paths[asked.0].clone(),
            range: (u.start, u.end),
            name: u.name.clone(),
            asked: None,
            detail: format!("references, whole list: {detail}"),
        };
        let locations = match answer {
            Ok(Value::Array(locations)) => locations,
            Ok(other) => {
                divergences.push(diverge(format!("answered {other}")));
                continue;
            }
            Err(error) => {
                // A refusal makes no claim; any other error is wrong.
                if let Err(detail) = grade_error(Handler::References, &error) {
                    divergences.push(diverge(detail));
                }
                continue;
            }
        };
        // Each location, as its source and byte range.
        let mut listed: Vec<(usize, usize, usize)> = Vec::new();
        for location in &locations {
            let at = location["uri"].as_str().and_then(|uri| {
                let li = paths.iter().position(|p| file_uri(p) == uri)?;
                let offset = |end: &Value| {
                    offset_of(
                        &texts[li],
                        &starts[li],
                        u32::try_from(end["line"].as_u64()?).ok()?,
                        u32::try_from(end["character"].as_u64()?).ok()?,
                    )
                };
                Some((
                    li,
                    offset(&location["range"]["start"])?,
                    offset(&location["range"]["end"])?,
                ))
            });
            match at {
                Some(at) => listed.push(at),
                None => divergences.push(diverge(format!("a location outside it: {location}"))),
            }
        }
        let (left_out, extra) = match grade_list(&listed, &expected, &known) {
            Ok(graded) => graded,
            Err(detail) => {
                divergences.push(diverge(detail));
                continue;
            }
        };
        if left_out == 0 && extra == 0 {
            continue;
        }
        out.partial.push(PartialList {
            file: paths[asked.0].clone(),
            range: (u.start, u.end),
            name: u.name.clone(),
            left_out,
            uses: expected.len(),
            extra,
            signature,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[(usize, usize, usize)]) -> BTreeSet<(usize, usize, usize)> {
        items.iter().copied().collect()
    }

    /// A location is held by a record that ends where it ends and starts no
    /// later; an empty one, or one twice, is wrong; and a use no location
    /// holds is left out.
    #[test]
    fn a_list_is_graded_by_whole_ranges() {
        let uses = set(&[(0, 10, 15), (1, 20, 27)]);
        // `A.limit` is FCS's record from 20, the location the name, from 22.
        let records = set(&[(0, 10, 15), (1, 20, 27), (0, 4, 9)]);
        assert_eq!(
            grade_list(&[(0, 10, 15), (1, 22, 27)], &uses, &records),
            Ok((0, 0))
        );
        assert_eq!(grade_list(&[(0, 10, 15)], &uses, &records), Ok((1, 0)));
        assert_eq!(grade_list(&[], &uses, &records), Ok((2, 0)));
        // A definition record holds a location too; a place no record holds
        // is listed besides.
        assert_eq!(
            grade_list(&[(0, 4, 9), (0, 30, 35)], &uses, &records),
            Ok((2, 1))
        );
        // Starting before the record, or ending elsewhere, is not held.
        assert_eq!(grade_list(&[(0, 9, 15)], &uses, &records), Ok((2, 1)));
        assert_eq!(grade_list(&[(0, 10, 14)], &uses, &records), Ok((2, 1)));
        assert!(grade_list(&[(0, 15, 15)], &uses, &records).is_err());
        assert!(grade_list(&[(0, 10, 15), (0, 10, 15)], &uses, &records).is_err());
    }

    #[test]
    fn a_signature_file_is_named_whatever_the_case() {
        assert!(is_signature(Path::new("A.fsi")));
        assert!(is_signature(Path::new("A.FSI")));
        assert!(!is_signature(Path::new("A.fs")));
    }
}
