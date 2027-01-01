//! Check the type a user sees when they hover over a symbol.
//!
//! For example, suppose a project defines `let x = 42`. A hover can give
//! the right name while omitting the type or showing the wrong one.
//!
//! * `` `x : int` — value `` agrees with F# Compiler Service (FCS).
//! * `` `x` — value `` omits the type. [`Withheld`] records what we know
//!   about the omission. For a value defined in an earlier file, we also
//!   ask whether hovering over its declaration shows a type.
//! * `` `x : string` — value `` gives the wrong type. The handler test
//!   reports a [failure](super::HandlerDivergence).
//!
//! [`grade_shown`] compares the displayed text with the type FCS reported,
//! rendered by the same F# formatter as the hover. This check assumes the
//! formatter is correct. It accepts different names for type parameters
//! within a single type. Comparing one symbol at a time can't tell whether
//! two separate hovers should have shared a type parameter.
//!
//! For a member in a referenced assembly, we record whether the hover showed
//! a signature from metadata. We don't check the types in that signature.

use std::collections::BTreeMap;

use borzoi::handlers::hover::{TYPES_WITHHELD_MARKER, TypesWithheld};
use borzoi_sema::{AssemblyEnv, Ty, TyPath};
use serde::ser::{Serialize, SerializeMap, Serializer};

use crate::{ProjectUse, UseDecl, ValueKind};

/// How to group hover results by the kind of symbol FCS found and where it
/// was declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SymbolClass {
    /// A parameter, a name bound by a pattern or a local `let`.
    Local,
    /// A module-level `let` declared in the hovered file.
    InFileValue,
    /// A module-level `let` declared in an earlier file of the project.
    EarlierFileValue,
    /// A member of a type the project declares.
    ProjectMember,
    /// A field of a record or class the project declares.
    ProjectField,
    /// A type, module or namespace the project declares.
    ProjectEntity,
    /// A union case or exception the project declares.
    ProjectUnionCase,
    /// A referenced assembly's module-level value or function (`List.map`).
    AssemblyValue,
    /// A referenced assembly's member (`Console.WriteLine`, `s.Length`).
    AssemblyMember,
    /// A referenced assembly's field.
    AssemblyField,
    /// A referenced assembly's type, module or namespace.
    AssemblyEntity,
    /// A referenced assembly's union case or exception.
    AssemblyUnionCase,
    /// An active-pattern case, wherever it is declared.
    ActivePatternCase,
    /// A type parameter.
    TypeParameter,
    /// The information from FCS didn't identify a known kind of symbol.
    Unknown,
    /// FCS reports a constructor call, for example `T()` or `[<Attr>]`.
    /// Hover describes the type.
    Constructor,
}

impl SymbolClass {
    /// All categories, including those absent from a particular run.
    pub const ALL: [SymbolClass; 16] = [
        SymbolClass::Local,
        SymbolClass::InFileValue,
        SymbolClass::EarlierFileValue,
        SymbolClass::ProjectMember,
        SymbolClass::ProjectField,
        SymbolClass::ProjectEntity,
        SymbolClass::ProjectUnionCase,
        SymbolClass::AssemblyValue,
        SymbolClass::AssemblyMember,
        SymbolClass::AssemblyField,
        SymbolClass::AssemblyEntity,
        SymbolClass::AssemblyUnionCase,
        SymbolClass::ActivePatternCase,
        SymbolClass::TypeParameter,
        SymbolClass::Unknown,
        SymbolClass::Constructor,
    ];

