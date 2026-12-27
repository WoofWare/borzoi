//! Find-references held to F# for **whole lists**: asked without the
//! declaration from a project symbol's declaration, the list the server gives
//! is compared with every use FCS reports of the symbol.
//!
//! # Which records are one symbol's
//!
//! F# says, and nothing else does. A record's symbol is declared where its
//! `DeclRange` is; F# links a declaration in a signature file and its
//! implementation's (`SignatureLocation`, `ImplementationLocation`), and
//! every place either link names is the same symbol's. No name, kind or
//! place of our own joins two records.
//!
//! # Which symbols are compared
//!
//! Only those whose place F#'s records leave clear ([`NotCompared`]
//! otherwise, one line each, never counted as right):
//!
//! - every record at its places is of one kind, a value or member, a type,
//!   a union case, a field or a type parameter, and none is a constructor's
//!   or made by the compiler. A type's place is also its constructor's, a
//!   union case's is also its tester's (`IsCase`), and a parameter's is also
//!   a named argument's (`f(a = 1)`, which F# gives no kind): there, which
//!   record is whose is not clear, and nothing is compared;
//! - not a member, a constructor or a property, nor a parameter of one, in
//!   a file with a signature: F#'s links there are not complete (a property
//!   links only through its accessors, and a parameter the signature names
//!   only from the implementation's side);
//! - declared in an implementation file, where it is asked from.
//!
//! A declaration in a signature file of a value, member, type, union case
//! or field that F# links to no implementation fails the run: the link is
//! expected there, and nothing falls back.
//!
//! # What must hold
//!
//! Each compared symbol is asked once, at the last character of its
//! implementation's declaration, in a source the server answers as this
//! project's (a project FCS reports an error in is not compared at all). What comes of it is one
//! [`Outcome`]. As a [`HandlerDivergence`] instead: an error that is not a
//! refusal (`RequestFailed`, as `grade_error` grades one), an answer that is
//! not a list, or a location outside the project's sources.
//!
//! A location stands for a use where it is the use's range, or where it is
//! one identifier token that ends where the use ends (`limit` in
//! `A.limit`), and for one use only. Each use no location stands for, each
//! location that stands for a record that is no use (a declaration), each
//! one that stands for none, and each second location for one use is a
//! line of the manifest ([`Place`]), so a list that loses one use and gains
//! another moves two lines.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::{AstNode as _, Expr, SyntaxKind, TextRange, TextSize};
use borzoi_sema::{FcsRange as _, ProjectFile};
use serde_json::{Value, json};

use super::{Handler, HandlerDivergence, Probe, Variant, contested, grade_error, probe_byte};
use crate::lsp_client::{LspClient, file_uri};
use crate::utf16::{line_starts, offset_of, position_of};
use crate::{FileUses, ProjectUse, UseDecl, ValueKind};

/// A place in the project: a source's index and a byte range.
type Site = (usize, usize, usize);

/// What came of one symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The list is FCS's uses, each once.
    Same,
    /// The list differs, at the places its [`Place`]s give.
    Differs,
    /// The server refused, with this message.
    Declined(String),
    /// Not compared, and why.
    NotCompared(NotCompared),
}

/// Why a symbol is not compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotCompared {
    /// Its records are not all of one compared kind: the kinds at its
    /// places, as F# gives them (`constructor` and `compiler-generated` for
    /// those records, `none` for a record of no kind).
    Unclear(BTreeSet<String>),
    /// A member, a constructor or a property, or a parameter of one, in a
    /// file with a signature.
    Signature,
    /// Declared in a signature file only.
    NoImplementation,
    /// No declaration in a source the server answers as this project's.
    NotServed,
    /// No character of its name to ask at, or another record over it.
    NoProbe,
}

