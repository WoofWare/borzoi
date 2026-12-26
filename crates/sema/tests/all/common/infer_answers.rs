//! Every answer inference publishes for a program, each held to FCS: types,
//! binders, member resolutions and receivers.
//!
//! **Certain implies exact, for every kind.** A type or binder is FCS's at the
//! same range. A member resolution is the member FCS records a use of there, by
//! its documentation comment ID, which tells one overload from another. A
//! receiver is recorded only where FCS looked a member up, and its type is the
//! one FCS names in its use of the member after the dot (`System.String.Length`):
//! so a program graded here reads no inherited member. An answer where FCS has
//! nothing is a wrong answer.

use std::collections::HashMap;

use borzoi_assembly::doc_id::{DocIdDialect, member_doc_id, type_doc_name};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    AssemblyEnv, EntityHandle, MemberIndex, PrecedingTypes, ProjectItems, Resolution,
    SyntaxRecovery, infer_file, resolve_file,
};

use super::{GradedDumps, fixture_file, full_bcl_env, invoke_fcs_dump, parse_fcs_uses};

/// A kind of answer inference publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// An expression's type.
    Type,
    /// A binder's type.
    Binder,
    /// The member an access resolves to, as its documentation comment ID
    /// (`M:System.String.PadLeft(System.Int32)`).
    Member,
    /// The type of a member access's receiver, at the dot.
    Receiver,
}

/// One answer inference published.
#[derive(Debug, Clone)]
pub struct Answer {
    pub kind: Kind,
    /// Where: the half-open byte range it is keyed by.
    pub at: (usize, usize),
    pub says: String,
    /// What FCS has there, where that is something else.
    pub wrong: Option<String>,
}

/// The documentation comment ID of the member at `idx` of `parent`, a type that
/// no other encloses.
pub fn member_signature(env: &AssemblyEnv, parent: EntityHandle, idx: MemberIndex) -> String {
    let decl = type_doc_name(env.entity(parent), None, DocIdDialect::Metadata)
        .expect("the type has a name");
    member_doc_id(&decl, env.member_at(parent, idx))
}

/// Every answer inference publishes for `source`, each held to FCS, and FCS's
/// types.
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
    // FCS records a use of a member over the whole access, so it is told by
    // where the member's name ends: each by its full name, and by its ID.
    let mut member_use: HashMap<usize, Vec<String>> = HashMap::new();
    let mut member_ids: HashMap<usize, Vec<String>> = HashMap::new();
    for u in uses.iter().filter(|u| !u.is_from_definition) {
        let name = u.full_name.clone().unwrap_or_default();
        member_use.entry(u.end).or_default().push(name);
        let id = u.xml_doc_sig.clone().unwrap_or_default();
        member_ids.entry(u.end).or_default().push(id);
    }

    let mut answers = Vec::new();
    let mut say = |kind, at, says: String, right: bool, theirs: String| {
        answers.push(Answer {
            kind,
            at,
            says,
            wrong: (!right).then_some(theirs),
        });
    };
    for (range, ty) in inferred.types() {
        let at = (usize::from(range.start()), usize::from(range.end()));
        if !dumps.is_ungraded(at) {
            let (ours, theirs) = (ty.render(env), dumps.types.get(&at));
            let right = theirs == Some(&ours);
            say(Kind::Type, at, ours, right, format!("{theirs:?}"));
        }
    }
    for (&id, ty) in inferred.def_types() {
        let range = resolved.def(id).range;
        let at = (usize::from(range.start()), usize::from(range.end()));
        if !dumps.is_ungraded(at) {
            let (ours, theirs) = (ty.render(env), dumps.binders.get(&at));
            let right = theirs == Some(&ours) && !dumps.hides_constraint(at, &ours);
            say(Kind::Binder, at, ours, right, format!("{theirs:?}"));
        }
    }
    for (range, resolution) in inferred.member_resolutions() {
        let Resolution::Member { parent, idx } = *resolution else {
            panic!("a member resolution is a member: {resolution:?}");
        };
        let at = (usize::from(range.start()), usize::from(range.end()));
        let ours = member_signature(env, parent, idx);
        let theirs = member_ids.get(&at.1);
        let right = theirs.is_some_and(|t| t.contains(&ours));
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
        let right = theirs.is_some_and(|t| t.contains(&member));
        say(Kind::Receiver, at, ours, right, format!("{theirs:?}"));
    }
    answers.sort_by_key(|a| (a.at, a.kind));
    (answers, dumps)
}