    /// The key used for this category in reports.
    pub fn label(self) -> &'static str {
        match self {
            SymbolClass::Local => "local",
            SymbolClass::InFileValue => "in-file-value",
            SymbolClass::EarlierFileValue => "earlier-file-value",
            SymbolClass::ProjectMember => "project-member",
            SymbolClass::ProjectField => "project-field",
            SymbolClass::ProjectEntity => "project-entity",
            SymbolClass::ProjectUnionCase => "project-union-case",
            SymbolClass::AssemblyValue => "assembly-value",
            SymbolClass::AssemblyMember => "assembly-member",
            SymbolClass::AssemblyField => "assembly-field",
            SymbolClass::AssemblyEntity => "assembly-entity",
            SymbolClass::AssemblyUnionCase => "assembly-union-case",
            SymbolClass::ActivePatternCase => "active-pattern-case",
            SymbolClass::TypeParameter => "type-parameter",
            SymbolClass::Unknown => "unknown",
            SymbolClass::Constructor => "constructor",
        }
    }

    /// What we expect when a hover describes this kind of symbol.
    /// For example, a project value should show a type that agrees with FCS.
    /// A member from a referenced assembly should show its signature.
    /// The manifest [lists exceptions](HoverType::listed) individually.
    pub fn expected_verdict(self) -> TypeVerdict {
        match self {
            SymbolClass::Local
            | SymbolClass::InFileValue
            | SymbolClass::EarlierFileValue
            | SymbolClass::ProjectMember
            | SymbolClass::ProjectField => TypeVerdict::Agrees,
            SymbolClass::AssemblyValue
            | SymbolClass::AssemblyMember
            | SymbolClass::AssemblyField => TypeVerdict::ShownSignature,
            SymbolClass::ProjectEntity
            | SymbolClass::ProjectUnionCase
            | SymbolClass::AssemblyEntity
            | SymbolClass::AssemblyUnionCase
            | SymbolClass::ActivePatternCase
            | SymbolClass::TypeParameter
            | SymbolClass::Unknown
            | SymbolClass::Constructor => TypeVerdict::NotAValue,
        }
    }

    /// Classify the use `u` in the file at `hovered` using FCS's record.
    pub fn of(u: &ProjectUse, hovered: &std::path::Path) -> SymbolClass {
        if u.is_constructor {
            return SymbolClass::Constructor;
        }
        let declared = match &u.decl {
            UseDecl::InProject(d) if d.file == hovered => Declared::ThisFile,
            UseDecl::InProject(_) => Declared::EarlierFile,
            UseDecl::Unlocated | UseDecl::OutsideProject(_) => Declared::Assembly,
        };
        let project = declared != Declared::Assembly;
        match (
            u.value.as_ref().and_then(|v| v.kind),
            u.symbol_kind.as_deref(),
        ) {
            (Some(ValueKind::Local), _) => SymbolClass::Local,
            (Some(ValueKind::Module), _) => match declared {
                Declared::ThisFile => SymbolClass::InFileValue,
                Declared::EarlierFile => SymbolClass::EarlierFileValue,
                Declared::Assembly => SymbolClass::AssemblyValue,
            },
            (Some(ValueKind::Member), _) if project => SymbolClass::ProjectMember,
            (Some(ValueKind::Member), _) => SymbolClass::AssemblyMember,
            (Some(ValueKind::Field), _) if project => SymbolClass::ProjectField,
            (Some(ValueKind::Field), _) => SymbolClass::AssemblyField,
            (None, Some("type" | "module" | "namespace")) if project => SymbolClass::ProjectEntity,
            (None, Some("type" | "module" | "namespace")) => SymbolClass::AssemblyEntity,
            (None, Some("unioncase")) if project => SymbolClass::ProjectUnionCase,
            (None, Some("unioncase")) => SymbolClass::AssemblyUnionCase,
            (None, Some("activepatterncase")) => SymbolClass::ActivePatternCase,
            (None, Some("genericparameter")) => SymbolClass::TypeParameter,
            (None, _) => SymbolClass::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declared {
    ThisFile,
    EarlierFile,
    Assembly,
}

/// How the hover describes a value in the project, such as `function` or
/// `parameter`. This label is available even if the hover omits the type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValueLabel {
    Function,
    Value,
    Parameter,
    PatternLocal,
    StaticMember,
    ActivePattern,
    EnumCase,
    RecordField,
}

impl ValueLabel {
    const ALL: [ValueLabel; 8] = [
        ValueLabel::Function,
        ValueLabel::Value,
        ValueLabel::Parameter,
        ValueLabel::PatternLocal,
        ValueLabel::StaticMember,
        ValueLabel::ActivePattern,
        ValueLabel::EnumCase,
        ValueLabel::RecordField,
    ];

    /// Parse the label after the dash in a hover heading. For example,
    /// pass `"function"` for `` `f : int -> int` — function ``.
    /// Returns `None` for a label that doesn't identify a value.
    pub fn of_label(label: &str) -> Option<ValueLabel> {
        Some(match label {
            "function" => ValueLabel::Function,
            "value" => ValueLabel::Value,
            "parameter" => ValueLabel::Parameter,
            "pattern local" => ValueLabel::PatternLocal,
            "static member" => ValueLabel::StaticMember,
            "active pattern" => ValueLabel::ActivePattern,
            "enum case" => ValueLabel::EnumCase,
            "record field" => ValueLabel::RecordField,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            ValueLabel::Function => "function",
            ValueLabel::Value => "value",
            ValueLabel::Parameter => "parameter",
            ValueLabel::PatternLocal => "pattern-local",
            ValueLabel::StaticMember => "static-member",
            ValueLabel::ActivePattern => "active-pattern",
            ValueLabel::EnumCase => "enum-case",
            ValueLabel::RecordField => "record-field",
        }
    }
}

/// What we know about a missing type in a hover that describes a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Withheld {
    /// The value is defined in this file and inference supplied no type for it.
    InFile(ValueLabel),
    /// The value comes from an earlier file. Hovering over its declaration
    /// shows a type that the hover at this use omitted.
    EarlierFileTypedAtDefinition,
    /// The value comes from an earlier file. We couldn't see its type
    /// at the declaration either.
    EarlierFileUntypedAtDefinition,
    /// The compiled signature may have lost a unit of measure.
    Measures,
    /// Borzoi couldn't read how the curried arguments are grouped.
    ArgGroups,
    /// Borzoi couldn't distinguish the member's type parameters from
    /// those of the type it extends.
    TargetTypars,
    /// The hover omitted types for a reason we didn't recognise.
    AssemblyOther,
    /// The hover described a project value but FCS found its declaration
    /// outside the project.
    Elsewhere,
}

impl Withheld {
    /// Translate the hover handler's reason into a category for the report.
    fn of_reason(reason: TypesWithheld) -> Withheld {
        match reason {
            TypesWithheld::Measures => Withheld::Measures,
            TypesWithheld::ArgGroups => Withheld::ArgGroups,
            TypesWithheld::TargetTypars => Withheld::TargetTypars,
        }
    }

    fn all() -> Vec<Withheld> {
        let mut all: Vec<Withheld> = ValueLabel::ALL.into_iter().map(Withheld::InFile).collect();
        all.extend([
            Withheld::EarlierFileTypedAtDefinition,
            Withheld::EarlierFileUntypedAtDefinition,
            Withheld::Measures,
            Withheld::ArgGroups,
            Withheld::TargetTypars,
            Withheld::AssemblyOther,
            Withheld::Elsewhere,
        ]);
        all
    }

    fn label(self) -> String {
        match self {
            Withheld::InFile(label) => format!("in-file-{}", label.label()),
            Withheld::EarlierFileTypedAtDefinition => "earlier-file-typed-at-definition".into(),
            Withheld::EarlierFileUntypedAtDefinition => "earlier-file-untyped-at-definition".into(),
            Withheld::Measures => "assembly-measures".into(),
            Withheld::ArgGroups => "assembly-arg-groups".into(),
            Withheld::TargetTypars => "assembly-target-typars".into(),
            Withheld::AssemblyOther => "assembly-other".into(),
            Withheld::Elsewhere => "declared-elsewhere".into(),
        }
    }
}

/// The result of checking the type in one hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeVerdict {
    /// The displayed type agrees with FCS.
    Agrees,
    /// The type disagrees with FCS or the hover failed another check.
    Wrong,
    /// The hover showed a type. FCS either supplied no type or supplied
    /// one [`parse_canonical`] couldn't read.
    ShownUngraded,
    /// The hover showed a signature from assembly metadata. We record
    /// its presence without checking the types.
    ShownSignature,
    /// The hover omitted the type of a value.
    Withheld(Withheld),
    /// We don't expect a value's type here. For example, the hover
    /// might describe a module, a union case or a type parameter.
    NotAValue,
    /// We couldn't interpret the heading of a hover for a referenced assembly.
    Unread,
    /// The hover said “No definition available”.
    ResolverDeclined,
    /// The server returned no hover.
    NoHover,
    /// The hover gave other information, such as the type of an expression.
    NotASymbol,
}