impl NotCompared {
    pub fn label(&self) -> String {
        match self {
            NotCompared::Unclear(kinds) => format!(
                "its place holds records of {}",
                kinds.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
            NotCompared::Signature => {
                "a member, a constructor or a property, or a parameter of one, in a file with a \
                 signature"
                    .to_string()
            }
            NotCompared::NoImplementation => "declared in a signature file only".to_string(),
            NotCompared::NotServed => {
                "no declaration in a source the server answers as this project's".to_string()
            }
            NotCompared::NoProbe => "no character of its name to ask at".to_string(),
        }
    }
}

/// How a list differs at one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    /// A use no location stands for.
    Missing,
    /// A location that stands for no record of the symbol.
    Extra,
    /// A location that stands for a record of the symbol that is no use.
    NotAUse,
    /// A second location for one use.
    Twice,
}

impl How {
    pub fn label(self) -> &'static str {
        match self {
            How::Missing => "missing",
            How::Extra => "extra",
            How::NotAUse => "not-a-use",
            How::Twice => "twice",
        }
    }
}

/// One symbol: the declaration it is named by, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub outcome: Outcome,
}

/// A place where a list differs: the symbol's declaration, the place, and
/// how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub at: (PathBuf, usize, usize),
    pub how: How,
}

/// What the check records for one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WholeLists {
    pub symbols: Vec<Symbol>,
    pub places: Vec<Place>,
}

fn is_signature(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fsi"))
}

/// F#'s kind of `u`, as the clear-place rule reads it.
fn kind_of(u: &ProjectUse) -> String {
    if u.is_compiler_generated {
        "compiler-generated".to_string()
    } else if u.is_constructor {
        "constructor".to_string()
    } else {
        u.symbol_kind.clone().unwrap_or_else(|| "none".to_string())
    }
}

/// The kinds a clear place may hold, one of them only.
const COMPARED_KINDS: [&str; 5] = ["member", "type", "unioncase", "field", "genericparameter"];

fn is_member(u: &ProjectUse) -> bool {
    u.is_constructor
        || u.value
            .as_ref()
            .is_some_and(|v| v.kind == Some(ValueKind::Member))
}

/// Whether the declaration at `range` of `file` is an argument of a member
/// or of a primary constructor: under the member's or the constructor's
/// definition, in no expression, and not the member's self identifier (the
/// `this` of `this.M`, which a dot follows).
fn is_members_argument(file: &ProjectFile, range: (usize, usize)) -> bool {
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
    let mut next = token.next_token();
    while next.as_ref().is_some_and(|t| t.kind().is_trivia()) {
        next = next.and_then(|t| t.next_token());
    }
    if next.is_some_and(|t| t.kind() == SyntaxKind::DOT_TOK) {
        return false;
    }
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

/// Whether `u`, a declaring record in a signature file at `decl`, is one
/// F# should link to an implementation and does not (`implementation`, its
/// link, names no other place): a value's, a member's, a type's, a union
/// case's or a field's. A type parameter and a parameter are linked from
/// the implementation's side only, or not at all.
fn unlinked(u: &ProjectUse, decl: Site, implementation: Option<Site>) -> bool {
    let expected = matches!(
        u.symbol_kind.as_deref(),
        Some("type" | "unioncase" | "field")
    ) || (u.symbol_kind.as_deref() == Some("member")
        && u.value
            .as_ref()
            .is_some_and(|v| v.kind != Some(ValueKind::Local)));
    expected && implementation.is_none_or(|i| i == decl)
}

/// Places joined by F#'s links (union–find).
struct Links(HashMap<Site, Site>);

impl Links {
    fn find(&mut self, site: Site) -> Site {
        let parent = *self.0.entry(site).or_insert(site);
        if parent == site {
            return site;
        }
        let root = self.find(parent);
        self.0.insert(site, root);
        root
    }

    fn join(&mut self, a: Site, b: Site) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0.insert(a.max(b), a.min(b));
        }
    }
}

/// A symbol's records: each record's place and its declaration's.
type Records<'f> = Vec<(Site, Site, &'f ProjectUse)>;

