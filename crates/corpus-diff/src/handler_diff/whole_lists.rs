//! Find-references held to F# for **whole lists**: asked without the
//! declaration from each project symbol's declaration, every list the server
//! gives is compared with every use FCS reports of the symbol.
//!
//! # Which records are which symbol's
//!
//! Every record FCS reports whose declaration is in the project is classed
//! by F#'s own kind of symbol ([`Class::of`], one exhaustive match), and
//! belongs to the symbol of its declaration's site **and** class: a type and
//! its primary constructor share a place, and are two symbols. A symbol is
//! declared by a record at its own site: a definition, or a record pointing
//! to itself (a type parameter's, a member a constraint names). A
//! namespace's records point from fragment to fragment, so a namespace is
//! one symbol by its full name, at its first record. A symbol F#
//! makes with no declaration of its own is not graded: one whose records
//! point to a place where another symbol is declared (a struct's default
//! constructor, a union case's tester), a compiler-generated one
//! (`_arg1`), an unnamed field (`Data0`, `Item1`) F# places at its type,
//! and a parameter outside the project a named argument sets, which F#
//! gives no kind and places at the call.
//! Each class says whether it is graded ([`Class::graded`]); a symbol of a
//! class that is not, is listed as not graded, with its class.
//!
//! **Every record is accounted for:** in each file, every record with an
//! in-project declaration belongs to a declared symbol, graded or not. One
//! that none claims is a [`HandlerDivergence`], so a shape of record the
//! classes do not foresee fails the run rather than being left out.
//!
//! A symbol a signature file declares has two declarations, the
//! signature's and its implementation's, and FCS keys a later file's use by
//! the signature's and the implementation file's own by the
//! implementation's. Both are one symbol to a user, and are joined: where
//! FCS keys the implementation's definition by the signature's declaration,
//! and where, in the implementation file the signature pairs with (sema's
//! `signature_partners`: the first later implementation of the signature's
//! qualified name), exactly one symbol of the class has the signature's
//! full name, kind and documentation signature, and the reverse. Where a
//! join is not one to one it is not made, and both are not graded; a symbol
//! not graded takes part in no join. A parameter a signature names, and a
//! member's or a constructor's parameter in a file a signature pairs with,
//! are not graded either: the signature may name it otherwise (F# warns,
//! FS3218, and keys a later file's named argument by the signature's name),
//! and parameters are not matched by position.
//!
//! # What must hold
//!
//! As a [`HandlerDivergence`] otherwise: an error is a refusal
//! (`RequestFailed`), as `grade_error` grades one, and an answer is a list
//! of non-empty locations in the project, none twice.
//!
//! Every place a list leaves out (a use no location is the record of) and
//! every place it names that no record of the symbol holds is a line of the
//! exact manifest, by the symbol's declaration and the place
//! ([`Discrepancy`]), so a list that loses one use and gains another moves
//! two lines. A refusal makes no claim and is not graded.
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

/// F#'s kind of a symbol, as its records say it, for grouping and grading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// A value, a function, a member, a parameter or a local (`member`).
    Value,
    /// A constructor (a `member` record FCS reports for the constructor a
    /// site invokes, at the type's place).
    Constructor,
    /// An active pattern's recogniser or one of its cases: a case's uses
    /// point to the whole recogniser, so the two are one group.
    ActivePattern,
    Type,
    Module,
    Namespace,
    UnionCase,
    Field,
    /// A type parameter, declared by a use that points to itself.
    TypeParameter,
    /// Any kind FCS reports that none of these is, or none.
    Other,
}

