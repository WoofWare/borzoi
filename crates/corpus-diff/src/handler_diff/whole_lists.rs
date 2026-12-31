//! Check find-references' **whole lists** against F#. For each symbol
//! declared in the project, we ask find-references (without the declaration)
//! at the symbol's declaration, and compare the list with every use FCS
//! reports.
//!
//! # Which records belong to one symbol
//!
//! F# decides, not us. A record belongs to the symbol declared at its
//! `DeclRange`. F# links a symbol's declaration in a signature file to its
//! declaration in the implementation (`SignatureLocation` and
//! `ImplementationLocation`), and every place either link names is the same
//! symbol. We never join records by name, kind or place ourselves.
//!
//! # Which symbols we compare
//!
//! We compare a symbol only when F#'s records make it clear which records are
//! its own. Every other symbol gets one manifest line saying why we didn't
//! compare it ([`NotCompared`]); it never counts as a match.
//!
//! - Every record at its places must be of one kind (a value or member, a
//!   type, a union case, a field or a type parameter), and none may be a
//!   constructor's or made by the compiler. A type's place is also its
//!   constructor's, a union case's place is also its tester's (`IsCase`), and
//!   a parameter's place is also a named argument's (`f(a = 1)`, which F#
//!   gives no kind). In those places we can't tell which record is whose.
//! - It mustn't be a member, a constructor or a property, or a parameter of
//!   one, in a file with a signature. F#'s links there are incomplete: a
//!   property is linked only through its accessors, and a parameter that the
//!   signature names is linked only from the implementation's side.
//! - It must be declared in an implementation file, since that's where we
//!   ask.
//!
//! If F# links a signature file's value, member, type, union case or field to
//! no implementation, the run fails. We expect the link there, and we don't
//! fall back to anything else.
//!
//! # What we require
//!
//! We ask once per compared symbol, at the last character of its declaration
//! in the implementation, in a file that the server answers as this project's.
//! (We skip any project where FCS reports an error.) The result is one
//! [`Outcome`]. These are divergences instead, which fail the run: an error
//! that isn't a refusal (`RequestFailed`, as `grade_error` checks), an answer
//! that isn't a list, and a location outside the project's files.
//!
//! A location matches a use when it covers exactly the use's range, or when
//! it is exactly one identifier token that ends where the use ends (`limit`
//! in `A.limit`). Each location matches at most one use. Each use that no
//! location matches, each location that matches only a record that isn't a
//! use (such as a declaration), each location that matches nothing, and each
//! second location for the same use is its own manifest line ([`Place`]).
//! So a list that loses one use and gains another changes two lines.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::{AstNode as _, Expr, SyntaxKind, TextSize};
use borzoi_sema::{FcsRange as _, ProjectFile, signature_partners};
use serde_json::{Value, json};

use super::{
    Handler, HandlerDivergence, Probe, Variant, grade_error, has_competing_use, probe_byte,
};
use crate::lsp_client::{LspClient, file_uri};
use crate::utf16::{line_starts, offset_of, position_of};
use crate::{FileUses, ProjectUse, UseDecl, ValueKind};

/// A place in the project: a file's index and a byte range.
type Site = (usize, usize, usize);

/// What came of checking one symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The list holds exactly FCS's uses, each once.
    Same,
    /// The list differs at the places its [`Place`]s give.
    Differs,
    /// The server refused to answer, with this message.
    Declined(String),
    /// We didn't compare the list, for this reason.
    NotCompared(NotCompared),
}

/// Why we didn't compare a symbol's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotCompared {
    /// Its records aren't all of one kind that we compare. Holds the kinds at
    /// its places, as F# gives them (`constructor` and `compiler-generated`
    /// for those records, and `none` for a record with no kind).
    Unclear(BTreeSet<String>),
    /// It's a member, a constructor or a property, or a parameter of one, in
    /// a file with a signature.
    Signature,
    /// It's declared only in a signature file.
    NoImplementation,
    /// Its file's signature has a declaration of its name and kind that F#
    /// links to nothing, which may be its own.
    Unlinked,
    /// Records of another symbol stand at one of its places, so we can't ask
    /// about it alone there.
    SharedPlace,
    /// It's a member with no uses, and another member has the same full name
    /// (as a property's setter does when it is declared in its own member,
    /// while F# points every use at the getter).
    SharedName,
    /// No definition declares it: its records point at a place where no
    /// record is (a named argument's), or only uses that point at themselves
    /// declare it (an anonymous record's field).
    NoDeclaration,
    /// None of its declarations is in a file the server answers as this
    /// project's.
    NotServed,
    /// We have no character of its name to ask at, or another record covers
    /// that character.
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
            NotCompared::Unlinked => {
                "its signature declares its name, and F# doesn't link the two".to_string()
            }
            NotCompared::SharedPlace => {
                "records of another symbol stand at one of its places".to_string()
            }
            NotCompared::SharedName => {
                "it's a member with no uses, and another member has the same full name".to_string()
            }
            NotCompared::NoDeclaration => "no record declares it".to_string(),
            NotCompared::NotServed => {
                "no declaration in a file the server answers as this project's".to_string()
            }
            NotCompared::NoProbe => "no character of its name to ask at".to_string(),
        }
    }
}