/// The project's symbols as F#'s records and links make them.
struct Symbols<'f> {
    /// By a place of each, its records.
    symbols: BTreeMap<Site, Records<'f>>,
    /// The sources F# links to a signature file, and the signature files.
    with_signature: BTreeSet<usize>,
    /// The records that fail the run: in, or declared in, a file that is
    /// not a source; a signature's declaration F# links to no
    /// implementation.
    faults: Vec<(&'f Path, &'f ProjectUse, &'static str)>,
}

/// Every record of `fcs` with a declaration in the project, grouped into
/// symbols by its declaration's place and F#'s links from it, and the
/// records that fail the run.
fn symbols_of<'f>(paths: &[PathBuf], fcs: &'f [FileUses]) -> Symbols<'f> {
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let site_of = |d: &UseDecl| match d {
        UseDecl::InProject(d) => Some((*indices.get(d.file.as_path())?, d.start, d.end)),
        _ => None,
    };
    let mut records: Records<'f> = Vec::new();
    let mut links = Links(HashMap::new());
    let mut with_signature = BTreeSet::new();
    let mut faults = Vec::new();
    for file in fcs {
        let at_file = indices.get(file.path.as_path()).copied();
        for u in &file.uses {
            if !matches!(u.decl, UseDecl::InProject(_)) {
                continue;
            }
            let (Some(fi), Some(decl)) = (at_file, site_of(&u.decl)) else {
                faults.push((
                    file.path.as_path(),
                    u,
                    "a record in, or declared in, a file that is not a source",
                ));
                continue;
            };
            let at = (fi, u.start, u.end);
            records.push((at, decl, u));
            for linked in [site_of(&u.signature), site_of(&u.implementation)]
                .into_iter()
                .flatten()
            {
                links.join(decl, linked);
                if is_signature(&paths[decl.0]) != is_signature(&paths[linked.0]) {
                    with_signature.extend([decl.0, linked.0]);
                }
            }
            if at == decl
                && is_signature(&paths[fi])
                && unlinked(u, decl, site_of(&u.implementation))
            {
                faults.push((
                    file.path.as_path(),
                    u,
                    "a signature's declaration F# links to no implementation",
                ));
            }
        }
    }
    let mut symbols: BTreeMap<Site, Records<'f>> = BTreeMap::new();
    for &(at, decl, u) in &records {
        symbols
            .entry(links.find(decl))
            .or_default()
            .push((at, decl, u));
    }
    Symbols {
        symbols,
        with_signature,
        faults,
    }
}