impl TypeVerdict {
    /// All verdicts, including every reason why a hover might omit a type.
    pub fn all() -> Vec<TypeVerdict> {
        let mut all = vec![
            TypeVerdict::Agrees,
            TypeVerdict::Wrong,
            TypeVerdict::ShownUngraded,
            TypeVerdict::ShownSignature,
        ];
        all.extend(Withheld::all().into_iter().map(TypeVerdict::Withheld));
        all.extend([
            TypeVerdict::NotAValue,
            TypeVerdict::Unread,
            TypeVerdict::ResolverDeclined,
            TypeVerdict::NoHover,
            TypeVerdict::NotASymbol,
        ]);
        all
    }

    /// The key used for this verdict in reports and the manifest.
    pub fn label(self) -> String {
        match self {
            TypeVerdict::Agrees => "agrees".into(),
            TypeVerdict::Wrong => "wrong".into(),
            TypeVerdict::ShownUngraded => "shown-ungraded".into(),
            TypeVerdict::ShownSignature => "shown-signature".into(),
            TypeVerdict::Withheld(why) => format!("withheld-{}", why.label()),
            TypeVerdict::NotAValue => "not-a-value".into(),
            TypeVerdict::Unread => "unread".into(),
            TypeVerdict::ResolverDeclined => "resolver-declined".into(),
            TypeVerdict::NoHover => "no-hover".into(),
            TypeVerdict::NotASymbol => "not-a-symbol".into(),
        }
    }

