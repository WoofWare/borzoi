//! The wire form of a facade's syntax tree (`borzoi-syntax-wire`), held to its
//! schema.
//!
//! Two programs meet here: the crate's reader; and [`schema`], an encoder, a
//! decoder and a generator that know the format from the schemas and
//! `docs/syntax-wire.md` and nothing else. Every question is asked by [`table`],
//! which astgen generates from the locks, so no node type, enum or accessor is
//! left out by hand. The properties, for every distinct published facade:
//!
//! - of every file drawn from the schema, each accessor answers with what was
//!   drawn, and two answers that are one node there are one node when read
//!   ([`drawn`]);
//! - of any bytes near a wire, the reader takes those that are a file of the
//!   schema and refuses the rest ([`drawn`]);
//! - the reader's memory is in proportion to the wire, and its stack does not
//!   grow with the tree, which is measured of F# 11's ([`bounds`]);
//! - a schema has a place for each line of its facade's lock ([`locks`]);
//! - bytes written when a schema was last changed keep reading, as they did
//!   ([`frozen`]).

mod bounds;
mod drawn;
mod frozen;
mod locks;
mod schema;

use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_syntax_wire::ReadError;

use schema::Schema;

/// What an accessor answers, whichever of the two answers it.
pub enum Answer<'a> {
    Bool(bool),
    Number(i64),
    Text(String),
    Option(Option<Box<Answer<'a>>>),
    List(Vec<Answer<'a>>),
    /// A variant, and what it carries: for a dispatch enum, its node.
    Variant(String, Vec<Answer<'a>>),
    Node(Node<'a>),
}

/// A node, which can be asked for what its accessors answer.
pub struct Node<'a> {
    pub ty: String,
    pub id: Id,
    /// Each accessor's name, and its answer.
    pub ask: Ask<'a>,
}

type Ask<'a> = Box<dyn Fn() -> Vec<(String, Answer<'a>)> + 'a>;

/// Which node of its tree a node is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Id {
    /// What the reader prints for the node, which holds its place in the wire.
    Read(String),
    Drawn(usize),
}

/// Compares every node that `one` and `other` reach, by every accessor, and
/// gives how many there are. Each node is asked once, so this takes time linear in
/// the tree though its accessors overlap.
fn compare(one: Answer<'_>, other: Answer<'_>) -> Result<usize, String> {
    let mut work = vec![("the root".to_owned(), one, other)];
    let mut met: HashMap<Id, Id> = HashMap::new();
    let mut met_back: HashMap<Id, Id> = HashMap::new();
    while let Some((path, one, other)) = work.pop() {
        match (one, other) {
            (Answer::Bool(a), Answer::Bool(b)) if a == b => {}
            (Answer::Number(a), Answer::Number(b)) if a == b => {}
            (Answer::Text(a), Answer::Text(b)) if a == b => {}
            (Answer::Option(None), Answer::Option(None)) => {}
            (Answer::Option(Some(a)), Answer::Option(Some(b))) => work.push((path, *a, *b)),
            (Answer::List(a), Answer::List(b)) if a.len() == b.len() => {
                let pairs = a.into_iter().zip(b).enumerate();
                work.extend(pairs.map(|(i, (a, b))| (format!("{path}[{i}]"), a, b)));
            }
            (Answer::Variant(a, xs), Answer::Variant(b, ys)) if a == b && xs.len() == ys.len() => {
                let pairs = xs.into_iter().zip(ys);
                work.extend(pairs.map(|(x, y)| (format!("{path} as {a}"), x, y)));
            }
            (Answer::Node(a), Answer::Node(b)) if a.ty == b.ty => {
                let (there, back) = (met.get(&a.id), met_back.get(&b.id));
                if there.is_some() || back.is_some() {
                    if (there, back) != (Some(&b.id), Some(&a.id)) {
                        return Err(format!(
                            "{path}: {:?} is {:?} here and {there:?} elsewhere",
                            a.id, b.id
                        ));
                    }
                    continue;
                }
                met.insert(a.id.clone(), b.id.clone());
                met_back.insert(b.id.clone(), a.id.clone());
                let (asked, too) = ((a.ask)(), (b.ask)());
                if asked.len() != too.len() {
                    return Err(format!("{path}: a {} has other accessors", a.ty));
                }
                for ((name, x), (name_too, y)) in asked.into_iter().zip(too) {
                    if name != name_too {
                        return Err(format!("{path}: `{name}` is asked against `{name_too}`"));
                    }
                    work.push((format!("{}#{}.{name}", a.ty, met.len()), x, y));
                }
            }
            (a, b) => return Err(format!("{path}: {} is not {}", a.brief(), b.brief())),
        }
    }
    Ok(met.len())
}