/// Hold every list the server gives from a symbol's declaration to FCS's
/// uses of the symbol, adding to `divergences` and `out`. `paths`, `texts`
/// and `files` are the project's sources in Compile order, `owned` whether
/// the server answers each as this project's, and `fcs` FCS's records.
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
    let Symbols {
        symbols,
        with_signature,
        faults,
    } = symbols_of(paths, fcs);
    let diverge = |path: &Path, u: &ProjectUse, detail: String| HandlerDivergence {
        variant: Variant::Plain,
        file: path.to_path_buf(),
        range: (u.start, u.end),
        name: u.name.clone(),
        asked: None,
        detail: format!("references, whole list: {detail}"),
    };
    for (path, u, fault) in faults {
        divergences.push(diverge(path, u, fault.to_string()));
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
    for records in symbols.values() {
        // The declarations: an implementation's first.
        let mut declarations: Vec<(Site, &ProjectUse)> = records
            .iter()
            .filter(|(at, decl, _)| at == decl)
            .map(|&(at, _, u)| (at, u))
            .collect();
        declarations.sort_by_key(|(at, _)| (is_signature(&paths[at.0]), *at));
        declarations.dedup_by_key(|(at, _)| *at);
        let Some(&(named, named_by)) = declarations.first() else {
            continue;
        };
        let symbol = |outcome| Symbol {
            file: paths[named.0].clone(),
            range: (named.1, named.2),
            name: named_by.name.clone(),
            outcome,
        };
        let kinds: BTreeSet<String> = records.iter().map(|(_, _, u)| kind_of(u)).collect();
        let clear = kinds.len() == 1 && kinds.iter().all(|k| COMPARED_KINDS.contains(&k.as_str()));
        if !clear {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::Unclear(kinds))));
            continue;
        }
        let signed = declarations
            .iter()
            .any(|(at, _)| with_signature.contains(&at.0));
        let of_a_member = records.iter().any(|(_, _, u)| is_member(u))
            || declarations.iter().any(|(at, _)| {
                !is_signature(&paths[at.0]) && is_members_argument(&files[at.0], (at.1, at.2))
            });
        if signed && of_a_member {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::Signature)));
            continue;
        }
        if is_signature(&paths[named.0]) {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::NoImplementation)));
            continue;
        }
        let Some(&(asked, u)) = declarations
            .iter()
            .find(|(at, _)| !is_signature(&paths[at.0]) && owned[at.0])
        else {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::NotServed)));
            continue;
        };
        let text = &texts[asked.0];
        let Some(file) = fcs_of[asked.0] else {
            continue;
        };
        let Some(byte) = probe_byte(text, u, Probe::Last).filter(|&b| !contested(file, u, b))
        else {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::NoProbe)));
            continue;
        };
        let (line, character) = position_of(text, &starts[asked.0], byte).expect("a position");
        let answer = client.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": file_uri(&paths[asked.0]) },
                "position": { "line": line, "character": character },
                "context": { "includeDeclaration": false },
            }),
        );
        let locations = match answer {
            Ok(Value::Array(locations)) => locations,
            Ok(other) => {
                divergences.push(diverge(&paths[asked.0], u, format!("answered {other}")));
                continue;
            }
            Err(error) => {
                match grade_error(Handler::References, &error) {
                    Ok(_) => out
                        .symbols
                        .push(symbol(Outcome::Declined(error.message.clone()))),
                    Err(detail) => divergences.push(diverge(&paths[asked.0], u, detail)),
                }
                continue;
            }
        };
        let mut listed: Vec<Site> = Vec::new();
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
                None => divergences.push(diverge(
                    &paths[asked.0],
                    u,
                    format!("a location outside the project's sources: {location}"),
                )),
            }
        }
        let uses: Vec<Site> = records
            .iter()
            .filter(|(at, decl, u)| {
                at != decl && !u.is_from_definition && !u.is_compiler_generated && at.1 < at.2
            })
            .map(|(at, _, _)| *at)
            .collect();
        let others: Vec<Site> = records.iter().map(|(at, _, _)| *at).collect();
        let is_name = |(f, s, e): Site| {
            u32::try_from(s)
                .ok()
                .zip(u32::try_from(e).ok())
                .is_some_and(|(s, e)| {
                    let range = TextRange::new(TextSize::new(s), TextSize::new(e));
                    files[f]
                        .file
                        .syntax()
                        .token_at_offset(range.start())
                        .any(|t| t.kind() == SyntaxKind::IDENT_TOK && t.fcs_range() == range)
                })
        };
        let places = grade_list(&listed, &uses, &others, &is_name);
        let outcome = if places.is_empty() {
            Outcome::Same
        } else {
            Outcome::Differs
        };
        for ((f, s, e), how) in places {
            out.places.push(Place {
                file: paths[asked.0].clone(),
                range: (named.1, named.2),
                name: named_by.name.clone(),
                at: (paths[f].clone(), s, e),
                how,
            });
        }
        out.symbols.push(symbol(outcome));
    }
}