/// How a list differs from F#'s at one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    /// A use that no location matches.
    Missing,
    /// A location that matches no record of the symbol.
    Extra,
    /// A location that matches only a record of the symbol that isn't a use.
    NotAUse,
    /// A second location for the same use.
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

/// One symbol: the declaration we name it by, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub outcome: Outcome,
}

/// A place where a list differs: the symbol's declaration, the place, and
/// how it differs there.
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

/// Give F#'s kind of `u`, as the rule for clear places reads it. For a value
/// or member, F#'s kind of value is part of it, so records that disagree
/// about whether the symbol is a local, a module value or a member make the
/// place unclear.
fn kind_of(u: &ProjectUse) -> String {
    if u.is_compiler_generated {
        "compiler-generated".to_string()
    } else if u.is_constructor {
        "constructor".to_string()
    } else if u.symbol_kind.as_deref() == Some("member") {
        let value = match u.value.as_ref().and_then(|v| v.kind) {
            Some(ValueKind::Local) => "local",
            Some(ValueKind::Module) => "module value",
            Some(ValueKind::Member) => "member",
            Some(ValueKind::Field) => "field",
            None => "unknown",
        };
        format!("member ({value})")
    } else {
        u.symbol_kind.clone().unwrap_or_else(|| "none".to_string())
    }
}

/// The kinds a clear place may hold (only one of them at a time).
const COMPARED_KINDS: [&str; 5] = ["member", "type", "unioncase", "field", "genericparameter"];

fn is_member(u: &ProjectUse) -> bool {
    u.is_constructor
        || u.value
            .as_ref()
            .is_some_and(|v| v.kind == Some(ValueKind::Member))
}

/// Find the identifier token that ends where `range` ends and starts inside
/// it: the name at the end of `A.limit`, or the `T` of `'T`. Every question
/// the gate asks about the syntax at a range goes through here.
fn name_ending_at(
    file: &ProjectFile,
    range: (usize, usize),
) -> Option<borzoi_cst::syntax::SyntaxToken> {
    let (Ok(start), Ok(end)) = (u32::try_from(range.0), u32::try_from(range.1)) else {
        return None;
    };
    let (start, end) = (TextSize::new(start), TextSize::new(end));
    if start >= end {
        return None;
    }
    file.file
        .syntax()
        .token_at_offset(end - TextSize::new(1))
        .find(|token| {
            token.kind() == SyntaxKind::IDENT_TOK
                && token.fcs_range().end() == end
                && token.fcs_range().start() >= start
        })
}

/// Check whether the declaration at `range` in `file` is an argument of a
/// member or of a primary constructor (a value or type parameter): it is
/// inside the member's or the constructor's definition, not inside an
/// expression, and isn't the member's self identifier (the `this` in
/// `this.M`, which a dot follows).
fn is_members_argument(file: &ProjectFile, range: (usize, usize)) -> bool {
    let Some(token) = name_ending_at(file, range) else {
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
            SyntaxKind::MEMBER_DEFN
            | SyntaxKind::IMPLICIT_CTOR
            | SyntaxKind::GET_SET_MEMBER
            | SyntaxKind::GET_SET_ACCESSOR => return true,
            SyntaxKind::MEMBER_LET_BINDINGS | SyntaxKind::LET_DECL => return false,
            _ => {}
        }
    }
    false
}

