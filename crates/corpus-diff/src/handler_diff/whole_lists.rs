//! Check find-references' **whole lists** against F#.
//!
//! **The claim.** For every module-level value, type and union case declared
//! in an implementation file of the project, the list find-references gives
//! at its declaration (without the declaration) is exactly the uses that F#
//! counts as the same symbol. Otherwise the symbol's manifest line says how
//! the list differs, or why we didn't compare it.
//!
//! **"The same symbol" is F#'s own equality,** `FSharpSymbol.IsEffectivelySameAs`,
//! the relation `GetUsesOfSymbol` filters by. `fcs-dump` numbers the
//! declarations of the compared kinds and their constructors, and gives every
//! record the numbers of those it is equal to under that equality
//! ([`ProjectUse::symbols`]). It compares a record only with the declarations
//! that one of its names could mean (its own, or the type its constructor
//! belongs to or its abbreviations name), which
//! `symbol_numbers_agree_with_a_comparison_of_every_pair` holds to a
//! comparison of every pair. A record of nothing numbered (a local, a
//! parameter, a member) has no number. We never join or split
//! records by name, place or kind ourselves. A finding against this check
//! must show a kind put on the wrong side of the claim (`kind_of`), a broken
//! refusal rule, or a wrong match; a new shape of declaration is none of
//! those.
//!
//! **Which kinds.** `kind_of` puts every kind F# gives on one side: a
//! module-level value or function, a type and a union case are compared;
//! locals, members, fields, type parameters, active patterns' cases, modules,
//! namespaces and records F# gives no kind (a named argument) are outside the
//! claim, on purpose; a kind it doesn't know fails the run.
//!
//! F#'s equality isn't transitive: a constructor group (`T 3`) equals both
//! its type and the constructor's own value, which don't equal each other.
//! So a record may be equal to several numbered symbols, and then it is a
//! record of each, and refuses each.
//!
//! **The one rule for refusing.** We don't compare a symbol when a record
//! that stands at one of its declarations, or is declared there, is of
//! another symbol (or of several) or of another kind, or when its own
//! records include another kind (a type's constructor, a union case's
//! tester) or one of several symbols. Then F#'s records don't say which of
//! them the list is for.
//!
//! **What we require.** We ask once per compared symbol, at the last
//! character of its declaration in the implementation, in a file that the
//! server answers as this project's (we skip any project where FCS reports an
//! error). These fail the run: an error that isn't a refusal
//! (`RequestFailed`, as `grade_error` checks), an answer that isn't a list,
//! and a location outside the project's files.
//!
//! **Matching.** A location matches a use when it covers exactly the use's
//! range, or when it is exactly one identifier that ends where the use ends
//! (`limit` in `A.limit`). Each location matches at most one use. Each use
//! that no location matches, each location that matches only a record that
//! isn't a use (such as a declaration), each location that matches nothing,
//! and each second location for the same use is a manifest line of its own
//! ([`Place`]).
//!
//! The manifest leaves a `same` list out. It holds, for each file, how many
//! declarations of the compared kinds we looked at there, which moves only
//! with the corpus or the oracle.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::{SyntaxKind, TextSize};
use borzoi_sema::{FcsRange as _, ProjectFile};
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
    /// A record of another symbol, or of another kind, stands at one of its
    /// declarations or is declared there, or F# counts a record of another
    /// kind as its own (a type's constructor). Holds the kinds.
    NotAlone(BTreeSet<String>),
    /// The server doesn't answer its file as this project's.
    NotServed,
    /// Another record covers the character we would ask at.
    NoProbe,
}

