//! Compare everything that we publish for a program with F#: types, binders,
//! members and receivers.
//!
//! - A type or a binder must have the type that F# gives the same range.
//! - A member must be the one that F# records there. For a library's, we compare
//!   documentation comment IDs, which tell overloads apart. For a field of one of
//!   the program's records, we compare where it is declared.
//! - A receiver must have the type that F# names in its record of the member
//!   after the dot, such as `System.String` in `System.String.Length`. So don't
//!   use inherited members in a program that this checks.
//! - A member must be at exactly the member's name, and a receiver at the dot.
//!
//! If F# has nothing where we have an answer, our answer is wrong. But F# may
//! give no typed tree at all for a declaration. Then we can't compare the types
//! and binders in it, and each is [`Grade::Ungraded`].

use std::collections::HashMap;

use borzoi_assembly::doc_id::{DocIdDialect, member_doc_id, type_doc_name};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, SyntaxKind, TextRange};
use borzoi_sema::{
    AssemblyEnv, EntityHandle, FcsRange as _, MemberIndex, PrecedingTypes, ProjectItems,
    Resolution, SyntaxRecovery, infer_file, resolve_file,
};

use super::{GradedDumps, fixture_file, full_bcl_env, invoke_fcs_dump, parse_fcs_uses};

/// A kind of answer that we publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// An expression's type.
    Type,
    /// A binder's type.
    Binder,
    /// The documentation comment ID of an access's member
    /// (`M:System.String.PadLeft(System.Int32)`), or where the program declares it.
    Member,
    /// The type of what is before the dot of a member access.
    Receiver,
}

/// One answer that we published.
#[derive(Debug, Clone)]
pub struct Answer {
    pub kind: Kind,
    /// The bytes of the source that it is about, without the end.
    pub at: (usize, usize),
    pub says: String,
    pub grade: Grade,
}

/// How an answer compares with F#.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grade {
    Right,
    /// What F# has there instead.
    Wrong(String),
    /// F# could not convert the declaration around it to a typed tree, so it says
    /// nothing about its types and binders.
    Ungraded,
}

/// The documentation comment ID of the member `idx` of `parent`, which must not
/// be a nested type.
pub fn member_signature(env: &AssemblyEnv, parent: EntityHandle, idx: MemberIndex) -> String {
    let decl = type_doc_name(env.entity(parent), None, DocIdDialect::Metadata)
        .expect("the type has a name");
    member_doc_id(&decl, env.member_at(parent, idx))
}

/// What an [`Answer`] says for a member that the program itself declares at `at`.
fn declared_at(at: Option<(usize, usize)>) -> String {
    format!("declared at {at:?}")
}

/// Everything that we publish for `source`, compared with F#, and F#'s types.
pub fn answers(source: &str) -> (Vec<Answer>, GradedDumps) {
    let parsed = parse(source);
    assert!(
        parsed.errors.is_empty(),
        "the program does not parse: {:?}\n{source}",
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    let path = fixture_file("infer_answers", source);
    let types = invoke_fcs_dump("types", &path);
    let binders = invoke_fcs_dump("binder-types", &path);
    let uses = parse_fcs_uses(&invoke_fcs_dump("uses", &path), source);
    let dumps = GradedDumps::read(&types, &binders, source, Some(&file)).expect("a graded file");
    // F# records the use of a member with the range of the whole access. So we
    // find it by where the member's name ends.
    let mut member_use: HashMap<usize, Vec<String>> = HashMap::new();
    let mut member_ids: HashMap<usize, Vec<String>> = HashMap::new();
    let mut member_decls: HashMap<usize, Vec<String>> = HashMap::new();
    for u in uses.iter().filter(|u| !u.is_from_definition) {
        let name = u.full_name.clone().unwrap_or_default();
        member_use.entry(u.end).or_default().push(name);
        let id = u.doc_id.clone().unwrap_or_default();
        member_ids.entry(u.end).or_default().push(id);
        let decl = declared_at(u.decl);
        member_decls.entry(u.end).or_default().push(decl);
    }

    let mut answers = Vec::new();
    let mut say = |kind, at, says: String, right: bool, theirs: String| {
        let has_a_tree = !dumps.is_ungraded(at);
        let grade = match (kind, right) {
            // These come from the uses, which F# gives for every declaration.
            (Kind::Member | Kind::Receiver, true) => Grade::Right,
            (Kind::Member | Kind::Receiver, false) => Grade::Wrong(theirs),
            (Kind::Type | Kind::Binder, _) if !has_a_tree => Grade::Ungraded,
            (Kind::Type | Kind::Binder, true) => Grade::Right,
            (Kind::Type | Kind::Binder, false) => Grade::Wrong(theirs),
        };
        answers.push(Answer {
            kind,
            at,
            says,
            grade,
        });
    };
    for (range, ty) in inferred.types() {
        let at = (usize::from(range.start()), usize::from(range.end()));
        let (ours, theirs) = (ty.render(env), dumps.types.get(&at));
        let right = theirs == Some(&ours);
        say(Kind::Type, at, ours, right, format!("{theirs:?}"));
    }
    for (&id, ty) in inferred.def_types() {
        let range = resolved.def(id).range;
        let at = (usize::from(range.start()), usize::from(range.end()));
        let (ours, theirs) = (ty.render(env), dumps.binders.get(&at));
        let right = theirs == Some(&ours) && !dumps.hides_constraint(at, &ours);
        say(Kind::Binder, at, ours, right, format!("{theirs:?}"));
    }
    // F# says where the whole access is, so that doesn't tell us whether ours is at
    // exactly the member's name, or the dot, where somebody would look it up.
    let is_token = |range: &TextRange, kind| {
        let found = file.syntax().covering_element(*range);
        found.kind() == kind && found.as_token().is_some_and(|t| t.fcs_range() == *range)
    };
    for (range, resolution) in inferred.member_resolutions() {
        let at = (usize::from(range.start()), usize::from(range.end()));
        let (ours, theirs) = match *resolution {
            Resolution::Member { parent, idx } => {
                (member_signature(env, parent, idx), member_ids.get(&at.1))
            }
            _ => {
                let def = resolved.resolved_def(*resolution);
                let field = def.expect("a library's member or a field").range;
                let field = (usize::from(field.start()), usize::from(field.end()));
                (declared_at(Some(field)), member_decls.get(&at.1))
            }
        };
        let right =
            is_token(range, SyntaxKind::IDENT_TOK) && theirs.is_some_and(|t| t.contains(&ours));
        say(Kind::Member, at, ours, right, format!("{theirs:?}"));
    }
    for (dot, ty) in inferred.receiver_types() {
        let at = (usize::from(dot.start()), usize::from(dot.end()));
        let length = source[at.1..]
            .find(|c: char| !c.is_alphanumeric())
            .expect("something follows a member's name");
        let theirs = member_use.get(&(at.1 + length));
        let ours = ty.render(env);
        let member = format!("{ours}.{}", &source[at.1..at.1 + length]);
        let right =
            is_token(&dot, SyntaxKind::DOT_TOK) && theirs.is_some_and(|t| t.contains(&member));
        say(Kind::Receiver, at, ours, right, format!("{theirs:?}"));
    }
    answers.sort_by_key(|a| (a.at, a.kind));
    (answers, dumps)
}