/// Check whether `u`, a record at `at` whose declaration is at `decl`,
/// declares its symbol: it stands at its own declaration and is a
/// definition. A type parameter is the one exception: F# declares it by a
/// use that points at itself. (So does an anonymous record's field, wherever
/// the record is built, but that doesn't show where all its uses point.)
/// Every question the gate asks about declarations goes through here.
fn declares(u: &ProjectUse, at: Site, decl: Site) -> bool {
    at == decl && (u.is_from_definition || u.symbol_kind.as_deref() == Some("genericparameter"))
}

/// Check whether `u`, a record at `at` whose declaration is at `decl`, is a
/// use the list should hold: not a definition, not made by the compiler, and
/// not a record that points at itself.
fn is_use(u: &ProjectUse, at: Site, decl: Site) -> bool {
    at != decl && !u.is_from_definition && !u.is_compiler_generated
}

/// Check whether `u`, a declaring record in a signature file at `decl`, is
/// one that F# should link to an implementation but doesn't. Its
/// `implementation` link must name another place, where `declared_there`
/// finds a declaring record in an implementation file. We expect a link for
/// a value, a member, a type, a union case and a field. F# links a type
/// parameter or a parameter only from the implementation's side, or not at
/// all.
fn unlinked(
    u: &ProjectUse,
    decl: Site,
    implementation: Option<Site>,
    declared_there: &dyn Fn(Site) -> bool,
) -> bool {
    let expected = matches!(
        u.symbol_kind.as_deref(),
        Some("type" | "unioncase" | "field")
    ) || (u.symbol_kind.as_deref() == Some("member")
        && u.value
            .as_ref()
            .is_some_and(|v| v.kind != Some(ValueKind::Local)));
    expected && implementation.is_none_or(|i| i == decl || !declared_there(i))
}

/// Places that F#'s links join into one symbol (a union–find).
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

/// A symbol's records: each record's own place and its declaration's place.
type Records<'f> = Vec<(Site, Site, &'f ProjectUse)>;

/// The project's symbols, as F#'s records and links define them.
struct Symbols<'f> {
    /// Each symbol's records, keyed by one of its places.
    symbols: BTreeMap<Site, Records<'f>>,
    /// Records that fail the run: a record in (or declared in) a file that
    /// isn't one of the project's files, and a signature's declaration that
    /// F# links to no implementation.
    faults: Vec<(&'f Path, &'f ProjectUse, &'static str)>,
}

/// Group every record of `fcs` that has a declaration in the project into
/// symbols, by its declaration's place and F#'s links from there. Also
/// return the records that fail the run.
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
    let mut faults = Vec::new();
    let mut signature_declarations = Vec::new();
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
            }
            if declares(u, at, decl) && is_signature(&paths[fi]) {
                signature_declarations.push((file.path.as_path(), u, decl));
            }
        }
    }
    // Each signature declaration must be linked to a place where an
    // implementation file declares the symbol.
    let declared: BTreeSet<Site> = records
        .iter()
        .filter(|(at, decl, u)| declares(u, *at, *decl) && !is_signature(&paths[at.0]))
        .map(|(at, _, _)| *at)
        .collect();
    for (path, u, decl) in signature_declarations {
        if unlinked(u, decl, site_of(&u.implementation), &|i| {
            declared.contains(&i)
        }) {
            faults.push((
                path,
                u,
                "a signature's declaration F# links to no implementation",
            ));
        }
    }
    let mut symbols: BTreeMap<Site, Records<'f>> = BTreeMap::new();
    for &(at, decl, u) in &records {
        symbols
            .entry(links.find(decl))
            .or_default()
            .push((at, decl, u));
    }
    Symbols { symbols, faults }
}