impl NotCompared {
    pub fn label(&self) -> String {
        match self {
            NotCompared::NotAlone(kinds) => format!(
                "its declaration is shared by records of {}",
                kinds.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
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
    /// Every symbol of a compared kind declared in an implementation file,
    /// with what came of it.
    pub symbols: Vec<Symbol>,
    pub places: Vec<Place>,
    /// How many symbols of the compared kinds each file declares: the input
    /// [`Self::symbols`] has one entry for each of.
    pub declarations: BTreeMap<PathBuf, usize>,
}

fn is_signature(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fsi"))
}

/// The kinds of symbol we compare. Every other kind is outside the claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    ModuleValue,
    Type,
    UnionCase,
}

/// Which side of the claim `u`'s kind is on: `Ok(Some(kind))` for a kind we
/// compare, `Ok(None)` for one outside the claim, and an error for a kind F#
/// gives that this function doesn't know. A constructor's record and one the
/// compiler made are outside.
fn kind_of(u: &ProjectUse) -> Result<Option<Kind>, String> {
    if u.is_compiler_generated || u.is_constructor {
        return Ok(None);
    }
    match u.symbol_kind.as_deref() {
        Some("member") => Ok(match u.value.as_ref().and_then(|value| value.kind) {
            Some(ValueKind::Module) => Some(Kind::ModuleValue),
            Some(ValueKind::Local | ValueKind::Member | ValueKind::Field) | None => None,
        }),
        Some("type") => Ok(Some(Kind::Type)),
        Some("unioncase") => Ok(Some(Kind::UnionCase)),
        Some("namespace" | "module" | "field" | "activepatterncase" | "genericparameter")
        | None => Ok(None),
        Some(other) => Err(format!("F# gives a kind the check doesn't know: {other}")),
    }
}

/// [`kind_of`], for a record whose kind is known to the check (the run has
/// already failed for any other).
fn compared_kind(u: &ProjectUse) -> Option<Kind> {
    kind_of(u).ok().flatten()
}

/// F#'s name for the kind of `u`, for a report; or that F# calls it the same
/// as several symbols.
fn kind_name(u: &ProjectUse) -> String {
    if u.symbols.len() > 1 {
        "several symbols at once".to_string()
    } else if u.is_constructor {
        "constructor".to_string()
    } else {
        u.symbol_kind.clone().unwrap_or_else(|| "none".to_string())
    }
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

/// A record and the places it stands and is declared at.
struct Record<'f> {
    at: Site,
    decl: Option<Site>,
    u: &'f ProjectUse,
}

/// For each symbol of a `Kind` that the project declares, compare the list
/// the server gives at its declaration with every use F# gives it.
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
    let mut symbols: BTreeMap<u32, Vec<Record>> = BTreeMap::new();
    // The records that stand at each place or are declared there.
    let mut touching: HashMap<Site, Vec<&ProjectUse>> = HashMap::new();
    let mut fcs_of: Vec<Option<&FileUses>> = vec![None; paths.len()];
    for file in fcs {
        let fi = indices[file.path.as_path()];
        fcs_of[fi] = Some(file);
        for u in &file.uses {
            let at = (fi, u.start, u.end);
            let decl = match &u.decl {
                UseDecl::InProject(d) => Some((indices[d.file.as_path()], d.start, d.end)),
                _ => None,
            };
            touching.entry(at).or_default().push(u);
            if let Some(decl) = decl {
                touching.entry(decl).or_default().push(u);
            }
            // A record F# calls the same as several numbered symbols is one
            // of each, and refuses each ([`kind_name`]).
            for &symbol in &u.symbols {
                symbols
                    .entry(symbol)
                    .or_default()
                    .push(Record { at, decl, u });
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
    // A kind the check doesn't know fails the run, once per kind.
    let mut unknown: BTreeMap<String, (&Path, &ProjectUse)> = BTreeMap::new();
    for file in fcs {
        for u in &file.uses {
            if let Err(why) = kind_of(u) {
                unknown.entry(why).or_insert((file.path.as_path(), u));
            }
        }
    }
    for (why, (path, u)) in unknown {
        divergences.push(diverge(path, u, why));
    }
    // Every declaration of a compared kind must be numbered, or it would get
    // neither a line nor a count: F#'s records decide which those are
    // (`compared_kind`), and `fcs-dump` numbers them.
    for file in fcs {
        for u in &file.uses {
            let declares_itself = matches!(&u.decl, UseDecl::InProject(d)
                if d.file == file.path && (d.start, d.end) == (u.start, u.end));
            if u.is_from_definition
                && declares_itself
                && compared_kind(u).is_some()
                && u.symbols.is_empty()
            {
                divergences.push(diverge(
                    &file.path,
                    u,
                    "F# gives a declaration of a compared kind no number".to_string(),
                ));
            }
        }
    }
    let mut client = start_server();
    for (path, text) in paths.iter().zip(texts) {
        client.open(path, text);
    }
    let starts: Vec<Vec<usize>> = texts.iter().map(|t| line_starts(t)).collect();
    let uris = file_indices_by_uri(paths);
    for (symbol, records) in &symbols {
        let mut declarations: Vec<(Site, &ProjectUse, Kind)> = records
            .iter()
            .filter(|r| r.u.is_from_definition && r.decl == Some(r.at))
            .filter_map(|r| Some((r.at, r.u, compared_kind(r.u)?)))
            .collect();
        declarations.sort_by_key(|(at, _, _)| (is_signature(&paths[at.0]), *at));
        declarations.dedup_by_key(|(at, _, _)| *at);
        let Some(&(asked, u, kind)) = declarations.first() else {
            continue;
        };
        if is_signature(&paths[asked.0]) {
            divergences.push(diverge(
                &paths[asked.0],
                u,
                "F# gives a signature's declaration no implementation".to_string(),
            ));
            continue;
        }
        *out.declarations.entry(paths[asked.0].clone()).or_default() += 1;
        let entry = |outcome| Symbol {
            file: paths[asked.0].clone(),
            range: (asked.1, asked.2),
            name: u.name.clone(),
            outcome,
        };
        let others: BTreeSet<String> = declarations
            .iter()
            .flat_map(|(at, _, _)| &touching[at])
            .copied()
            .chain(records.iter().map(|r| r.u))
            .filter(|r| r.symbols != [*symbol] || compared_kind(r) != Some(kind))
            .map(kind_name)
            .collect();
        if !others.is_empty() {
            out.symbols
                .push(entry(Outcome::NotCompared(NotCompared::NotAlone(others))));
            continue;
        }
        if !owned[asked.0] {
            out.symbols
                .push(entry(Outcome::NotCompared(NotCompared::NotServed)));
            continue;
        }
        let text = &texts[asked.0];
        let file = fcs_of[asked.0].expect("the declaration is a record of this file");
        let Some(byte) =
            probe_byte(text, u, Probe::Last).filter(|&b| !has_competing_use(file, u, b))
        else {
            out.symbols
                .push(entry(Outcome::NotCompared(NotCompared::NoProbe)));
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
        let listed = match read_answer(answer, &uris, texts, &starts) {
            Ok(Answer::List(listed)) => listed,
            Ok(Answer::Declined(message)) => {
                out.symbols.push(entry(Outcome::Declined(message)));
                continue;
            }
            Err(detail) => {
                divergences.push(diverge(&paths[asked.0], u, detail));
                continue;
            }
        };
        let uses: Vec<Site> = records
            .iter()
            .filter(|r| !r.u.is_from_definition)
            .map(|r| r.at)
            .collect();
        let all: Vec<Site> = records.iter().map(|r| r.at).collect();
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
        let places = grade_list(&listed, &uses, &all, &is_name);
        out.symbols.push(entry(if places.is_empty() {
            Outcome::Same
        } else {
            Outcome::Differs
        }));
        for ((f, s, e), how) in places {
            out.places.push(Place {
                file: paths[asked.0].clone(),
                range: (asked.1, asked.2),
                name: u.name.clone(),
                at: (paths[f].clone(), s, e),
                how,
            });
        }
    }
}

/// What the server answered: a list of places, or a refusal with its message.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    List(Vec<Site>),
    Declined(String),
}

/// Each of the project's files' index, by the URI the server names it by.
fn file_indices_by_uri(paths: &[PathBuf]) -> HashMap<String, usize> {
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| (file_uri(p), i))
        .collect()
}

/// Read the server's answer to a references request (`uris` naming the
/// project's files). Fail (with what went wrong, for a divergence) on an
/// answer that isn't a list, an error that isn't a refusal, and any
/// location that isn't a place in the project's files: an unknown URI, a
/// position past the end of its line or text, or an end before its start.
fn read_answer(
    answer: Result<Value, crate::lsp_client::ServerError>,
    uris: &HashMap<String, usize>,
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
            let li = *uris.get(uri)?;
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

    /// Every kind F# gives is on one side of the claim, and a kind
    /// [`kind_of`] doesn't know is an error, not a kind outside it.
    #[test]
    fn a_kind_the_check_does_not_know_is_an_error() {
        let with = |kind: Option<&str>| ProjectUse {
            name: "x".to_string(),
            logical_name: None,
            xml_doc_sig: None,
            value: None,
            start: 0,
            end: 1,
            is_from_definition: false,
            is_compiler_generated: false,
            symbols: Vec::new(),
            decl: UseDecl::Unlocated,
            symbol_kind: kind.map(str::to_string),
            assembly: None,
            full_name: None,
            declaring: None,
            generic_arity: None,
            is_constructor: false,
        };
        assert_eq!(kind_of(&with(Some("type"))), Ok(Some(Kind::Type)));
        assert_eq!(kind_of(&with(Some("unioncase"))), Ok(Some(Kind::UnionCase)));
        for outside in [
            None,
            Some("member"),
            Some("namespace"),
            Some("module"),
            Some("field"),
            Some("activepatterncase"),
            Some("genericparameter"),
        ] {
            assert_eq!(kind_of(&with(outside)), Ok(None), "{outside:?}");
        }
        assert!(kind_of(&with(Some("parameter"))).is_err());
    }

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
        let uris = file_indices_by_uri(&paths);
        let read = |answer| read_answer(answer, &uris, &texts, &starts);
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

    proptest::proptest! {
        /// [`grade_list`] against a slow and obvious matcher: every way of
        /// giving each distinct location at most one use it stands for, each
        /// use to at most one location. The most uses matched is the uses
        /// [`grade_list`] doesn't call missing, and each location it leaves
        /// unmatched is `twice` where it stands for a use, `not-a-use` where
        /// it stands only for another record, and `extra` otherwise.
        #[test]
        fn grade_list_matches_as_many_uses_as_can_be(
            uses in proptest::collection::vec(site(), 0..5),
            others in proptest::collection::vec(site(), 0..3),
            listed in proptest::collection::vec(site(), 0..6),
        ) {
            let is_name = |(_, s, e): Site| e - s == 3;
            let graded = grade_list(&listed, &uses, &others, &is_name);
            let distinct_uses: Vec<Site> = uses.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
            let other_records: Vec<Site> = others
                .iter()
                .copied()
                .filter(|o| !distinct_uses.contains(o))
                .collect();
            let mut distinct: Vec<Site> = listed.clone();
            distinct.sort_unstable();
            distinct.dedup();
            let stands_for = |record: Site, location: Site| {
                record == location
                    || (record.0 == location.0
                        && record.2 == location.2
                        && record.1 < location.1
                        && is_name(location))
            };
            // The most uses any assignment matches, by trying every one.
            fn most(
                locations: &[Site],
                uses: &[Site],
                taken: &mut Vec<bool>,
                stands_for: &dyn Fn(Site, Site) -> bool,
            ) -> usize {
                let Some((&first, rest)) = locations.split_first() else {
                    return 0;
                };
                let mut best = most(rest, uses, taken, stands_for);
                for (i, &u) in uses.iter().enumerate() {
                    if !taken[i] && stands_for(u, first) {
                        taken[i] = true;
                        best = best.max(1 + most(rest, uses, taken, stands_for));
                        taken[i] = false;
                    }
                }
                best
            }
            let matched = most(&distinct, &distinct_uses, &mut vec![false; distinct_uses.len()], &stands_for);
            let missing = graded.iter().filter(|(_, how)| *how == How::Missing).count();
            proptest::prop_assert_eq!(missing, distinct_uses.len() - matched);
            let repeats = listed.len() - distinct.len();
            let unmatched = distinct.len() - matched;
            let twice = graded.iter().filter(|(_, how)| *how == How::Twice).count();
            let not_a_use = graded.iter().filter(|(_, how)| *how == How::NotAUse).count();
            let extra = graded.iter().filter(|(_, how)| *how == How::Extra).count();
            proptest::prop_assert_eq!(twice + not_a_use + extra, repeats + unmatched);
            // Each repeat of a location is `twice`; past those, a location
            // has at most one more line, the one for leaving it unmatched.
            for &location in &distinct {
                let repeats = listed.iter().filter(|&&l| l == location).count() - 1;
                let mut lines: Vec<How> = graded
                    .iter()
                    .filter(|(l, how)| *l == location && *how != How::Missing)
                    .map(|(_, how)| *how)
                    .collect();
                for _ in 0..repeats {
                    let at = lines.iter().position(|how| *how == How::Twice);
                    proptest::prop_assert!(at.is_some(), "{:?}: {:?}", location, lines);
                    lines.remove(at.unwrap_or_default());
                }
                proptest::prop_assert!(lines.len() <= 1, "{:?}: {:?}", location, lines);
                if let Some(&how) = lines.first() {
                    let expected = if distinct_uses.iter().any(|&u| stands_for(u, location)) {
                        How::Twice
                    } else if other_records.iter().any(|&o| stands_for(o, location)) {
                        How::NotAUse
                    } else {
                        How::Extra
                    };
                    proptest::prop_assert_eq!(how, expected, "{:?}", location);
                }
            }
        }
    }

    /// A place in file 0 ending at 10 or 20, from 0 to 3 bytes long or longer.
    fn site() -> impl proptest::strategy::Strategy<Value = Site> {
        use proptest::strategy::Strategy;
        (proptest::sample::select(vec![10usize, 20]), 1usize..10)
            .prop_map(|(end, len)| (0, end - len, end))
    }
}