    /// Does this result describe a symbol whose type we could check separately
    /// from the rest of the hover?
    fn describes_symbol(self) -> bool {
        match self {
            TypeVerdict::Agrees
            | TypeVerdict::ShownUngraded
            | TypeVerdict::ShownSignature
            | TypeVerdict::Withheld(_)
            | TypeVerdict::NotAValue => true,
            TypeVerdict::Wrong
            | TypeVerdict::Unread
            | TypeVerdict::ResolverDeclined
            | TypeVerdict::NoHover
            | TypeVerdict::NotASymbol => false,
        }
    }
}

/// The kind of symbol under the cursor and the result of checking its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HoverType {
    pub class: SymbolClass,
    pub verdict: TypeVerdict,
}

impl HoverType {
    /// Does this hover need a separate line in the manifest for its type?
    /// It does if the server described a symbol and the type result differed
    /// from the [expected one](SymbolClass::expected_verdict). An absent hover
    /// is already covered by the [handler result](super::Outcome).
    pub fn listed(self) -> bool {
        self.verdict.describes_symbol() && self.verdict != self.class.expected_verdict()
    }
}

/// Counts of hover results grouped by symbol class and type verdict.
/// The serialised report includes zero counts, so each run has the same keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoverTypeCensus {
    counts: BTreeMap<HoverType, usize>,
}

impl HoverTypeCensus {
    /// Count one more hover with this result.
    pub fn record(&mut self, grade: HoverType) {
        *self.counts.entry(grade).or_default() += 1;
    }

    /// How many hover results have we recorded?
    pub fn total(&self) -> usize {
        self.counts.values().sum()
    }

    /// How many hovers had this combination of symbol class and verdict?
    pub fn count(&self, grade: HoverType) -> usize {
        self.counts.get(&grade).copied().unwrap_or(0)
    }

    /// Count each verdict across all symbol classes, including zero counts.
    pub fn by_verdict(&self) -> BTreeMap<String, usize> {
        TypeVerdict::all()
            .into_iter()
            .map(|verdict| {
                let n = SymbolClass::ALL
                    .iter()
                    .map(|&class| self.count(HoverType { class, verdict }))
                    .sum();
                (verdict.label(), n)
            })
            .collect()
    }

    /// Count each verdict separately for every symbol class, including zeros.
    pub fn by_class(&self) -> BTreeMap<&'static str, BTreeMap<String, usize>> {
        SymbolClass::ALL
            .iter()
            .map(|&class| {
                let verdicts = TypeVerdict::all()
                    .into_iter()
                    .map(|verdict| (verdict.label(), self.count(HoverType { class, verdict })))
                    .collect();
                (class.label(), verdicts)
            })
            .collect()
    }

    /// Show the totals by verdict, then break them down by symbol class.
    /// Omit zero counts from this text report.
    pub fn render_text(&self) -> String {
        let nonzero = |m: &BTreeMap<String, usize>| {
            m.iter()
                .filter(|(_, n)| **n > 0)
                .map(|(k, n)| format!("{k}={n}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        if self.total() == 0 {
            return "project-corpus-diff hover types: 0 probes\n".to_owned();
        }
        let mut out = format!(
            "project-corpus-diff hover types: {} probes | {}\n",
            self.total(),
            nonzero(&self.by_verdict())
        );
        for (class, verdicts) in self.by_class() {
            if verdicts.values().any(|n| *n > 0) {
                out.push_str(&format!(
                    "project-corpus-diff hover types {class}: {}\n",
                    nonzero(&verdicts)
                ));
            }
        }
        out
    }
}

impl Serialize for HoverTypeCensus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("total", &self.total())?;
        map.serialize_entry("by_verdict", &self.by_verdict())?;
        map.serialize_entry("by_class", &self.by_class())?;
        map.end()
    }
}

/// Read the explanation for missing types in a hover about a referenced
/// assembly. Pass the Markdown body starting with the heading. Returns `None`
/// if the hover has no such explanation and [`Withheld::AssemblyOther`] if
/// it gives an unfamiliar reason.
pub fn assembly_withheld(body: &str) -> Option<Withheld> {
    // Only the paragraph after the heading and context belongs to the
    // handler. Metadata further down can quote the same words.
    let paragraph = body.split("\n\n").nth(2)?;
    if !paragraph.starts_with(TYPES_WITHHELD_MARKER) {
        return None;
    }
    Some(
        TypesWithheld::ALL
            .into_iter()
            .find(|reason| reason.paragraph() == paragraph)
            .map_or(Withheld::AssemblyOther, Withheld::of_reason),
    )
}