/// Compare the list the server gives at each symbol's declaration with FCS's
/// uses of the symbol, adding to `divergences` and `out`. `paths`, `texts`
/// and `files` are the project's files in Compile order, `owned` says
/// whether the server answers each one as this project's, and `fcs` holds
/// FCS's records.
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
    let Symbols { symbols, faults } = symbols_of(paths, fcs);
    // Which files have a signature, from the Compile list itself (as F#
    // pairs them): a signature file, or the implementation it pairs with.
    // F#'s links only decide which records belong together.
    let partners = signature_partners(files);
    let has_signature = |file: usize| is_signature(&paths[file]) || partners[file].is_some();
    // The declarations in each signature file that F# links to nothing: those
    // of the symbols whose records all point into a signature file, by file,
    // name and kind. (F# gives a signature's argument no kind.)
    let mut unlinked: HashSet<(usize, &str, Option<&str>)> = HashSet::new();
    for records in symbols.values() {
        if records
            .iter()
            .all(|(_, decl, _)| is_signature(&paths[decl.0]))
        {
            for (_, decl, u) in records {
                unlinked.insert((decl.0, u.name.as_str(), u.symbol_kind.as_deref()));
            }
        }
    }
    // Every symbol each place leads to: a place where records of more than
    // one symbol stand can't be asked about one of them alone.
    let mut owners: HashMap<Site, BTreeSet<Site>> = HashMap::new();
    for (root, records) in &symbols {
        for (at, _, _) in records {
            owners.entry(*at).or_default().insert(*root);
        }
    }
    // Places where a record of a symbol declared outside the project stands
    // (an override's name also holds the slot it overrides).
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let foreign: BTreeSet<Site> = fcs
        .iter()
        .filter_map(|file| Some((indices.get(file.path.as_path())?, file)))
        .flat_map(|(fi, file)| {
            file.uses
                .iter()
                .filter(|u| !matches!(u.decl, UseDecl::InProject(_)))
                .map(move |u| (*fi, u.start, u.end))
        })
        .collect();
    // Every member each full name is declared for. When a property's getter
    // and setter are declared in separate members, F# points all the
    // property's uses at one of them, and the other has none. (A local's full
    // name is only its name, and F# never points its uses elsewhere.)
    let mut by_full_name: HashMap<&str, BTreeSet<Site>> = HashMap::new();
    for (root, records) in &symbols {
        for (at, decl, u) in records {
            if let (true, true, Some(name)) = (
                declares(u, *at, *decl),
                is_member(u),
                u.full_name.as_deref(),
            ) {
                by_full_name.entry(name).or_default().insert(*root);
            }
        }
    }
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
    for (root, records) in &symbols {
        // The declarations, with the implementation's first.
        let mut declarations: Vec<(Site, &ProjectUse)> = records
            .iter()
            .filter(|(at, decl, u)| declares(u, *at, *decl))
            .map(|&(at, _, u)| (at, u))
            .collect();
        declarations.sort_by_key(|(at, _)| (is_signature(&paths[at.0]), *at));
        declarations.dedup_by_key(|(at, _)| *at);
        // A symbol with no declaring record is named by the place its records
        // point at: a named argument's records point at a place where no
        // record is, and an anonymous record's field is declared only by uses
        // that point at themselves.
        let Some(&(named, named_by)) = declarations.first() else {
            let (_, decl, u) = records[0];
            out.symbols.push(Symbol {
                file: paths[decl.0].clone(),
                range: (decl.1, decl.2),
                name: u.name.clone(),
                outcome: Outcome::NotCompared(NotCompared::NoDeclaration),
            });
            continue;
        };
        let symbol = |outcome| Symbol {
            file: paths[named.0].clone(),
            range: (named.1, named.2),
            name: named_by.name.clone(),
            outcome,
        };
        // Every record at any place of this symbol must lead to this symbol
        // and no other, inside the project or outside it.
        if records.iter().any(|(at, _, _)| {
            owners[at].len() > 1 || !owners[at].contains(root) || foreign.contains(at)
        }) {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::SharedPlace)));
            continue;
        }
        // A symbol with no uses at all may be one whose uses F# points at
        // another symbol of the same full name.
        let unused = !records.iter().any(|(at, decl, u)| is_use(u, *at, *decl));
        if unused
            && is_member(named_by)
            && named_by
                .full_name
                .as_deref()
                .is_some_and(|name| by_full_name[name].len() > 1)
        {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::SharedName)));
            continue;
        }
        let kinds: BTreeSet<String> = records.iter().map(|(_, _, u)| kind_of(u)).collect();
        // A value whose records don't say what kind of value it is isn't
        // clear either.
        let clear = kinds.len() == 1
            && kinds.iter().all(|k| {
                COMPARED_KINDS.contains(&k.split(' ').next().unwrap_or(k))
                    && !k.ends_with("(unknown)")
            });
        if !clear {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::Unclear(kinds))));
            continue;
        }
        let signed = declarations.iter().any(|(at, _)| has_signature(at.0));
        let of_a_member = records.iter().any(|(_, _, u)| is_member(u))
            || declarations.iter().any(|(at, _)| {
                !is_signature(&paths[at.0]) && is_members_argument(&files[at.0], (at.1, at.2))
            });
        if signed && of_a_member {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::Signature)));
            continue;
        }
        // F# doesn't link every declaration in a signature to its
        // implementation (a member's parameters and type parameters). A
        // symbol whose signature has an unlinked declaration of its name and
        // kind, or of its name and no kind, may be that one.
        if declarations.iter().any(|(at, u)| {
            partners[at.0].is_some_and(|signature| {
                [u.symbol_kind.as_deref(), None]
                    .into_iter()
                    .any(|kind| unlinked.contains(&(signature, u.name.as_str(), kind)))
            })
        }) {
            out.symbols
                .push(symbol(Outcome::NotCompared(NotCompared::Unlinked)));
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
        let file =
            fcs_of[asked.0].expect("a declaring record comes from FCS's records of its file");
        let Some(byte) =
            probe_byte(text, u, Probe::Last).filter(|&b| !has_competing_use(file, u, b))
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
        let listed = match read_answer(answer, paths, texts, &starts) {
            Ok(Answer::List(listed)) => listed,
            Ok(Answer::Declined(message)) => {
                out.symbols.push(symbol(Outcome::Declined(message)));
                continue;
            }
            Err(detail) => {
                divergences.push(diverge(&paths[asked.0], u, detail));
                continue;
            }
        };
        let uses: Vec<Site> = records
            .iter()
            .filter(|(at, decl, u)| is_use(u, *at, *decl))
            .map(|(at, _, _)| *at)
            .collect();
        let others: Vec<Site> = records.iter().map(|(at, _, _)| *at).collect();
        // A location is a name when it is exactly the identifier that ends
        // where it ends.
        let is_name = |(f, s, e): Site| {
            name_ending_at(&files[f], (s, e)).is_some_and(|t| {
                (
                    usize::from(t.fcs_range().start()),
                    usize::from(t.fcs_range().end()),
                ) == (s, e)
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
                file: paths[named.0].clone(),
                range: (named.1, named.2),
                name: named_by.name.clone(),
                at: (paths[f].clone(), s, e),
                how,
            });
        }
        out.symbols.push(symbol(outcome));
    }
}