/// Grade the locations of one list against `uses`, FCS's uses of the
/// symbol, and `others`, its other records. A location stands for a record
/// where it is the record's range, or where it is one identifier token
/// (`is_name`) that ends where the record ends and starts inside it; it
/// stands for one use only, an earlier location taking it first. F# may
/// record one place twice (a property and its accessor): it is one use.
pub fn grade_list(
    listed: &[Site],
    uses: &[Site],
    others: &[Site],
    is_name: &dyn Fn(Site) -> bool,
) -> Vec<(Site, How)> {
    let uses: BTreeSet<Site> = uses.iter().copied().collect();
    let others: BTreeSet<Site> = others
        .iter()
        .copied()
        .filter(|at| !uses.contains(at))
        .collect();
    let stands_for = |(f, s, e): Site, (lf, ls, le): Site| {
        f == lf && e == le && (s == ls || (s < ls && is_name((lf, ls, le))))
    };
    let mut taken: BTreeSet<Site> = BTreeSet::new();
    let mut places = Vec::new();
    for &location in listed {
        let mut held = uses.iter().filter(|&&r| stands_for(r, location));
        match held.clone().find(|r| !taken.contains(*r)) {
            Some(&r) => {
                taken.insert(r);
            }
            None if held.next().is_some() => places.push((location, How::Twice)),
            None if others.iter().any(|&r| stands_for(r, location)) => {
                places.push((location, How::NotAUse));
            }
            None => places.push((location, How::Extra)),
        }
    }
    places.extend(
        uses.iter()
            .filter(|r| !taken.contains(*r))
            .map(|&r| (r, How::Missing)),
    );
    places
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OracleValue;

    fn record(kind: Option<&str>, value: Option<ValueKind>) -> ProjectUse {
        ProjectUse {
            name: "x".to_string(),
            logical_name: None,
            xml_doc_sig: None,
            value: value.map(|kind| OracleValue {
                kind: Some(kind),
                type_canon: None,
            }),
            start: 0,
            end: 1,
            is_from_definition: true,
            is_compiler_generated: false,
            signature: UseDecl::Unlocated,
            implementation: UseDecl::Unlocated,
            decl: UseDecl::Unlocated,
            symbol_kind: kind.map(str::to_string),
            assembly: None,
            full_name: None,
            declaring: None,
            generic_arity: None,
            is_constructor: false,
        }
    }

    fn at(path: &str, start: usize) -> UseDecl {
        UseDecl::InProject(crate::DeclSite {
            file: PathBuf::from(path),
            start,
            end: start + 1,
        })
    }

    /// Records are one symbol where F# links their declarations, and two
    /// where it does not; a record in, or declared in, a file that is not a
    /// source, and a signature's type F# links to no implementation, fail
    /// the run.
    #[test]
    fn symbols_are_what_f_sharps_links_make_them() {
        let paths = [
            PathBuf::from("X.fsi"),
            PathBuf::from("X.fs"),
            PathBuf::from("U.fs"),
        ];
        let mut sig_decl = record(Some("type"), None);
        sig_decl.decl = at("X.fsi", 0);
        sig_decl.implementation = at("X.fs", 10);
        let mut impl_decl = record(Some("type"), None);
        (impl_decl.start, impl_decl.end) = (10, 11);
        impl_decl.decl = at("X.fs", 10);
        impl_decl.signature = at("X.fsi", 0);
        let mut later = record(Some("type"), None);
        (later.start, later.end, later.is_from_definition) = (20, 21, false);
        later.decl = at("X.fsi", 0);
        let mut other = record(Some("type"), None);
        (other.start, other.end) = (30, 31);
        other.decl = at("X.fs", 30);
        let mut lonely = record(Some("type"), None);
        (lonely.start, lonely.end) = (40, 41);
        lonely.decl = at("X.fsi", 40);
        lonely.implementation = at("X.fsi", 40);
        let mut outside = record(Some("type"), None);
        outside.decl = at("Elsewhere.fs", 0);
        let mut stray = record(Some("type"), None);
        stray.decl = at("X.fs", 30);
        let file = |path: &str, uses: Vec<ProjectUse>| FileUses {
            path: PathBuf::from(path),
            diagnostics: Vec::new(),
            uses,
            in_no_file: Arc::from([]),
        };
        let fcs = [
            file("X.fsi", vec![sig_decl, lonely]),
            file("X.fs", vec![impl_decl, other]),
            file("U.fs", vec![later, outside]),
            file("NotASource.fs", vec![stray]),
        ];
        let Symbols {
            symbols,
            with_signature,
            faults,
        } = symbols_of(&paths, &fcs);
        let groups: BTreeSet<Vec<Site>> = symbols
            .values()
            .map(|records| records.iter().map(|(at, _, _)| *at).collect())
            .collect();
        assert_eq!(
            groups,
            BTreeSet::from([
                vec![(0, 0, 1), (1, 10, 11), (2, 20, 21)],
                vec![(1, 30, 31)],
                vec![(0, 40, 41)],
            ])
        );
        assert_eq!(with_signature, BTreeSet::from([0, 1]));
        let faults: Vec<(&Path, &str)> = faults.iter().map(|(p, _, why)| (*p, *why)).collect();
        assert_eq!(
            faults,
            vec![
                (
                    Path::new("X.fsi"),
                    "a signature's declaration F# links to no implementation"
                ),
                (
                    Path::new("U.fs"),
                    "a record in, or declared in, a file that is not a source"
                ),
                (
                    Path::new("NotASource.fs"),
                    "a record in, or declared in, a file that is not a source"
                ),
            ]
        );
    }

    /// A signature's value, member, type, union case or field F# links to
    /// no other place is unlinked; a type parameter, a parameter (of no
    /// kind) and a local never are; one linked elsewhere is not.
    #[test]
    fn a_signatures_declaration_is_expected_to_be_linked() {
        let decl = (0, 1, 2);
        let elsewhere = Some((1, 5, 6));
        for (kind, value) in [
            (Some("type"), None),
            (Some("unioncase"), None),
            (Some("field"), None),
            (Some("member"), Some(ValueKind::Module)),
            (Some("member"), Some(ValueKind::Member)),
        ] {
            let u = record(kind, value);
            assert!(unlinked(&u, decl, None), "{kind:?} {value:?}");
            assert!(unlinked(&u, decl, Some(decl)), "{kind:?} {value:?}");
            assert!(!unlinked(&u, decl, elsewhere), "{kind:?} {value:?}");
        }
        for (kind, value) in [
            (Some("genericparameter"), None),
            (None, None),
            (Some("member"), Some(ValueKind::Local)),
        ] {
            assert!(!unlinked(&record(kind, value), decl, None), "{kind:?}");
        }
    }

    /// A location stands for a use whose range it is, or for one it ends
    /// with as a name; once; a location for a record that is no use, or for
    /// none, is told apart, and a use no location stands for is missing.
    #[test]
    fn a_location_stands_for_one_use() {
        use How::{Extra, Missing, NotAUse, Twice};
        // `A.limit` at 20..27 in file 1, its name `limit` at 22..27.
        let uses = [(0, 10, 15), (1, 20, 27)];
        let others = [(0, 4, 9)];
        let is_name = |site: Site| site == (1, 22, 27);
        let graded = |listed: &[Site]| grade_list(listed, &uses, &others, &is_name);
        assert_eq!(graded(&[(0, 10, 15), (1, 22, 27)]), vec![]);
        assert_eq!(graded(&[(0, 10, 15), (1, 20, 27)]), vec![]);
        assert_eq!(graded(&[(0, 10, 15)]), vec![((1, 20, 27), Missing)]);
        // Both the use and its name: the second is one use twice.
        assert_eq!(
            graded(&[(0, 10, 15), (1, 20, 27), (1, 22, 27)]),
            vec![((1, 22, 27), Twice)]
        );
        // Inside the record but not a name: no use's.
        assert_eq!(
            graded(&[(0, 10, 15), (1, 20, 27), (1, 21, 27)]),
            vec![((1, 21, 27), Extra)]
        );
        // A declaration, and a place of none.
        assert_eq!(
            graded(&[(0, 10, 15), (1, 20, 27), (0, 4, 9), (0, 30, 35)]),
            vec![((0, 4, 9), NotAUse), ((0, 30, 35), Extra)]
        );
        // One place F# records twice is one use.
        assert_eq!(
            grade_list(&[(0, 10, 15)], &[(0, 10, 15), (0, 10, 15)], &[], &is_name),
            vec![]
        );
        // The same location twice.
        assert_eq!(
            graded(&[(0, 10, 15), (0, 10, 15), (1, 20, 27)]),
            vec![((0, 10, 15), Twice)]
        );
    }
}
