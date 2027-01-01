//! A later Doggerel, simulated: it gives this generator files that have an `Unsupported`
//! in place of some piece of syntax.
//!
//! Each file is a real one with marked records after it. One node of its wire at a time
//! becomes an `Unsupported`, with the identifiers of the source that the node is of. Then
//! the generator has to refuse if the node is in what it copies, or is a declaration that
//! mentions `RemoveOptions`. Otherwise it has to give exactly the file that it gave before.
//! Which of the two is right is worked out here from the wire, by the schema.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use borzoi_cst::syntax::{SyntaxKind, TextSize};
use borzoi_generator::{Input, Output};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use super::*;
use crate::common::{collect_fsharp_corpus_files, corpus_root, par_map, read_utf8_corpus_source};
use crate::syntax_wire::schema::{Schema, Ty, Value as Field};
use crate::syntax_wire::{Id, case_of, compare, schema};

/// What each `Unsupported` here says it is.
const WHAT: &str = "a piece of syntax from F# 99";

fn is_the_attribute(name: &str) -> bool {
    let name = name.replace("``", "");
    name == "RemoveOptions" || name == "RemoveOptionsAttribute"
}

/// The lists of a node that an `Unsupported` is in both of, if it is in one.
const TWO_LISTS: &[(&str, [&str; 2])] = &[
    ("ModuleOrNamespace", ["decls", "sig_decls"]),
    ("NestedModuleDecl", ["decls", "sig_decls"]),
    ("ObjExpr", ["members", "extra_impls"]),
];

/// A reference to a node.
struct Reference {
    holder: usize,
    accessor: String,
    /// The type of the reference.
    to: String,
    node: usize,
}

/// Adds the references in `value`, which `accessor` of the node `holder` gives.
fn references(
    schema: &Schema,
    value: &Field,
    ty: &Ty,
    (holder, accessor): (usize, &str),
    out: &mut Vec<Reference>,
) {
    let at = (holder, accessor);
    match (value, ty) {
        (Field::Node(node), Ty::Ref(to)) => out.push(Reference {
            holder,
            accessor: accessor.to_owned(),
            to: to.clone(),
            node: *node,
        }),
        (Field::Option(Some(value)), Ty::Option(ty)) => references(schema, value, ty, at, out),
        (Field::List(values), Ty::List(ty)) => {
            for value in values {
                references(schema, value, ty, at, out);
            }
        }
        (Field::Variant(tag, values), Ty::Value(name)) => {
            for (value, field) in values.iter().zip(&schema.values[name][*tag].1) {
                references(schema, value, &field.ty, at, out);
            }
        }
        _ => {}
    }
}

/// What the generator has to do if a node is an `Unsupported`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Wanted {
    /// Refuse, naming the record that the node is in.
    RefuseRecord,
    /// Refuse, as the declaration might have a marked record in it.
    RefuseDeclaration,
    /// Give the file that it gives with no `Unsupported`.
    Same,
}

/// A source and its wire.
struct Hiding {
    schema: &'static Schema,
    file: schema::File,
    /// The identifiers in the source of each node.
    identifiers: HashMap<usize, Vec<String>>,
    /// Where the source of each node starts.
    starts: HashMap<usize, TextSize>,
    references: Vec<Reference>,
}

