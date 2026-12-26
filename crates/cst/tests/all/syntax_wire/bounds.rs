//! The reader's stack does not grow with the tree, and what it holds is in
//! proportion to the wire.
//!
//! Both are measured of F# 11's facade: the reader is one loop, over any facade's
//! table. The memory is counted in a child copy of this binary, since what is counted is
//! the whole process's.

use borzoi_cst::language_version::LanguageVersion;
use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::stack_probe::{self, Outcome};

use super::schema::{File, Schema, Ty, Value, encode_uint};
use super::{Case, case_of};

/// The most bytes held at once while reading a wire, for each byte of it: a value
/// may take one byte there and three words here, in a vector that may be twice as
/// long as it is full. (A vector's old copy, held while it moves to a longer one, is
/// not counted.)
const BYTES_PER_BYTE: usize = 64;

const CHILD: &str = "syntax_wire::bounds::probe_child";
const CASE_VAR: &str = "BORZOI_SYNTAX_WIRE_CASE";

fn v11() -> &'static (&'static Case, Schema) {
    case_of(LanguageVersion::V11_0).expect("a published facade")
}

/// The smallest value of a field, whose references are to the node just before.
pub fn smallest(ty: &Ty, here: usize, schema: &Schema) -> Value {
    match ty {
        Ty::Bool => Value::Bool(false),
        Ty::U32 | Ty::I32 => Value::Number(0),
        Ty::Text => Value::Text(String::new()),
        Ty::Ref(_) => Value::Node(here - 1),
        Ty::Option(_) => Value::Option(None),
        Ty::List(_) => Value::List(Vec::new()),
        Ty::Value(name) => {
            let fields = schema.values[name][0].1.iter();
            Value::Variant(0, fields.map(|f| smallest(&f.ty, here, schema)).collect())
        }
    }
}

/// A node of type `ty` at `here`, as small as it can be but for the field `set`.
pub fn node(
    schema: &Schema,
    ty: usize,
    here: usize,
    set: Option<(usize, Value)>,
) -> (usize, Vec<Value>) {
    let fields = schema.nodes[ty].1.iter();
    let mut values: Vec<Value> = fields.map(|f| smallest(&f.ty, here, schema)).collect();
    if let Some((field, value)) = set {
        values[field] = value;
    }
    (ty, values)
}

fn file(schema: &Schema, mut nodes: Vec<(usize, Vec<Value>)>) -> Vec<u8> {
    let root = schema.types("ImplFile")[0];
    nodes.push(node(schema, root, nodes.len(), None));
    let language = schema.languages[0].0;
    File { language, nodes }.encoded(schema)
}

/// A million parentheses in one another are read, walked down and dropped on a
/// stack of 64 KiB.
#[test]
fn a_deep_tree_needs_no_deep_stack() {
    const DEPTH: usize = 1_000_000;
    let (_, schema) = v11();
    let paren = schema.types("ParenExpr")[0];
    let inside = |i: usize| (i > 0).then(|| (0, Value::Option(Some(Box::new(Value::Node(i - 1))))));
    let mut nodes: Vec<_> = (0..DEPTH)
        .map(|i| node(schema, paren, i, inside(i)))
        .collect();
    // Each of these holds the one before: an expression, a declaration of it, a
    // module of that and the file of the module.
    for (ty, field) in [
        ("ExprDecl", "expr"),
        ("ModuleOrNamespace", "decls"),
        ("ImplFile", "modules"),
    ] {
        let ty = schema.types(ty)[0];
        let at = schema.nodes[ty]
            .1
            .iter()
            .position(|f| f.name == field)
            .unwrap();
        let last = Value::Node(nodes.len() - 1);
        let holds = match schema.nodes[ty].1[at].ty {
            Ty::Option(_) => Value::Option(Some(Box::new(last))),
            _ => Value::List(vec![last]),
        };
        nodes.push(node(schema, ty, nodes.len(), Some((at, holds))));
    }
    let language = schema.languages[0].0;
    let bytes = File { language, nodes }.encoded(schema);
    let depth = std::thread::Builder::new()
        .stack_size(64 << 10)
        .spawn(move || {
            use borzoi_syntax_wire::v11::{Expr, File, ModuleDecl, ParsedInput};
            let file = File::read(&bytes).expect("a file of the schema");
            let ParsedInput::ImplFile(root) = file.root() else {
                panic!("an implementation file")
            };
            let module = root.modules().next().expect("a module");
            let Some(ModuleDecl::Expr(decl)) = module.decls().next() else {
                panic!("an expression")
            };
            let mut depth = 0;
            let mut at = decl.expr();
            while let Some(Expr::Paren(paren)) = at {
                depth += 1;
                at = paren.inner();
            }
            depth
        })
        .expect("spawn")
        .join()
        .expect("no overflow");
    assert_eq!(depth, DEPTH);
}