/// Everything `root` leads to, as text: each node once, numbered as it is met, with
/// what each of its accessors answers.
fn transcript(root: Answer<'_>) -> String {
    fn write<'a>(
        answer: Answer<'a>,
        met: &mut HashMap<Id, usize>,
        ahead: &mut VecDeque<(usize, Node<'a>)>,
        out: &mut String,
    ) {
        match answer {
            Answer::Bool(b) => out.push_str(&b.to_string()),
            Answer::Number(n) => out.push_str(&n.to_string()),
            Answer::Text(s) => out.push_str(&format!("{s:?}")),
            Answer::Option(None) => out.push('-'),
            Answer::Option(Some(answer)) => write(*answer, met, ahead, out),
            Answer::List(answers) => {
                out.push('[');
                for answer in answers {
                    write(answer, met, ahead, out);
                    out.push(' ');
                }
                out.push(']');
            }
            Answer::Variant(name, answers) => {
                out.push_str(&format!("{name}("));
                for answer in answers {
                    write(answer, met, ahead, out);
                    out.push(' ');
                }
                out.push(')');
            }
            Answer::Node(node) => {
                let next = met.len();
                let number = *met.entry(node.id.clone()).or_insert(next);
                out.push_str(&format!("{}#{number}", node.ty));
                if number == next {
                    ahead.push_back((number, node));
                }
            }
        }
    }
    let (mut met, mut ahead, mut out) = (HashMap::new(), VecDeque::new(), String::new());
    write(root, &mut met, &mut ahead, &mut out);
    while let Some((number, node)) = ahead.pop_front() {
        for (name, answer) in (node.ask)() {
            out.push_str(&format!("\n{}#{number}.{name} = ", node.ty));
            write(answer, &mut met, &mut ahead, &mut out);
        }
    }
    out
}

impl Answer<'_> {
    /// This, for an error: no more than one level of it.
    fn brief(&self) -> String {
        match self {
            Answer::Bool(b) => b.to_string(),
            Answer::Number(n) => n.to_string(),
            Answer::Text(s) => format!("{s:?}"),
            Answer::Option(None) => "nothing".to_owned(),
            Answer::Option(Some(a)) => format!("some {}", a.brief()),
            Answer::List(items) => format!("a list of {}", items.len()),
            Answer::Variant(name, _) => name.clone(),
            Answer::Node(n) => format!("the {} {:?}", n.ty, n.id),
        }
    }
}

/// Holds the reader's equality to what it prints, which names a node by its place:
/// each answer is equal to itself, and to the one after it if they print alike.
fn equal_as_printed<T: PartialEq + std::fmt::Debug>(answers: &[T]) {
    for pair in answers.windows(2) {
        let alike = format!("{:?}", pair[0]) == format!("{:?}", pair[1]);
        assert_eq!(pair[0] == pair[1], alike, "{pair:?}");
    }
    #[allow(clippy::eq_op)]
    let reflexive = answers.iter().all(|a| a == a);
    assert!(reflexive);
}

/// A type an accessor of the reader answers in.
trait Asked<'a> {
    fn asked(self) -> Answer<'a>;
}

impl<'a> Asked<'a> for bool {
    fn asked(self) -> Answer<'a> {
        Answer::Bool(self)
    }
}

impl<'a> Asked<'a> for usize {
    fn asked(self) -> Answer<'a> {
        Answer::Number(self.try_into().expect("a small number"))
    }
}

impl<'a> Asked<'a> for i32 {
    fn asked(self) -> Answer<'a> {
        Answer::Number(self.into())
    }
}

impl<'a> Asked<'a> for &str {
    fn asked(self) -> Answer<'a> {
        Answer::Text(self.to_owned())
    }
}

impl<'a, T: Asked<'a>> Asked<'a> for Option<T> {
    fn asked(self) -> Answer<'a> {
        Answer::Option(self.map(|v| Box::new(v.asked())))
    }
}