impl Hiding {
    fn new(text: &str) -> Hiding {
        let (case, schema) = case_of(LanguageVersion::V11_0).expect("a published version");
        let options = ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: LanguageVersion::V11_0,
        };
        let parse = parse_with_options(text, options);
        let wire = borzoi_syntax_wire::write(&parse).expect("a source with no errors");
        let file = schema::File::decode(schema, &wire).expect("a file of the schema");
        let same = compare((case.parsed)(&parse), file.root(schema)).expect("one tree");
        let mut starts = HashMap::new();
        let identifiers = same
            .into_iter()
            .map(|(parsed, drawn)| match (parsed, drawn) {
                (Id::Parsed(parsed), Id::Drawn(drawn)) => {
                    let mut names = Vec::new();
                    for token in parsed
                        .descendants_with_tokens()
                        .filter_map(|e| e.into_token())
                    {
                        let is_name = match token.kind() {
                            // Of an operator's name too, such as `+`.
                            SyntaxKind::IDENT_TOK => token
                                .text()
                                .starts_with(|c: char| c.is_alphabetic() || "_`".contains(c)),
                            SyntaxKind::GET_TOK | SyntaxKind::SET_TOK => true,
                            _ => false,
                        };
                        if is_name && !names.iter().any(|name| name == token.text()) {
                            names.push(token.text().to_owned());
                        }
                    }
                    starts.insert(drawn, parsed.text_range().start());
                    (drawn, names)
                }
                other => panic!("a parse against a wire, and not {other:?}"),
            });
        let identifiers = identifiers.collect();
        let mut all = Vec::new();
        for (holder, (ty, values)) in file.nodes.iter().enumerate() {
            for (value, field) in values.iter().zip(&schema.nodes[*ty].1) {
                references(schema, value, &field.ty, (holder, &field.name), &mut all);
            }
        }
        Hiding {
            schema,
            file,
            identifiers,
            starts,
            references: all,
        }
    }

    fn ty(&self, node: usize) -> &str {
        &self.schema.nodes[self.file.nodes[node].0].0
    }

    fn held(&self, holder: usize, accessor: &str) -> impl Iterator<Item = usize> {
        let mine = move |r: &&Reference| r.holder == holder && r.accessor == accessor;
        self.references.iter().filter(mine).map(|r| r.node)
    }

    /// The nodes that `from` leads to, and it.
    fn under(&self, from: usize) -> BTreeSet<usize> {
        let mut under = BTreeSet::from([from]);
        // A node is after every node that it refers to.
        for r in self.references.iter().rev() {
            if under.contains(&r.holder) {
                under.insert(r.node);
            }
        }
        under
    }

    /// Every node that can be an `Unsupported`, with what the generator has to do then, and
    /// how its refusal starts if that is to refuse.
    fn hideable(&self) -> BTreeMap<usize, (Wanted, String)> {
        let marker = ("Unsupported".to_owned(), "Unsupported".to_owned());
        let can_be = |to: &String| (self.schema.enums.get(to)).is_some_and(|v| v.contains(&marker));
        let mut hideable = BTreeMap::new();
        let mut not = BTreeSet::new();
        for r in &self.references {
            if !can_be(&r.to) {
                not.insert(r.node);
            }
            let names = &self.identifiers[&r.node];
            let is_declaration = r.to == "ModuleDecl" || r.to == "SigDecl";
            if is_declaration && names.iter().any(|name| is_the_attribute(name)) {
                let says = "a declaration in the input \"source\" mentions RemoveOptions, ";
                hideable.insert(r.node, (Wanted::RefuseDeclaration, says.to_owned()));
            } else {
                hideable
                    .entry(r.node)
                    .or_insert((Wanted::Same, String::new()));
            }
        }
        for defn in (0..self.file.nodes.len()).filter(|node| self.ty(*node) == "TypeDefn") {
            let lists = self.held(defn, "attributes");
            let mut attributes = lists.flat_map(|list| self.held(list, "attributes"));
            let is_marked = attributes.any(|attribute| {
                let name = self.held(attribute, "type_name").next().expect("a name");
                let last = self.identifiers[&name].last();
                last.is_some_and(|last| is_the_attribute(last))
            });
            if is_marked {
                let name = self.held(defn, "long_id").next().expect("a name");
                let name = self.identifiers[&name].join(".");
                let says = format!("{name}, which is marked RemoveOptions, ");
                for node in self.under(self.held(defn, "repr").next().expect("a record")) {
                    hideable.insert(node, (Wanted::RefuseRecord, says.clone()));
                }
            }
        }
        hideable.retain(|node, _| !not.contains(node));
        hideable
    }

    /// Where `node` is in one of [`TWO_LISTS`] and not in the other: the node that has the
    /// lists, and the accessor of the list without it.
    fn other_lists(&self, node: usize) -> Vec<(usize, &'static str)> {
        let mut others = Vec::new();
        for r in self.references.iter().filter(|r| r.node == node) {
            let lists = TWO_LISTS.iter().filter(|(ty, _)| *ty == self.ty(r.holder));
            for (_, [one, two]) in lists {
                for (this, other) in [(one, two), (two, one)] {
                    if r.accessor == *this && !self.held(r.holder, other).any(|n| n == node) {
                        others.push((r.holder, *other));
                    }
                }
            }
        }
        others
    }

    /// The wire with an `Unsupported` for `node`.
    fn hide(&self, node: usize) -> Vec<u8> {
        let names = self.identifiers[&node].iter().cloned().map(Field::Text);
        let mut file = self.file.clone();
        file.nodes[node] = (
            self.schema.types("Unsupported")[0],
            vec![Field::List(names.collect()), Field::Text(WHAT.to_owned())],
        );
        for (holder, accessor) in self.other_lists(node) {
            let (ty, values) = &mut file.nodes[holder];
            let fields = &self.schema.nodes[*ty].1;
            let at = fields.iter().position(|f| f.name == accessor);
            let Field::List(items) = &mut values[at.expect("the accessor")] else {
                panic!("{accessor} is a list")
            };
            // The items of each list are in the order of the source.
            let is_before = |item: &Field| match item {
                Field::Node(item) => self.starts[item] < self.starts[&node],
                other => panic!("a node, and not {other:?}"),
            };
            let place = items.partition_point(is_before);
            items.insert(place, Field::Node(node));
        }
        file.encoded(self.schema)
    }
}