/// Render the type FCS reported for this use in the same format as a hover.
/// Returns `None` if FCS omitted the type or [`parse_canonical`] couldn't read it.
pub fn displayed(u: &ProjectUse) -> Option<String> {
    let canon = u.value.as_ref()?.type_canon.as_deref()?;
    // The renderer needs the path segments but doesn't need to resolve
    // them in the project. A fresh table is enough.
    let env = AssemblyEnv::default();
    Some(alpha_normalise(
        &parse_canonical(&env, canon)?.render_fsharp(&env),
    ))
}

/// Whether the type FCS reported for this use has a type parameter in it.
pub fn is_generic(u: &ProjectUse) -> bool {
    displayed(u).is_some_and(|ty| ty.contains('\''))
}

/// Compare the type text `shown` with the type FCS reported for `u`. A
/// disagreement returns an error. If we can't [render FCS's type](displayed),
/// the result is [`TypeVerdict::ShownUngraded`].
pub fn grade_shown(u: &ProjectUse, shown: &str) -> Result<TypeVerdict, String> {
    let Some(theirs) = displayed(u) else {
        return Ok(TypeVerdict::ShownUngraded);
    };
    let ours = alpha_normalise(shown);
    if ours == theirs {
        Ok(TypeVerdict::Agrees)
    } else {
        Err(format!(
            "the hover shows {:?} as type {shown:?}; FCS's is {theirs:?} ({:?})",
            u.name,
            u.value.as_ref().and_then(|v| v.type_canon.as_deref())
        ))
    }
}

/// Rename type parameters in order of first appearance. Repeated occurrences
/// of one parameter keep the same name.
///
/// ```
/// use borzoi_corpus_diff::handler_diff::hover_type::alpha_normalise;
///
/// assert_eq!(alpha_normalise("'T -> 'U -> 'T"), "'a -> 'b -> 'a");
/// assert_eq!(alpha_normalise("'T -> 'T"), "'a -> 'a");
/// ```
pub fn alpha_normalise(text: &str) -> String {
    // Rendering a parameter needs no names from the project.
    let env = AssemblyEnv::default();
    let mut names: Vec<String> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let starts_param = c == '\''
            && (i == 0 || !ident(chars[i - 1]) && chars[i - 1] != '`')
            && chars
                .get(i + 1)
                .is_some_and(|n| n.is_alphabetic() || *n == '_');
        if !starts_param {
            out.push(c);
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < chars.len() && ident(chars[j]) {
            j += 1;
        }
        let name: String = chars[i + 1..j].iter().collect();
        let index = match names.iter().position(|n| *n == name) {
            Some(index) => index,
            None => {
                names.push(name);
                names.len() - 1
            }
        };
        out.push_str(
            &Ty::param(&env, u32::try_from(index).expect("few parameters")).render_fsharp(&env),
        );
        i = j;
    }
    out
}

/// Parse a type in the format `fcs-dump` uses for [`crate::OracleValue::type_canon`],
/// such as `System.Int32 -> 'a`. Use the same `env` when displaying the result.
/// Type parameters are numbered in order of first appearance.
///
/// Supports dotted names, generic arguments, tuples, functions, arrays and
/// parentheses. Returns `None` if the text doesn't fit this syntax. Examples
/// include units of measure, statically resolved type parameters, byrefs,
/// struct tuples and names containing spaces.
pub fn parse_canonical(env: &AssemblyEnv, text: &str) -> Option<Ty> {
    let mut parser = Parser {
        env,
        text,
        at: 0,
        params: Vec::new(),
    };
    let ty = parser.function()?;
    (parser.at == text.len()).then_some(ty)
}

