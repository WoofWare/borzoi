//! The generators the host is tested with, as one: a small closed language of them
//! ([`Plan`]), and a generator ([`step`]) that does what the plan in its parameters
//! says. Each asks for the syntax trees of some files in some order, and gives a file
//! made from what it asks for and the answers, which is one file however it cuts its
//! requests into rounds.
//!
//! The tests call [`step`] natively, and run it as the WebAssembly module that this
//! crate is also built as, which is how the two are held to each other.

use borzoi_generator::{Input, Language, Output, Request, Table, Value};
use borzoi_print::tree::{Const, Expr, ImplFile, ModuleDecl, ModuleDecls};
use borzoi_print::version::V9_0;

/// A generator of the language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// What it asks for, in order. One request may stand twice.
    pub asks: Vec<Request>,
    /// How many of `asks` it asks for at a time, over and over. None is 0, and there is
    /// one at least.
    pub rounds: Vec<usize>,
    /// Whether each time it asks for those it has the answers to as well.
    pub again: bool,
    /// How many expressions its file nests around each it is made of.
    pub nested: usize,
    /// Any value, which its file is made from as well.
    pub rest: Value,
}

impl Plan {
    /// The parameters that tell [`step`] to be this generator: `plan`, lines of text of which
    /// the first two say how it cuts its requests into rounds, and `rest`.
    ///
    /// # Panics
    ///
    /// If an input's name has a line break.
    pub fn parameters(&self) -> Table {
        let numbers: Vec<_> = self.rounds.iter().map(usize::to_string).collect();
        let plan = format!("{}\n{}\n{}", numbers.join(" "), self.again, self.lines());
        let entries = [("plan", Value::Text(plan)), ("rest", self.rest.clone())];
        entries.map(|(key, value)| (key.to_owned(), value)).into()
    }

    /// What its file is made from beside the answers: all of it but `rounds` and `again`.
    ///
    /// # Panics
    ///
    /// If an input's name has a line break.
    pub fn subject(&self) -> Vec<u8> {
        format!("{}\n{:?}", self.lines(), self.rest).into_bytes()
    }

    /// The lines of `plan` that say what it asks for and how deep its file is.
    fn lines(&self) -> String {
        let mut text = self.nested.to_string();
        for Request::SyntaxTree { input, language } in &self.asks {
            assert!(!input.contains('\n'), "{input:?} has a line break");
            text.push_str(&format!("\n{} {input}", language.name()));
        }
        text
    }

    fn of(parameters: &Table) -> Option<Plan> {
        let Value::Text(plan) = parameters.get("plan")? else {
            return None;
        };
        let mut lines = plan.split('\n');
        let rounds = lines.next()?.split(' ').map(|n| n.parse().ok());
        let rounds = rounds.collect::<Option<Vec<usize>>>()?;
        let again = lines.next()?.parse().ok()?;
        let nested = lines.next()?.parse().ok()?;
        let ask = |line: &str| {
            let (name, input) = line.split_once(' ')?;
            let language = Language::ALL.into_iter().find(|l| l.name() == name)?;
            let input = input.to_owned();
            Some(Request::SyntaxTree { input, language })
        };
        Some(Plan {
            asks: lines.map(ask).collect::<Option<_>>()?,
            rounds,
            again,
            nested,
            rest: parameters.get("rest")?.clone(),
        })
    }
}

/// The generator.
///
/// # Panics
///
/// If `input` is no [`Input`] whose parameters are a plan's.
pub fn step(input: &[u8]) -> Vec<u8> {
    let input = Input::read(input).expect("the host gives an input");
    let plan = Plan::of(&input.parameters).expect("the parameters are a plan's");
    let mut asked = 0;
    for size in plan.rounds.iter().cycle() {
        let from = if plan.again { 0 } else { asked };
        if asked == plan.asks.len() {
            break;
        }
        asked = (asked + size).min(plan.asks.len());
        let round = &plan.asks[from..asked];
        if round.iter().any(|ask| !input.answers.contains_key(ask)) {
            return Output::Need(round[0].clone(), round[1..].to_vec()).write();
        }
    }
    let answers = plan.asks.iter().map(|ask| input.answers[ask].as_slice());
    let subject = plan.subject();
    let parts = [subject.as_slice()].into_iter().chain(answers);
    let file = file_of(parts, plan.nested);
    Output::Done(borzoi_print_wire::write(&file).expect("not too deep")).write()
}

/// A file of an expression for each of `parts`, inside `nested` others: how many bytes
/// it is, and their hash.
pub fn file_of<'a>(parts: impl IntoIterator<Item = &'a [u8]>, nested: usize) -> ImplFile<V9_0> {
    let decl = |part: &[u8]| {
        let hash = part.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        let text = Expr::Const(Const::String(format!("{} {hash:x}", part.len())));
        ModuleDecl::Expr((0..nested).fold(text, |inner, _| Expr::Lazy(Box::new(inner))))
    };
    let decls = parts.into_iter().map(decl).collect();
    ImplFile::AnonModule(ModuleDecls::new(decls).expect("expressions"))
}

borzoi_generator_author::export!();