/// Hides nodes of `text` one at a time: up to `most` for each thing that the generator can
/// have to do. Gives how often it had to do each, the types of the references that the
/// nodes it ignored were at, and the lists that an `Unsupported` was added to as they did not
/// have the node.
fn check_hidden(text: &str, most: usize) -> (BTreeMap<Wanted, usize>, [BTreeSet<String>; 2]) {
    let source = InputFile {
        contents: text.into(),
        kind: Some(FileKind::Impl),
    };
    let declared = Declared {
        files: BTreeMap::from([("source".to_owned(), source)]),
        symbols: BTreeMap::new(),
    };
    let mut last = Vec::new();
    let whole = run(
        |input| {
            last = input.to_vec();
            Ok(step(input))
        },
        Table::new(),
        &declared,
    );
    whole.unwrap_or_else(|why| panic!("{why} of:\n{text}"));
    let given = Input::read(&last).expect("the last input");
    let answer = |wire: &[u8]| {
        let mut input = given.clone();
        input.answers.values_mut().for_each(|a| *a = wire.to_vec());
        Output::read(&step(&input.write())).expect("an output")
    };
    let whole = Output::read(&step(&last)).expect("an output");

    let hiding = Hiding::new(text);
    let hideable = hiding.hideable();
    let mut added_to = BTreeSet::new();
    let (mut counts, mut ignored) = (BTreeMap::new(), BTreeSet::new());
    for wanted in [
        Wanted::RefuseRecord,
        Wanted::RefuseDeclaration,
        Wanted::Same,
    ] {
        let nodes = hideable.iter().filter(|(_, (w, _))| *w == wanted);
        let nodes: Vec<usize> = nodes.map(|(node, _)| *node).collect();
        // All of them, or some from all over the file, and then a few that are in one of
        // two lists.
        let some = |nodes: Vec<usize>, most: usize| match nodes.len() <= most {
            true => nodes,
            false => (0..most).map(|i| nodes[i * nodes.len() / most]).collect(),
        };
        let in_one = |ty: &str| {
            let in_lists = hiding
                .references
                .iter()
                .filter(|r| hiding.ty(r.holder) == ty);
            let in_lists = in_lists.map(|r| r.node).filter(|node| nodes.contains(node));
            let in_one = in_lists.filter(|node| !hiding.other_lists(*node).is_empty());
            some(in_one.collect(), 5)
        };
        let in_one: Vec<usize> = TWO_LISTS.iter().flat_map(|(ty, _)| in_one(ty)).collect();
        for node in some(nodes, most).into_iter().chain(in_one) {
            let given = answer(&hiding.hide(node));
            let lists = hiding.other_lists(node).into_iter();
            added_to.extend(lists.map(|(holder, list)| format!("{}.{list}", hiding.ty(holder))));
            let hidden = || format!("{} {:?}", hiding.ty(node), hiding.identifiers[&node]);
            match wanted {
                Wanted::Same => {
                    assert!(given == whole, "{given:?} with no {} in:\n{text}", hidden());
                    let to = hiding.references.iter().filter(|r| r.node == node);
                    ignored.extend(to.map(|r| r.to.clone()));
                }
                Wanted::RefuseRecord | Wanted::RefuseDeclaration => {
                    let Output::Refuse(why) = given else {
                        panic!("a file, with no {} in:\n{text}", hidden());
                    };
                    assert!(why.contains(WHAT), "{why:?} with no {}", hidden());
                    let says = &hideable[&node].1;
                    assert!(why.starts_with(says), "{why:?}, and not {says:?}");
                }
            }
            *counts.entry(wanted).or_insert(0) += 1;
        }
    }
    (counts, [ignored, added_to])
}