struct Parser<'a> {
    env: &'a AssemblyEnv,
    text: &'a str,
    at: usize,
    params: Vec<&'a str>,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn eat(&mut self, token: &str) -> bool {
        if self.rest().starts_with(token) {
            self.at += token.len();
            true
        } else {
            false
        }
    }

    /// Parse `a -> b -> c` as `a -> (b -> c)`.
    fn function(&mut self) -> Option<Ty> {
        let arg = self.tuple()?;
        if self.eat(" -> ") {
            let ret = self.function()?;
            return Some(Ty::fun(self.env, arg, ret));
        }
        Some(arg)
    }

    /// Parse `a * b * c` as a single tuple. Nested tuples need parentheses.
    fn tuple(&mut self) -> Option<Ty> {
        let mut elems = vec![self.postfix()?];
        while self.eat(" * ") {
            elems.push(self.postfix()?);
        }
        Some(if elems.len() == 1 {
            elems.pop().expect("one element")
        } else {
            Ty::tuple(self.env, elems)
        })
    }

    /// Read a type followed by zero or more array suffixes.
    fn postfix(&mut self) -> Option<Ty> {
        let mut ty = self.atom()?;
        while self.eat("[") {
            let mut rank = 1;
            while self.eat(",") {
                rank += 1;
            }
            if !self.eat("]") {
                return None;
            }
            ty = Ty::array(self.env, ty, rank);
        }
        Some(ty)
    }

    fn atom(&mut self) -> Option<Ty> {
        if self.eat("(") {
            let ty = self.function()?;
            return self.eat(")").then_some(ty);
        }
        if self.eat("'") {
            let len = self
                .rest()
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(self.rest().len());
            let name = &self.rest()[..len];
            if name.is_empty() {
                return None;
            }
            self.at += len;
            let index = match self.params.iter().position(|p| *p == name) {
                Some(index) => index,
                None => {
                    self.params.push(name);
                    self.params.len() - 1
                }
            };
            return Some(Ty::param(self.env, u32::try_from(index).ok()?));
        }
        let name = self.name()?;
        let path: Vec<String> = name.split('.').map(str::to_string).collect();
        if path.iter().any(String::is_empty) {
            return None;
        }
        let mut args = Vec::new();
        if self.eat("<") {
            loop {
                args.push(self.function()?);
                if self.eat(", ") {
                    continue;
                }
                if self.eat(">") {
                    break;
                }
                return None;
            }
        }
        Some(Ty::app(self.env, TyPath::of(self.env, &path), args))
    }

    /// Read a dotted name up to the next space or delimiter.
    fn name(&mut self) -> Option<&'a str> {
        // A space could be part of a compiled identifier or a sign
        // that FCS fell back to display text such as `int list`.
        // Treating either as a single name would make the check unsafe.
        let rest = self.rest();
        let end = rest
            .find(['<', '>', ',', '(', ')', '[', ']', '&', '\'', ' '])
            .unwrap_or(rest.len());
        let name = &rest[..end];
        if name.is_empty() {
            return None;
        }
        self.at += end;
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Use one assembly environment for parsing and displaying types in these tests.
    fn env() -> &'static AssemblyEnv {
        static ENV: std::sync::OnceLock<AssemblyEnv> = std::sync::OnceLock::new();
        ENV.get_or_init(AssemblyEnv::default)
    }

    fn named(path: &str, args: Vec<Ty>) -> Ty {
        Ty::app(
            env(),
            TyPath::of(env(), &path.split('.').collect::<Vec<_>>()),
            args,
        )
    }

    #[test]
    fn the_oracle_currency_reads_back() {
        let int = || Ty::named(env(), "System.Int32");
        assert_eq!(parse_canonical(env(), "System.Int32"), Some(int()));
        assert_eq!(
            parse_canonical(
                env(),
                "('a -> 'b) -> Microsoft.FSharp.Collections.FSharpList<'a> -> \
                 Microsoft.FSharp.Collections.FSharpList<'b>"
            )
            .map(|t| t.render_fsharp(env())),
            Some("('a -> 'b) -> list<'a> -> list<'b>".to_string())
        );
        assert_eq!(
            parse_canonical(env(), "System.Int32 * System.Int32 -> System.Int32"),
            Some(Ty::fun(env(), Ty::tuple(env(), vec![int(), int()]), int()))
        );
        assert_eq!(
            parse_canonical(
                env(),
                "Microsoft.FSharp.Collections.FSharpList<System.Int32 -> System.String>"
            )
            .map(|t| t.render_fsharp(env())),
            Some("list<int -> string>".to_string())
        );
        assert_eq!(
            parse_canonical(env(), "(System.Int32 * System.String)[,]"),
            Some(Ty::array(
                env(),
                Ty::tuple(env(), vec![int(), Ty::named(env(), "System.String")]),
                2
            ))
        );
        assert_eq!(
            parse_canonical(env(), "Zoo.Outer/Inner"),
            Some(named("Zoo.Outer/Inner", vec![]))
        );
        // A name with no namespace, and an array of rank three.
        assert_eq!(
            parse_canonical(env(), "Point"),
            Some(named("Point", vec![]))
        );
        assert_eq!(
            parse_canonical(env(), "System.Int32[,,]"),
            Some(Ty::array(env(), int(), 3))
        );
        // The ranks, read from the types themselves.
        for (text, want) in [
            ("System.Int32[]", 1),
            ("System.Int32[,]", 2),
            ("System.Int32[,,]", 3),
        ] {
            let read = parse_canonical(env(), text).expect("reads back");
            match read.kind(env()) {
                borzoi_sema::TyKind::Array { elem, rank } => {
                    assert_eq!((*elem, *rank), (int(), want), "{text:?}");
                }
                _ => panic!("{text:?} is not an array"),
            }
        }
    }

    #[test]
    fn what_the_currency_cannot_say_is_declined() {
        for text in [
            "<srtp:T1> -> <srtp:T2> -> <srtp:T3>",
            "System.Double<<measure:m>>",
            "System.Int32&",
            "struct (System.Int32 * System.Int32)",
            "int list",
            // A quoted identifier compiles to a name with a space in it, which
            // the display fallback's spaces make unreadable.
            "Zoo.Odd Type",
            "System.Int32 *",
            "",
            // Missing operands, empty path segments and unmatched delimiters.
            "System.Int32 * ",
            "System.Int32 -> ",
            "Zoo.Box<System.Int32, >",
            "Zoo.Box<System.Int32",
            "Zoo.Box<System.Int32, System.String",
            "Zoo..Point",
            ".Point",
            "Point.",
            "System.Int32[,",
            "System.Int32]",
            "(System.Int32",
            "System.Int32)",
            "System.Int32(",
            "'",
        ] {
            assert_eq!(parse_canonical(env(), text), None, "{text:?}");
        }
    }

    #[test]
    fn parameters_compare_up_to_renaming() {
        assert_eq!(alpha_normalise("'b -> 'a -> 'b"), "'a -> 'b -> 'a");
        assert_eq!(alpha_normalise("'T list -> 'U"), "'a list -> 'b");
        // A name may start with an underscore and hold digits.
        assert_eq!(alpha_normalise("'_T -> '_U -> '_T"), "'a -> 'b -> 'a");
        assert_eq!(alpha_normalise("'t26 -> 'T1 -> 't26"), "'a -> 'b -> 'a");
        // A name may end in an apostrophe, which makes it another name.
        assert_eq!(alpha_normalise("'T' -> 'T"), "'a -> 'b");
        // An apostrophe inside a name or a quoted name is not a parameter,
        // whatever identifier character it follows.
        assert_eq!(alpha_normalise("x' -> ``a'b``"), "x' -> ``a'b``");
        assert_eq!(alpha_normalise("T_'X -> T1'Y -> 'U"), "T_'X -> T1'Y -> 'a");
        assert_eq!(alpha_normalise("``'T`` -> 'U"), "``'T`` -> 'a");
    }

    /// The twenty-seventh type parameter gets the name `'t26`. Check that
    /// both parsing and renaming keep it distinct from `'a`.
    #[test]
    fn the_twenty_seventh_parameter_has_its_own_name() {
        // Twenty-seven names in an order unlike the one they are numbered
        // in, then the first and the last again.
        let names: Vec<String> = (0..27).rev().map(|i| format!("'p{i}")).collect();
        let text = format!("{} -> {} -> {}", names.join(" -> "), names[0], names[26]);
        let mut want: Vec<String> = ('a'..='z').map(|c| format!("'{c}")).collect();
        want.push("'t26".to_string());
        let want = format!("{} -> 'a -> 't26", want.join(" -> "));
        assert_eq!(alpha_normalise(&text), want);
        let read = parse_canonical(env(), &text).expect("reads back");
        assert_eq!(read.render(env()), want);
    }

    #[test]
    fn the_withheld_paragraphs_say_why() {
        // The head and context hold every reason's phrase, so a reason read
        // from anywhere but the paragraph is read wrong.
        let before = "`member D`\n\nin `M drops units of measure group into curried arguments \
                      type parameters are its own`\n\n";
        for reason in TypesWithheld::ALL {
            assert_eq!(
                assembly_withheld(&format!("{before}{}", reason.paragraph())),
                Some(Withheld::of_reason(reason)),
                "{reason:?}"
            );
        }
        // A paragraph that starts with the marker but is none of the hover's
        // is a reason this module does not know, however close it reads.
        assert_eq!(
            assembly_withheld(&format!("{before}{TYPES_WITHHELD_MARKER}for a new reason.")),
            Some(Withheld::AssemblyOther)
        );
        let measures = TypesWithheld::Measures.paragraph();
        assert_eq!(
            assembly_withheld(&format!("{before}{measures} Or not.")),
            Some(Withheld::AssemblyOther)
        );
        // A later paragraph that repeats the marker does not move where
        // reading starts.
        assert_eq!(
            assembly_withheld(&format!(
                "{before}{measures}\n\n⚠ Obsolete: {TYPES_WITHHELD_MARKER}see the guide."
            )),
            Some(Withheld::Measures)
        );
        assert_eq!(assembly_withheld("`member D: int`\n\nin `M`"), None);
    }

    /// A later paragraph can't change the stated reason or make a visible
    /// signature count as missing.
    #[test]
    fn a_later_paragraph_does_not_change_the_reason() {
        let before = "`member D`\n\nin `M`\n\n";
        let groups = TypesWithheld::ArgGroups.paragraph();
        assert_eq!(
            assembly_withheld(&format!(
                "{before}{groups}\n\nfrom M v1.0.0.0\n\n\
                 ⚠ Obsolete: {TYPES_WITHHELD_MARKER}drops units of measure"
            )),
            Some(Withheld::ArgGroups)
        );
        assert_eq!(
            assembly_withheld(&format!(
                "`member D: int`\n\nin `M`\n\nfrom M v1.0.0.0\n\n\
                 ⚠ Obsolete: {TYPES_WITHHELD_MARKER}see the guide"
            )),
            None
        );
        // An Obsolete message is free text whose blank lines are kept, so it
        // can begin a paragraph with the marker itself.
        assert_eq!(
            assembly_withheld(&format!(
                "`member D: int`\n\nin `M`\n\nfrom M v1.0.0.0\n\n\
                 ⚠ Obsolete: see\n\n{}",
                TypesWithheld::Measures.paragraph()
            )),
            None
        );
    }

    /// Generate a type independently of its text to check the parser.
    #[derive(Debug, Clone)]
    enum Shape {
        Named(&'static str),
        Param(u32),
        App(&'static str, Vec<Shape>),
        Array(Box<Shape>, u32),
        Tuple(Vec<Shape>),
        Fun(Box<Shape>, Box<Shape>),
    }

    impl Shape {
        /// Build the type using `number` to assign type parameter indices.
        fn ty(&self, number: &mut impl FnMut(u32) -> u32) -> Ty {
            match self {
                Shape::Named(path) => Ty::named(env(), path),
                Shape::Param(i) => Ty::param(env(), number(*i)),
                Shape::App(path, args) => {
                    let args = args.iter().map(|arg| arg.ty(number)).collect();
                    named(path, args)
                }
                Shape::Array(elem, rank) => Ty::array(env(), elem.ty(number), *rank),
                Shape::Tuple(elems) => {
                    let elems = elems.iter().map(|elem| elem.ty(number)).collect();
                    Ty::tuple(env(), elems)
                }
                Shape::Fun(arg, ret) => {
                    let arg = arg.ty(number);
                    Ty::fun(env(), arg, ret.ty(number))
                }
            }
        }
    }

    fn arb_shape() -> impl Strategy<Value = Shape> {
        let leaf = prop_oneof![
            prop::sample::select(vec![
                "System.Int32",
                "System.String",
                "Zoo.Point",
                "Microsoft.FSharp.Core.Unit",
                "A.B/C",
                "Point",
                "Zoo.Étage",
            ])
            .prop_map(Shape::Named),
            // `'a` to `'d`, `'z`, and the first parameters past the alphabet,
            // which render with digits (`'t26`).
            prop::sample::select(vec![0u32, 1, 2, 3, 25, 26, 27]).prop_map(Shape::Param),
        ];
        leaf.prop_recursive(4, 24, 3, |inner| {
            prop_oneof![
                (
                    prop::sample::select(vec![
                        "Microsoft.FSharp.Collections.FSharpList",
                        "System.Collections.Generic.Dictionary",
                    ]),
                    prop::collection::vec(inner.clone(), 1..4)
                )
                    .prop_map(|(path, args)| Shape::App(path, args)),
                (inner.clone(), 1u32..4)
                    .prop_map(|(elem, rank)| Shape::Array(Box::new(elem), rank)),
                prop::collection::vec(inner.clone(), 2..4).prop_map(Shape::Tuple),
                (inner.clone(), inner)
                    .prop_map(|(arg, ret)| Shape::Fun(Box::new(arg), Box::new(ret))),
            ]
        })
    }

    proptest! {
        /// Rendering and parsing a type should recover its structure, up
        /// to renumbering the type parameters in order of appearance.
        /// Check that the F# display text also survives this round trip.
        #[test]
        fn a_rendered_type_reads_back(shape in arb_shape()) {
            let ty = shape.ty(&mut |i| i);
            let mut seen = Vec::new();
            let renumbered = shape.ty(&mut |i| {
                let at = seen.iter().position(|&s| s == i).unwrap_or_else(|| {
                    seen.push(i);
                    seen.len() - 1
                });
                u32::try_from(at).expect("few parameters")
            });
            let read = parse_canonical(env(), &ty.render(env()));
            prop_assert_eq!(read, Some(renumbered), "{:?} did not read back", ty.render(env()));
            prop_assert_eq!(renumbered.render(env()), alpha_normalise(&ty.render(env())));
            prop_assert_eq!(
                alpha_normalise(&renumbered.render_fsharp(env())),
                alpha_normalise(&ty.render_fsharp(env()))
            );
        }
    }
}
