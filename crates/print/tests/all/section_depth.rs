//! The check across a file's sections needs no stack for a namespace's
//! depth.
//!
//! A namespace's path is a list of segments ([`EntityPath`]), which the
//! printer writes in a loop, so a section of any depth prints on any stack.
//! [`Sections::new`] keeps what the file declares in each namespace of each
//! section's path, and must do so without a frame a segment: on
//! [`PROBE_STACK_BYTES`] it takes, and lets go of, sections [`DEPTH`]
//! namespaces deep. The case runs in a child copy of this binary
//! ([`stack_probe`]), since an overflow aborts the process.
//!
//! A check that stopped near the top would survive any stack, so the
//! sections declare their types in the innermost namespace: two of one path
//! that each declare `X` must be refused for it, and two that declare `X`
//! and `Y` must be built, and print with every segment. A second path that
//! differs only at the final segment can declare its own `X`.

use borzoi_oracle_harness::stack_probe::{self, Outcome};
use borzoi_print::names::{EntityName, EntityPath, Ident, UnionCaseName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    DeclRefusal, ImplFile, ModuleBody, ModuleDecl, ModuleDecls, Namespace, NamespaceName, Sections,
    TypeDefn, TypeRepr, UnionCase,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::DefaultVersion;

/// The stack the check and the printer run on.
const PROBE_STACK_BYTES: usize = 1 << 18;

/// How many namespaces deep the sections are: a walk that kept one byte of
/// stack a segment would overflow [`PROBE_STACK_BYTES`].
const DEPTH: usize = 1 << 18;

/// The child entry's full test path, for [`stack_probe::run_case`].
const CHILD: &str = "section_depth::probe_child";

/// The variable that tells a child to run the case.
const CASE_VAR: &str = "BORZOI_PRINT_SECTION_DEPTH_CASE";

/// What a child that ran the case reports.
const TAKEN: &str = "refused X, built and printed X beside Y";

fn entity(s: &str) -> EntityName {
    EntityName::new(Ident::new(s).expect("an identifier")).expect("an entity's name")
}

/// A namespace of [`DEPTH`] segments declaring `type <name> = | C`.
fn section(last: &str, name: &str) -> Namespace<DefaultVersion> {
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
    let mut segments = vec![entity("A"); DEPTH - 1];
    segments.push(entity(last));
    let path = EntityPath(Vec1::from_vec(segments).expect("a segment"));
    Namespace::new(NamespaceName::Named(path), body).expect("a section of no value")
}

#[test]
#[ignore = "child-process entry for section_depth"]
fn probe_child() {
    if stack_probe::requested_case(CASE_VAR).is_none() {
        return;
    }
    let clashing = Vec1::new(section("B", "X"), vec![section("B", "X")]);
    let apart = Vec1::new(
        section("B", "X"),
        vec![section("B", "Y"), section("C", "X")],
    );
    // Each check's scope is dropped where the check ran, on the probe's
    // stack; the sections, whose paths are lists, come back.
    let printed = stack_probe::on_stack(PROBE_STACK_BYTES, move || {
        let refused = Sections::new(clashing);
        assert_eq!(refused, Err(DeclRefusal::SectionsClash("X".to_owned())));
        let built = Sections::new(apart).expect("sections that declare X and Y");
        print_impl_file(&ImplFile::Namespaces(built))
    });
    let prefix = "A.".repeat(DEPTH - 1);
    let paths: Vec<_> = printed
        .lines()
        .filter_map(|line| line.strip_prefix("namespace "))
        .collect();
    assert_eq!(paths.len(), 3);
    for (path, last) in paths.iter().zip(["B", "B", "C"]) {
        assert_eq!(path.strip_prefix(&prefix), Some(last));
    }
    stack_probe::report(TAKEN);
}

#[test]
fn the_check_takes_sections_of_any_depth() {
    assert_eq!(
        stack_probe::run_case(CHILD, CASE_VAR, "deep"),
        Outcome::Survived(TAKEN.to_owned())
    );
}