/// Myriad's own file, and files of the corpus that are made of namespaces, each with
/// drawn records after it.
#[test]
fn what_it_needs_is_refused_and_the_rest_ignored() {
    let myriad = myriad_corpus_root().join("ConsumePlugin/RecordFile.fs");
    let mut texts = vec![std::fs::read_to_string(myriad).unwrap()];
    let files = collect_fsharp_corpus_files(&corpus_root()).expect("walk the corpus");
    let real = files
        .iter()
        .filter(|path| path.extension().is_some_and(|e| e == "fs"));
    let real = real.filter_map(|path| read_utf8_corpus_source(path));
    // Those that another namespace can follow.
    let of_namespaces = real.filter(|text| {
        let options = ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: LanguageVersion::V11_0,
        };
        let parse = parse_with_options(&format!("{text}\nnamespace Z\n"), options);
        !text.contains("#if") && borzoi_syntax_wire::write(&parse).is_ok()
    });
    let mut runner = TestRunner::deterministic();
    for real in of_namespaces.step_by(6).take(60) {
        let marked = loop {
            let source = source().new_tree(&mut runner).expect("a source").current();
            if !source.marked().is_empty() {
                break source.text();
            }
        };
        texts.push(format!("{real}\n{marked}"));
    }
    assert!(texts.len() > 40, "{} files", texts.len());

    let (mut counts, mut ignored) = (BTreeMap::new(), BTreeSet::new());
    let mut added_to = BTreeSet::new();
    for (one, [at, lists]) in par_map(texts.len(), |i| check_hidden(&texts[i], 40)) {
        for (wanted, n) in one {
            *counts.entry(wanted).or_insert(0) += n;
        }
        ignored.extend(at);
        added_to.extend(lists);
    }
    println!(
        "{counts:?} in {} files, ignored at {ignored:?}, added to {added_to:?}",
        texts.len()
    );
    for wanted in [
        Wanted::RefuseRecord,
        Wanted::RefuseDeclaration,
        Wanted::Same,
    ] {
        let least = if wanted == Wanted::RefuseDeclaration {
            60
        } else {
            500
        };
        assert!(counts[&wanted] >= least, "{counts:?}");
    }
    for to in [
        "Expr",
        "MemberDefn",
        "ModuleDecl",
        "Pat",
        "Type",
        "TypeDefnRepr",
    ] {
        assert!(ignored.contains(to), "none ignored at {to}: {ignored:?}");
    }
    for list in ["NestedModuleDecl.sig_decls", "ObjExpr.extra_impls"] {
        assert!(
            added_to.contains(list),
            "none added to {list}: {added_to:?}"
        );
    }
}