impl<'a, T: Asked<'a>> Asked<'a> for Vec<T> {
    fn asked(self) -> Answer<'a> {
        Answer::List(self.into_iter().map(Asked::asked).collect())
    }
}

/// A distinct published facade.
pub struct Case {
    pub module: &'static str,
    pub versions: &'static [LanguageVersion],
    /// Its schema's text.
    pub schema: &'static str,
    /// The digest the reader names.
    pub digest: u64,
    /// Gives a callback the root of what these bytes hold, and what the reader
    /// calls its language version.
    pub read: Read,
}

type Read = fn(&[u8], &mut dyn FnMut(Answer<'_>, &str)) -> Result<(), ReadError>;

macro_rules! facade_case {
    ($facade:ident, [$($version:ident),+]) => {
        Case {
            module: stringify!($facade),
            versions: &[$(::borzoi_cst::language_version::LanguageVersion::$version),+],
            schema: include_str!(concat!(
                "../../../../syntax-wire/schemas/",
                stringify!($facade),
                ".txt"
            )),
            digest: ::borzoi_syntax_wire::$facade::File::SCHEMA,
            read: |bytes, then| {
                let file = ::borzoi_syntax_wire::$facade::File::read(bytes)?;
                then(super::Asked::asked(file.root()), &format!("{:?}", file.language()));
                Ok(())
            },
        }
    };
}

/// What an accessor of the reader answers, given how it answers.
macro_rules! read_answer {
    (one, $answer:expr) => {
        super::Asked::asked($answer)
    };
    (iter, $answer:expr) => {{
        let answers: Vec<_> = $answer.collect();
        super::equal_as_printed(&answers);
        super::Asked::asked(answers)
    }};
}

macro_rules! node_answers {
    ($facade:ident, $name:ident, [$($field:ident: $form:ident),*]) => {
        impl<'a> super::Asked<'a> for ::borzoi_syntax_wire::$facade::$name<'a> {
            fn asked(self) -> super::Answer<'a> {
                super::Answer::Node(super::Node {
                    ty: stringify!($name).to_owned(),
                    id: super::Id::Read(format!("{self:?}")),
                    ask: Box::new(move || {
                        let _node = self;
                        vec![$((stringify!($field).to_owned(), read_answer!($form, _node.$field()))),*]
                    }),
                })
            }
        }
    };
}

macro_rules! enum_answers {
    ($facade:ident, $name:ident, [$($variant:ident),+]) => {
        enum_answers!(@ ::borzoi_syntax_wire::$facade::$name<'a>, [$($variant),+]);
    };
    (@ $of:ty, [$($variant:ident),+]) => {
        impl<'a> super::Asked<'a> for $of {
            fn asked(self) -> super::Answer<'a> {
                match self {
                    $(Self::$variant(node) => super::Answer::Variant(
                        stringify!($variant).to_owned(),
                        vec![node.asked()],
                    ),)+
                }
            }
        }
    };
}

macro_rules! value_answers {
    ($facade:ident, $name:ident, [$($life:lifetime)?], [$($variants:tt)+]) => {
        value_answers!(@ ::borzoi_syntax_wire::$facade::$name<$($life)?>, [$($variants)+]);
    };
    (@ $of:ty, [$($variant:ident $(($($v:ident),+))? $({ $($n:ident),+ })?),+]) => {
        impl<'a> super::Asked<'a> for $of {
            fn asked(self) -> super::Answer<'a> {
                match self {
                    $(Self::$variant $(($($v),+))? $({ $($n),+ })? => super::Answer::Variant(
                        stringify!($variant).to_owned(),
                        vec![$($($v.asked()),+)? $($($n.asked()),+)?],
                    ),)+
                }
            }
        }
    };
}

mod table;

/// Each facade, and its schema.
static CASES: LazyLock<Vec<(&'static Case, Schema)>> = LazyLock::new(|| {
    let schema = |case: &'static Case| (case, Schema::parse(case.schema));
    table::FACADES.iter().map(schema).collect()
});

/// The facade of `lang`, and its schema.
fn case_of(lang: LanguageVersion) -> Option<&'static (&'static Case, Schema)> {
    CASES.iter().find(|(case, _)| case.versions.contains(&lang))
}