impl Class {
    /// The class of `u`, by F#'s own kind.
    pub fn of(u: &ProjectUse) -> Class {
        if u.is_constructor {
            return Class::Constructor;
        }
        match u.symbol_kind.as_deref() {
            Some("member") if u.name.contains('|') => Class::ActivePattern,
            Some("member") => Class::Value,
            Some("activepatterncase") => Class::ActivePattern,
            Some("type") => Class::Type,
            Some("module") => Class::Module,
            Some("namespace") => Class::Namespace,
            Some("unioncase") => Class::UnionCase,
            Some("field") => Class::Field,
            Some("genericparameter") => Class::TypeParameter,
            Some(_) | None => Class::Other,
        }
    }

    /// Whether a symbol of this class is graded: its declaration and its
    /// uses are records at its site of its class. A constructor's uses are
    /// its type's places too, an active pattern case's are its recogniser's,
    /// and a module's, a namespace's and anything else's are not looked for.
    pub fn graded(self) -> bool {
        match self {
            Class::Value | Class::Type | Class::UnionCase | Class::Field | Class::TypeParameter => {
                true
            }
            Class::Constructor
            | Class::ActivePattern
            | Class::Module
            | Class::Namespace
            | Class::Other => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Class::Value => "value",
            Class::Constructor => "constructor",
            Class::ActivePattern => "active pattern",
            Class::Type => "type",
            Class::Module => "module",
            Class::Namespace => "namespace",
            Class::UnionCase => "union case",
            Class::Field => "field",
            Class::TypeParameter => "type parameter",
            Class::Other => "other kind",
        }
    }
}

/// Why a symbol is not graded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UngradedWhy {
    /// Its class is not graded ([`Class::graded`]).
    Class(Class),
    /// Its join with the paired file's symbols is not one to one.
    AmbiguousJoin,
    /// A parameter a signature file names, or a member's or a constructor's
    /// parameter in a file a signature file pairs with.
    Parameter,
    /// A symbol of this class F# makes with no declaration of its own.
    MadeByFSharp(Class),
}

impl UngradedWhy {
    pub fn label(self) -> String {
        match self {
            UngradedWhy::Class(class) => format!("its kind, {}", class.label()),
            UngradedWhy::AmbiguousJoin => "ambiguous join".to_string(),
            UngradedWhy::Parameter => "a parameter with a signature".to_string(),
            UngradedWhy::MadeByFSharp(class) => {
                format!("made by F# with no declaration ({})", class.label())
            }
        }
    }
}

/// A place a list is not F#'s: a use it leaves out, or a place it names
/// that no record of the symbol holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discrepancy {
    /// The declaration the list was asked from, and the symbol's class.
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub class: Class,
    /// The place, by its file and byte range.
    pub at: NamedSite,
    /// Whether the list leaves it out (else names it).
    pub missing: bool,
    /// Whether a signature file declares the symbol.
    pub signature: bool,
}

/// A symbol the check does not grade, by a declaration of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ungraded {
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub why: UngradedWhy,
}

/// How a file's records with an in-project declaration fell: to graded
/// symbols, to symbols not graded, or to none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Accounted {
    pub records: usize,
    pub graded: usize,
    pub ungraded: usize,
}

/// What the check records for one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WholeLists {
    pub discrepancies: Vec<Discrepancy>,
    pub ungraded: Vec<Ungraded>,
    /// Per file, how its records fell.
    pub accounted: BTreeMap<PathBuf, Accounted>,
}

/// A declaration site: a source's index and the declaration's byte range.
type Site = (usize, usize, usize);

/// A symbol: its declaration's site and its class.
type Key = (Site, Class);

/// A declaration site by its source's path and its byte range.
pub type NamedSite = (PathBuf, usize, usize);

/// The symbols as FCS declares them, joined (union–find over [`Key`]s).
struct Symbols {
    parent: HashMap<Key, Key>,
}

impl Symbols {
    fn find(&mut self, key: Key) -> Key {
        let parent = *self.parent.entry(key).or_insert(key);
        if parent == key {
            return key;
        }
        let root = self.find(parent);
        self.parent.insert(key, root);
        root
    }

