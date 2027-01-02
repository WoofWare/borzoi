//! Checking and printing a namespace should take the same amount of stack
//! however many segments its name contains.
//!
//! Two sections declare types in the same deeply nested namespace. If both
//! declare `X`, [`Sections::new`] must catch the duplicate. If one declares
//! `X` and the other `Y`, the printer must write both paths in full.
//! This catches a check that saves stack by stopping partway down the path.
//!
//! Run the test in a child process because a stack overflow aborts the process.

use borzoi_oracle_harness::stack_probe::{self, Outcome};
use borzoi_print::names::{EntityName, EntityPath, Ident, UnionCaseName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    DeclRefusal, FileContents, ImplFile, ModuleBody, ModuleDecl, ModuleDecls, Namespace,
    NamespaceName, Sections, TypeDefn, TypeRepr, UnionCase,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::DefaultVersion;

/// The stack the check and the printer run on.
const PROBE_STACK_BYTES: usize = 1 << 18;

/// Number of segments in each path. Even one byte of stack per segment
/// would exhaust the probe stack.
const DEPTH: usize = 1 << 18;

/// The child entry's full test path, for [`stack_probe::run_case`].
const CHILD: &str = "section_depth::probe_child";

/// The variable that tells a child to run the case.
const CASE_VAR: &str = "BORZOI_PRINT_SECTION_DEPTH_CASE";

/// Message from the child after both checks pass.
const TAKEN: &str = "refused X, built and printed X beside Y";

fn entity(s: &str) -> EntityName {
    EntityName::new(Ident::new(s).expect("an identifier")).expect("an entity's name")
}

/// `namespace A.A.A` ([`DEPTH`] segments) declaring `type <name> = | C`.
fn section(name: &str) -> Namespace<DefaultVersion> {
    let case = UnionCaseName::new(Ident::new("C").expect("an identifier")).expect("a case's name");
    let cases = Vec1::new(
        UnionCase::new(case, Vec::new()).expect("a case"),
        Vec::new(),
    );
    let defn = TypeDefn::new(
        Vec::new(),
        None,
        entity(name),
        Vec::new(),
        TypeRepr::Union {
            cases,
            members: Vec::new(),
        },
    )
    .expect("a definition");
    let decls = vec![ModuleDecl::Types(Vec1::new(defn, Vec::new()))];
    let body = ModuleBody::NonRec(ModuleDecls::new(decls).expect("one declaration"));
    let path = EntityPath(Vec1::from_vec(vec![entity("A"); DEPTH]).expect("a segment"));
    Namespace::new(NamespaceName::Named(path), body).expect("a section of no value")
}

#[test]
#[ignore = "child-process entry for section_depth"]
fn probe_child() {
    if stack_probe::requested_case(CASE_VAR).is_none() {
        return;
    }
    let clashing = Vec1::new(section("X"), vec![section("X")]);
    let apart = Vec1::new(section("X"), vec![section("Y")]);
    // Drop the scope on the same small stack as the check itself.
    let printed = stack_probe::on_stack(PROBE_STACK_BYTES, move || {
        let refused = Sections::new(clashing);
        assert_eq!(refused, Err(DeclRefusal::SectionsClash("X".to_owned())));
        let built = Sections::new(apart).expect("sections that declare X and Y");
        print_impl_file(&ImplFile::from(FileContents::Namespaces(built)))
    });
    assert_eq!(
        printed.matches("A.").count(),
        2 * (DEPTH - 1),
        "every segment of both sections"
    );
    stack_probe::report(TAKEN);
}

#[test]
fn deep_namespace_paths_fit_on_a_small_stack() {
    assert_eq!(
        stack_probe::run_case(CHILD, CASE_VAR, "deep"),
        Outcome::Survived(TAKEN.to_owned())
    );
}