/// What the server answered: a list of places, or a refusal with its message.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    List(Vec<Site>),
    Declined(String),
}

/// Read the server's answer to a references request. Fail (with what went
/// wrong, for a divergence) on an answer that isn't a list, an error that
/// isn't a refusal, and any location that isn't a place in the project's
/// files: an unknown URI, a position past the end of its line or text, or
/// an end before its start.
fn read_answer(
    answer: Result<Value, crate::lsp_client::ServerError>,
    paths: &[PathBuf],
    texts: &[Arc<str>],
    starts: &[Vec<usize>],
) -> Result<Answer, String> {
    let locations = match answer {
        Ok(Value::Array(locations)) => locations,
        Ok(other) => return Err(format!("answered {other}")),
        Err(error) => {
            return grade_error(Handler::References, &error)
                .map(|_| Answer::Declined(error.message));
        }
    };
    let mut listed = Vec::new();
    let mut outside = Vec::new();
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
            let (start, end) = (
                offset(&location["range"]["start"])?,
                offset(&location["range"]["end"])?,
            );
            (start <= end).then_some((li, start, end))
        });
        match at {
            Some(at) => listed.push(at),
            None => outside.push(location.to_string()),
        }
    }
    if outside.is_empty() {
        Ok(Answer::List(listed))
    } else {
        Err(format!(
            "locations that aren't places in the project's files: {}",
            outside.join(", ")
        ))
    }
}