/// How much reading `bytes` held for each of them.
fn held_per_byte(case: &Case, bytes: &[u8]) -> usize {
    alloc_limit::reset_peak();
    let before = alloc_limit::live_bytes();
    let _answer = (case.read)(bytes, &mut |_, _| {});
    (alloc_limit::peak_bytes() - before) / bytes.len()
}

/// Wires that are nearly all one thing: each node type, many times and as small
/// as it can be; each list, long; and lists that claim more than there is.
fn long_wires(schema: &Schema) -> Vec<(String, Vec<u8>)> {
    const N: usize = 20_000;
    let mut out = Vec::new();
    for (ty, (name, fields)) in schema.nodes.iter().enumerate() {
        let many = (0..N).map(|i| node(schema, ty, i, None)).collect();
        out.push((format!("many {name}"), file(schema, many)));
        for (at, field) in fields.iter().enumerate() {
            let Ty::List(inner) = &field.ty else {
                continue;
            };
            // Something for the list's references to be to.
            let first = match &**inner {
                Ty::Ref(name) => schema.types(name)[0],
                Ty::Value(value) => {
                    let mut carried = schema.values[value][0].1.iter();
                    let needs = carried.find_map(|f| match &f.ty {
                        Ty::Ref(name) => Some(schema.types(name)[0]),
                        _ => None,
                    });
                    needs.unwrap_or(ty)
                }
                _ => ty,
            };
            let items = vec![smallest(inner, 1, schema); N];
            let nodes = vec![
                node(schema, first, 0, None),
                node(schema, ty, 1, Some((at, Value::List(items)))),
            ];
            out.push((format!("{name}.{}", field.name), file(schema, nodes)));
        }
    }
    // Each node claims a list of all that is left.
    let module = schema.types("ImplFile")[0];
    let mut lies = schema.digest.to_le_bytes().to_vec();
    encode_uint(schema.languages[0].0, &mut lies);
    encode_uint(N as u64, &mut lies);
    encode_uint(module as u64, &mut lies);
    encode_uint(2 * N as u64, &mut lies);
    lies.extend(std::iter::repeat_n(0, 2 * N));
    out.push(("a list that lies".to_owned(), lies));
    out
}

#[test]
#[ignore = "child-process entry for the wire's bounds"]
fn probe_child() {
    if stack_probe::requested_case(CASE_VAR).is_none() {
        return;
    }
    let (case, schema) = v11();
    let wires = long_wires(schema);
    alloc_limit::count_from_now();
    let worst = (wires.iter())
        .map(|(name, bytes)| (held_per_byte(case, bytes), name))
        .max()
        .expect("a wire");
    stack_probe::report(&format!("{} {}", worst.0, worst.1));
}

#[test]
fn reading_holds_memory_in_proportion_to_the_wire() {
    let Outcome::Survived(facts) = stack_probe::run_case(CHILD, CASE_VAR, "memory") else {
        panic!("reading a long list overflowed")
    };
    let (held, which) = facts.split_once(' ').expect("a count and a name");
    let held: usize = held.parse().expect("a count");
    assert!(held > 0, "nothing was counted");
    assert!(
        held <= BYTES_PER_BYTE,
        "{which} held {held} bytes for each of the wire's"
    );
}