    fn join(&mut self, a: Key, b: Key) {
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
/// compiler-generated, not empty, and not a symbol's declaring record.
fn is_a_use(u: &ProjectUse, declares: bool) -> bool {
    !u.is_from_definition && !u.is_compiler_generated && u.start < u.end && !declares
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

/// One record with an in-project declaration: where it is, its symbol's
/// key, whether it is that symbol's declaring record, and the record.
struct Record<'f> {
    at: Site,
    key: Key,
    declares: bool,
    u: &'f ProjectUse,
}

/// The project's symbols: every record with an in-project declaration, the
/// declared symbols (each by its declaring record), their joins, and the
/// symbols not graded.
struct Census<'f> {
    records: Vec<Record<'f>>,
    declared: BTreeMap<Key, &'f ProjectUse>,
    symbols: Symbols,
    ungraded: BTreeMap<Key, UngradedWhy>,
}

fn census<'f>(
    paths: &[PathBuf],
    files: &[ProjectFile],
    fcs: &'f [FileUses],
    index_of: &dyn Fn(&Path) -> Option<usize>,
) -> Census<'f> {
    let mut records = Vec::new();
    // A namespace's records point from one of its fragments to another, in
    // a ring that no record declares: a namespace is one symbol by its full
    // name, at its first record's place.
    let mut namespaces: HashMap<&str, Site> = HashMap::new();
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in &file.uses {
            let UseDecl::InProject(d) = &u.decl else {
                continue;
            };
            let Some(di) = index_of(&d.file) else {
                continue;
            };
            let class = Class::of(u);
            let at = (fi, u.start, u.end);
            let site = match (class, u.full_name.as_deref()) {
                (Class::Namespace, Some(full_name)) => *namespaces.entry(full_name).or_insert(at),
                _ => (di, d.start, d.end),
            };
            records.push(Record {
                at,
                key: (site, class),
                declares: at == site,
                u,
            });
        }
    }
    let mut declared: BTreeMap<Key, &ProjectUse> = BTreeMap::new();
    for record in records.iter().filter(|r| r.declares) {
        declared.entry(record.key).or_insert(record.u);
    }
    // A symbol F# makes with no declaration of its own: one whose records
    // point to a place where another symbol is declared (a struct's default
    // constructor at its type's, a union case's tester `IsCase` at the
    // case's); a compiler-generated one (`_arg1`, the value a pattern of a
    // function's argument binds); an unnamed field, `Data0` of an exception
    // or `Item1` of a union case, which F# places at the field's type; and
    // one F# gives no kind, a parameter outside the project a named argument
    // sets, which F# places at the call.
    let sites: BTreeSet<Site> = declared.keys().map(|(site, _)| *site).collect();
    let unnamed_field = |u: &ProjectUse| {
        let digits = u
            .name
            .strip_prefix("Data")
            .or_else(|| u.name.strip_prefix("Item"));
        digits.is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()))
    };
    let mut made: BTreeSet<Key> = BTreeSet::new();
    for record in &records {
        let (site, class) = record.key;
        if !declared.contains_key(&record.key)
            && (sites.contains(&site)
                || record.u.is_compiler_generated
                || (class == Class::Field && unnamed_field(record.u))
                || class == Class::Other)
        {
            declared.insert(record.key, record.u);
            made.insert(record.key);
        }
    }
    let mut symbols = Symbols {
        parent: HashMap::new(),
    };
    for key in declared.keys() {
        symbols.find(*key);
    }
    let partners = signature_partners(files);
    let mut ungraded: BTreeMap<Key, UngradedWhy> = BTreeMap::new();
    for (&key, u) in &declared {
        let ((index, start, end), class) = key;
        if made.contains(&key) {
            ungraded.insert(key, UngradedWhy::MadeByFSharp(class));
        } else if !class.graded() {
            ungraded.insert(key, UngradedWhy::Class(class));
        } else if class == Class::Value
            && is_signature(&paths[index])
            && u.full_name.as_deref().is_none_or(|full| full == u.name)
        {
            // A parameter a signature names (`val f: a: int -> int`): FCS
            // names it by itself alone, where a signature's own values and
            // members are qualified.
            ungraded.insert(key, UngradedWhy::Parameter);
        } else if class == Class::Value
            && !is_signature(&paths[index])
            && partners.get(index).copied().flatten().is_some()
            && files
                .get(index)
                .is_some_and(|file| is_members_parameter(file, u, (start, end)))
        {
            ungraded.insert(key, UngradedWhy::Parameter);
        }
    }
    // FCS's own link: a definition, of a declared symbol, keyed by another
    // declaration of its class.
    for record in &records {
        let own = (record.at, record.key.1);
        if record.u.is_from_definition
            && record.at != record.key.0
            && declared.contains_key(&own)
            && declared.contains_key(&record.key)
        {
            symbols.join(record.key, own);
        }
    }
    // The paired files' symbols, by class, full name, kind and
    // documentation signature, one to one.
    type JoinKey<'k> = (usize, Class, &'k str, Option<&'k str>, Option<&'k str>);
    let mut by_join: BTreeMap<JoinKey<'_>, Vec<Key>> = BTreeMap::new();
    for (&key, u) in &declared {
        // A type parameter is scoped to its one declaration, so it is joined
        // with none by name.
        if ungraded.contains_key(&key) || key.1 == Class::TypeParameter {
            continue;
        }
        if let Some(full_name) = u.full_name.as_deref() {
            by_join
                .entry((
                    key.0.0,
                    key.1,
                    full_name,
                    u.symbol_kind.as_deref(),
                    u.xml_doc_sig.as_deref(),
                ))
                .or_default()
                .push(key);
        }
    }
    for (&(file, class, full_name, kind, doc_sig), keys) in &by_join {
        if !is_signature(&paths[file]) {
            continue;
        }
        let Some(partner) = partners.get(file).copied().flatten() else {
            continue;
        };
        let Some(others) = by_join.get(&(partner, class, full_name, kind, doc_sig)) else {
            continue;
        };
        if keys.len() == 1 && others.len() == 1 {
            symbols.join(keys[0], others[0]);
        } else {
            for key in keys.iter().chain(others) {
                ungraded.entry(*key).or_insert(UngradedWhy::AmbiguousJoin);
            }
        }
    }
    Census {
        records,
        declared,
        symbols,
        ungraded,
    }
}