/// Compare the locations of one list with `uses` (FCS's uses of the symbol)
/// and `others` (its other records), and return each place where they
/// differ, sorted. A location matches a record when it covers exactly the
/// record's range, or when it is exactly one identifier token (`is_name`)
/// that starts inside the record and ends where it ends. Each use can be
/// matched by one location only. Exact matches are made first and names
/// second, so the verdict doesn't depend on the order of the list. When F#
/// records one place twice (a property and its accessor), that is one use.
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
    let by_name =
        |(f, s, e): Site, (lf, ls, le): Site| f == lf && e == le && s < ls && is_name((lf, ls, le));
    let stands_for = |record: Site, location: Site| record == location || by_name(record, location);
    let mut places = Vec::new();
    // Each location once; a repeat is always `twice`.
    let mut distinct: BTreeSet<Site> = BTreeSet::new();
    for &location in listed {
        if !distinct.insert(location) {
            places.push((location, How::Twice));
        }
    }
    let mut taken: BTreeSet<Site> = BTreeSet::new();
    let mut matched: BTreeSet<Site> = BTreeSet::new();
    // Exact matches first: a location can take only the use it covers.
    for &location in &distinct {
        if uses.contains(&location) {
            taken.insert(location);
            matched.insert(location);
        }
    }
    // Then names: a name location ends where one identifier ends, so two
    // name locations never compete for one use's end. Each takes the
    // outermost use left at that end.
    for &location in &distinct {
        if matched.contains(&location) {
            continue;
        }
        if let Some(&r) = uses
            .iter()
            .find(|&&r| !taken.contains(&r) && by_name(r, location))
        {
            taken.insert(r);
            matched.insert(location);
        }
    }
    for &location in &distinct {
        if matched.contains(&location) {
            continue;
        }
        let how = if uses.iter().any(|&r| stands_for(r, location)) {
            How::Twice
        } else if others.iter().any(|&r| stands_for(r, location)) {
            How::NotAUse
        } else {
            How::Extra
        };
        places.push((location, how));
    }
    places.extend(
        uses.iter()
            .filter(|r| !taken.contains(*r))
            .map(|&r| (r, How::Missing)),
    );
    places.sort();
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list is read in full. Anything that isn't a list, an error that
    /// isn't a refusal, and every location that isn't a place in the
    /// project's files (an unknown file, a column past its line's end, a line
    /// past the text's end, an end before its start) fail.
    #[test]
    fn an_answer_is_a_list_of_places_or_a_refusal() {
        use crate::lsp_client::ServerError;
        let paths = [PathBuf::from("/p/A.fs")];
        let texts: Vec<Arc<str>> = vec![Arc::from("module A\nlet x = 1\n")];
        let starts: Vec<Vec<usize>> = texts.iter().map(|t| line_starts(t)).collect();
        let read = |answer| read_answer(answer, &paths, &texts, &starts);
        let at = |uri: &str, (l0, c0): (u32, u32), (l1, c1): (u32, u32)| {
            json!({ "uri": uri, "range": {
                "start": { "line": l0, "character": c0 },
                "end": { "line": l1, "character": c1 } } })
        };
        let a = file_uri(&paths[0]);
        assert_eq!(
            read(Ok(json!([at(&a, (1, 4), (1, 5)), at(&a, (0, 7), (0, 8))]))),
            Ok(Answer::List(vec![(0, 13, 14), (0, 7, 8)]))
        );
        assert_eq!(
            read(Err(ServerError {
                code: lsp_server::ErrorCode::RequestFailed as i32,
                message: "why".to_string(),
            })),
            Ok(Answer::Declined("why".to_string()))
        );
        assert!(read(Ok(Value::Null)).is_err());
        assert!(
            read(Err(ServerError {
                code: lsp_server::ErrorCode::InternalError as i32,
                message: "oops".to_string(),
            }))
            .is_err()
        );
        let other = file_uri(Path::new("/q/A.fs"));
        for wrong in [
            at(&other, (1, 4), (1, 5)),
            at(&a, (1, 4), (1, 40)),
            at(&a, (9, 0), (9, 1)),
            at(&a, (1, 5), (1, 4)),
        ] {
            assert!(
                read(Ok(json!([at(&a, (1, 4), (1, 5)), wrong.clone()]))).is_err(),
                "{wrong}"
            );
        }
    }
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

    /// Records form one symbol where F# links their declarations, and two
    /// where it doesn't. A record in (or declared in) a file outside the
    /// project, and a signature's type that F# links to no implementation,
    /// fail the run.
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
        let Symbols { symbols, faults } = symbols_of(&paths, &fcs);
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
        let faults: Vec<(&Path, &str)> = faults.iter().map(|(p, _, why)| (*p, *why)).collect();
        assert_eq!(
            faults,
            vec![
                (
                    Path::new("U.fs"),
                    "a record in, or declared in, a file that is not a source"
                ),
                (
                    Path::new("NotASource.fs"),
                    "a record in, or declared in, a file that is not a source"
                ),
                (
                    Path::new("X.fsi"),
                    "a signature's declaration F# links to no implementation"
                ),
            ]
        );
    }

    /// A signature's value, member, type, union case or field is unlinked if
    /// F# links it to no other place, or to a place where no implementation
    /// declares it. A type parameter, a parameter (with no
    /// kind) and a local never count as unlinked, nor does anything linked
    /// elsewhere.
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
            let declared = |site: Site| Some(site) == elsewhere;
            let nothing = |_: Site| false;
            assert!(unlinked(&u, decl, None, &declared), "{kind:?} {value:?}");
            assert!(
                unlinked(&u, decl, Some(decl), &declared),
                "{kind:?} {value:?}"
            );
            assert!(
                !unlinked(&u, decl, elsewhere, &declared),
                "{kind:?} {value:?}"
            );
            // Linked to a place where no implementation declares it.
            assert!(
                unlinked(&u, decl, elsewhere, &nothing),
                "{kind:?} {value:?}"
            );
        }
        for (kind, value) in [
            (Some("genericparameter"), None),
            (None, None),
            (Some("member"), Some(ValueKind::Local)),
        ] {
            assert!(
                !unlinked(&record(kind, value), decl, None, &|_| false),
                "{kind:?}"
            );
        }
    }

    /// A location matches a use when it covers the use's range, or when it is
    /// the name at the use's end, and it matches only once. A location for a
    /// record that isn't a use, and one for nothing, are told apart, and a
    /// use that no location matches is missing.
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
        // Both the use and its name: the second is the same use again.
        assert_eq!(
            graded(&[(0, 10, 15), (1, 20, 27), (1, 22, 27)]),
            vec![((1, 22, 27), Twice)]
        );
        // Inside the record but not a name, so it matches no use.
        assert_eq!(
            graded(&[(0, 10, 15), (1, 20, 27), (1, 21, 27)]),
            vec![((1, 21, 27), Extra)]
        );
        // A declaration, and a place that matches nothing.
        assert_eq!(
            graded(&[(0, 10, 15), (1, 20, 27), (0, 4, 9), (0, 30, 35)]),
            vec![((0, 4, 9), NotAUse), ((0, 30, 35), Extra)]
        );
        // A location listed twice is `twice`, even when a second use nests
        // inside the first and ends where it ends.
        assert_eq!(
            grade_list(
                &[(1, 22, 27), (1, 22, 27)],
                &[(1, 20, 27), (1, 22, 27)],
                &[],
                &is_name
            ),
            vec![((1, 20, 27), Missing), ((1, 22, 27), Twice)]
        );
        // Exact ranges are matched before names, in either order.
        for listed in [[(1, 22, 27), (1, 20, 27)], [(1, 20, 27), (1, 22, 27)]] {
            assert_eq!(
                grade_list(&listed, &[(1, 20, 27), (1, 22, 27)], &[], &is_name),
                vec![]
            );
        }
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

    proptest::proptest! {
        /// For any set of uses and any list of locations, the verdict doesn't
        /// depend on the order of the list, and the uses' own ranges, listed
        /// once each, always match. Locations are drawn from ranges that end
        /// at two places, each with its last three bytes as a name, so uses
        /// nest and names compete.
        #[test]
        fn the_verdict_does_not_depend_on_the_order_of_the_list(
            uses in proptest::collection::vec(site(), 0..5),
            listed in proptest::collection::vec(site(), 0..7),
            seed in proptest::prelude::any::<u64>(),
        ) {
            let is_name = |(_, s, e): Site| e - s == 3;
            let sorted = |mut v: Vec<(Site, How)>| { v.sort(); v };
            let mut shuffled = listed.clone();
            // A shuffle from the seed: rotate, then reverse when it's odd.
            if !shuffled.is_empty() {
                let k = usize::try_from(seed % shuffled.len() as u64).unwrap();
                shuffled.rotate_left(k);
            }
            if seed % 2 == 1 {
                shuffled.reverse();
            }
            proptest::prop_assert_eq!(
                sorted(grade_list(&listed, &uses, &[], &is_name)),
                sorted(grade_list(&shuffled, &uses, &[], &is_name))
            );
            let exact: Vec<Site> = uses.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
            proptest::prop_assert_eq!(grade_list(&exact, &uses, &[], &is_name), vec![]);
        }
    }

    /// A place in file 0 ending at 10 or 20, from 0 to 3 bytes long or longer.
    fn site() -> impl proptest::strategy::Strategy<Value = Site> {
        use proptest::strategy::Strategy;
        (proptest::sample::select(vec![10usize, 20]), 1usize..10)
            .prop_map(|(end, len)| (0, end - len, end))
    }
}