/// Grade the locations of one list, each a source's index and a byte range,
/// against `uses`, FCS's uses of the symbol, and `records`, every record FCS
/// keys by it (its uses, its definitions): the uses it leaves out, and the
/// places it lists that no record holds. A location is a record's where it
/// ends where the record ends and lies in it, as the sampled grading holds
/// one (`grade_references`). An empty location, or one listed twice, is
/// wrong.
pub fn grade_list(
    listed: &[Site],
    uses: &BTreeSet<Site>,
    records: &BTreeSet<Site>,
) -> Result<(Vec<Site>, Vec<Site>), String> {
    let mut seen = BTreeSet::new();
    for &(file, start, end) in listed {
        if start >= end {
            return Err(format!("an empty location: {file}:{start}..{end}"));
        }
        if !seen.insert((file, start, end)) {
            return Err(format!("{file}:{start}..{end} twice"));
        }
    }
    let holds = |(f, s, e): Site, (lf, ls, le): Site| f == lf && e == le && s <= ls;
    let extra = seen
        .iter()
        .filter(|&&l| !records.iter().any(|&r| holds(r, l)))
        .copied()
        .collect();
    let left_out = uses
        .iter()
        .filter(|&&r| !seen.iter().any(|&l| holds(r, l)))
        .copied()
        .collect();
    Ok((left_out, extra))
}

/// One row of [`symbols_of`]: a declared symbol, by its declaring record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolRow {
    pub at: NamedSite,
    pub name: String,
    /// FCS's kind, as it reports it.
    pub kind: Option<String>,
    pub class: Class,
    /// Why it is not graded, where it is not.
    pub ungraded: Option<UngradedWhy>,
    /// The records it claims: its declaring record among them.
    pub records: usize,
    /// The other declarations joined to it.
    pub joined: Vec<NamedSite>,
}

/// A record no declared symbol claims: where it is, the declaration it
/// points to, and its class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unclaimed {
    pub at: NamedSite,
    pub declaration: NamedSite,
    pub class: Class,
}

/// Every declared symbol of the project and the records it claims, and the
/// records no symbol claims: for the fixture tests that hold the check's
/// reading of F#'s records to F#.
pub fn symbols_of(
    paths: &[PathBuf],
    files: &[ProjectFile],
    fcs: &[FileUses],
) -> (Vec<SymbolRow>, Vec<Unclaimed>) {
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let index_of = |p: &Path| indices.get(p).copied();
    let mut census = census(paths, files, fcs, &index_of);
    let named = |(i, s, e): Site| (paths[i].clone(), s, e);
    let mut claims: BTreeMap<Key, usize> = BTreeMap::new();
    let mut unclaimed = Vec::new();
    for record in &census.records {
        if census.declared.contains_key(&record.key) {
            *claims.entry(record.key).or_default() += 1;
        } else {
            unclaimed.push(Unclaimed {
                at: named(record.at),
                declaration: named(record.key.0),
                class: record.key.1,
            });
        }
    }
    let keys: Vec<Key> = census.declared.keys().copied().collect();
    let mut by_root: BTreeMap<Key, Vec<Key>> = BTreeMap::new();
    for key in &keys {
        by_root
            .entry(census.symbols.find(*key))
            .or_default()
            .push(*key);
    }
    let rows = keys
        .iter()
        .map(|key| {
            let root = census.symbols.find(*key);
            let u = census.declared[key];
            SymbolRow {
                at: named(key.0),
                name: u.name.clone(),
                kind: u.symbol_kind.clone(),
                class: key.1,
                ungraded: census.ungraded.get(key).copied(),
                records: claims.get(key).copied().unwrap_or(0),
                joined: by_root[&root]
                    .iter()
                    .filter(|other| *other != key)
                    .map(|other| named(other.0))
                    .collect(),
            }
        })
        .collect();
    (rows, unclaimed)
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
    let mut census = census(paths, files, fcs, &index_of);

    // Every record, to its symbol, or to none: the account per file.
    let mut uses: HashMap<Key, BTreeSet<Site>> = HashMap::new();
    let mut held: HashMap<Key, BTreeSet<Site>> = HashMap::new();
    let mut group_ungraded: HashMap<Key, UngradedWhy> = HashMap::new();
    for (key, why) in &census.ungraded {
        let root = census.symbols.find(*key);
        group_ungraded.entry(root).or_insert(*why);
    }
    for record in &census.records {
        let path = paths[record.at.0].clone();
        let account = out.accounted.entry(path).or_default();
        account.records += 1;
        if !census.declared.contains_key(&record.key) {
            let u = record.u;
            divergences.push(HandlerDivergence {
                variant: Variant::Plain,
                file: paths[record.at.0].clone(),
                range: (u.start, u.end),
                name: u.name.clone(),
                asked: None,
                detail: format!(
                    "references, whole list: a record of a {} that no symbol claims, \
                     declared at {}:{}..{}",
                    record.key.1.label(),
                    paths[record.key.0.0].display(),
                    record.key.0.1,
                    record.key.0.2
                ),
            });
            continue;
        }
        let root = census.symbols.find(record.key);
        if group_ungraded.contains_key(&root) {
            account.ungraded += 1;
        } else {
            account.graded += 1;
        }
        held.entry(root).or_default().insert(record.at);
        if is_a_use(record.u, record.declares) {
            uses.entry(root).or_default().insert(record.at);
        }
    }

    let mut groups: BTreeMap<Key, Vec<Key>> = BTreeMap::new();
    for key in census.declared.keys() {
        let root = census.symbols.find(*key);
        groups.entry(root).or_default().push(*key);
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
    for (root, mut members) in groups {
        // An implementation's declaration first.
        members.sort_by_key(|key| (is_signature(&paths[key.0.0]), *key));
        if let Some(why) = group_ungraded.get(&root) {
            let key = members[0];
            let u = census.declared[&key];
            out.ungraded.push(Ungraded {
                file: paths[key.0.0].clone(),
                range: (key.0.1, key.0.2),
                name: u.name.clone(),
                why: *why,
            });
            continue;
        }
        let Some(&asked) = members.iter().find(|key| {
            owned[key.0.0] && fcs_of[key.0.0].is_some_and(|f| !f.has_error_diagnostics())
        }) else {
            continue;
        };
        let file = fcs_of[asked.0.0].expect("checked above");
        let u = census.declared[&asked];
        let text = &texts[asked.0.0];
        let Some(byte) = probe_byte(text, u, Probe::Last) else {
            continue;
        };
        if contested(file, u, byte) {
            continue;
        }
        let (line, character) = position_of(text, &starts[asked.0.0], byte).expect("a position");
        let answer = client.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": file_uri(&paths[asked.0.0]) },
                "position": { "line": line, "character": character },
                "context": { "includeDeclaration": false },
            }),
        );
        let signature = members.iter().any(|key| is_signature(&paths[key.0.0]));
        let expected = uses.remove(&root).unwrap_or_default();
        let known = held.remove(&root).unwrap_or_default();
        let diverge = |detail: String| HandlerDivergence {
            variant: Variant::Plain,
            file: paths[asked.0.0].clone(),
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
        let named = |(i, s, e): Site| (paths[i].clone(), s, e);
        for (place, missing) in left_out
            .into_iter()
            .map(|p| (p, true))
            .chain(extra.into_iter().map(|p| (p, false)))
        {
            out.discrepancies.push(Discrepancy {
                file: paths[asked.0.0].clone(),
                range: (u.start, u.end),
                name: u.name.clone(),
                class: asked.1,
                at: named(place),
                missing,
                signature,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[Site]) -> BTreeSet<Site> {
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
        let graded = |listed: &[Site]| grade_list(listed, &uses, &records);
        assert_eq!(graded(&[(0, 10, 15), (1, 22, 27)]), Ok((vec![], vec![])));
        assert_eq!(graded(&[(0, 10, 15)]), Ok((vec![(1, 20, 27)], vec![])));
        assert_eq!(graded(&[]), Ok((vec![(0, 10, 15), (1, 20, 27)], vec![])));
        // A definition record holds a location too; a place no record holds
        // is listed besides.
        assert_eq!(
            graded(&[(0, 4, 9), (0, 30, 35)]),
            Ok((vec![(0, 10, 15), (1, 20, 27)], vec![(0, 30, 35)]))
        );
        // Starting before the record, or ending elsewhere, is not held.
        assert_eq!(
            graded(&[(0, 9, 15)]),
            Ok((vec![(0, 10, 15), (1, 20, 27)], vec![(0, 9, 15)]))
        );
        assert_eq!(
            graded(&[(0, 10, 14)]),
            Ok((vec![(0, 10, 15), (1, 20, 27)], vec![(0, 10, 14)]))
        );
        assert!(graded(&[(0, 15, 15)]).is_err());
        assert!(graded(&[(0, 10, 15), (0, 10, 15)]).is_err());
    }

    #[test]
    fn a_signature_file_is_named_whatever_the_case() {
        assert!(is_signature(Path::new("A.fsi")));
        assert!(is_signature(Path::new("A.FSI")));
        assert!(!is_signature(Path::new("A.fs")));
    }
}
