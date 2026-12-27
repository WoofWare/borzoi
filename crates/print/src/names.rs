//! Names, each a type whose every value the printer can spell.
//!
//! The rules here are what makes the printer total: a name that cannot be
//! written down is refused when it is made, not when it is printed.

use crate::vec::Vec1;

/// Words that are a keyword, or that F# reserves, so an identifier spelled with
/// one must be quoted (``` ``type`` ```). The reserved words (`params`,
/// `virtual`, …) lex as identifiers with warning FS0046, so they are quoted too.
///
/// FCS's keyword table also spells some of its internal tokens as words
/// (`__token_OEND`), which lex as those tokens. `borzoi-cst`'s tests hold this
/// list to that table, read from the pinned compiler source, and to our own
/// lexer's keywords, by printing each in every position a name takes.
pub(crate) const QUOTED_WORDS: &[&str] = &[
    "__LINE__",
    "__SOURCE_DIRECTORY__",
    "__SOURCE_FILE__",
    "__token_OBLOCKSEP",
    "__token_ODECLEND",
    "__token_ODO",
    "__token_OELSE",
    "__token_OEND",
    "__token_OLET",
    "__token_OTHEN",
    "__token_OWITH",
    "__token_constraint",
    "abstract",
    "and",
    "as",
    "asr",
    "assert",
    "base",
    "begin",
    "break",
    "checked",
    "class",
    "component",
    "const",
    "constraint",
    "continue",
    "default",
    "delegate",
    "do",
    "done",
    "downcast",
    "downto",
    "elif",
    "else",
    "end",
    "exception",
    "extern",
    "false",
    "finally",
    "fixed",
    "for",
    "fori",
    "fun",
    "function",
    "global",
    "if",
    "in",
    "include",
    "inherit",
    "inline",
    "interface",
    "internal",
    "land",
    "lazy",
    "let",
    "lor",
    "lsl",
    "lsr",
    "lxor",
    "match",
    "member",
    "mixin",
    "mod",
    "module",
    "mutable",
    "namespace",
    "new",
    "null",
    "of",
    "open",
    "or",
    "override",
    "parallel",
    "params",
    "private",
    "process",
    "protected",
    "public",
    "pure",
    "rec",
    "return",
    "sealed",
    "sig",
    "static",
    "struct",
    "tailcall",
    "then",
    "to",
    "trait",
    "true",
    "try",
    "type",
    "upcast",
    "use",
    "val",
    "virtual",
    "void",
    "when",
    "while",
    "with",
    "yield",
];

/// The characters an operator name is built from, `:` aside (only `:=` uses it).
const OPERATOR_CHARS: &str = "!$%&*+-./<=>@^|~";

/// The operators F# spells with a character that is in no other operator.
const IRREGULAR_OPERATORS: &[&str] = &[".[]", ".()", ".()<-", ".. .."];

/// Whether `text` is made only of the characters of operators, or is one of
/// [`IRREGULAR_OPERATORS`]. Every operator F#'s parser takes is, `?` and `.[]`
/// among them, though [`Operator`] names neither. So is some text that is no
/// operator (`//`, `->`, `??`): telling it apart takes F#'s own lexer rules.
fn is_operator_spelling(text: &str) -> bool {
    text.chars()
        .all(|c| OPERATOR_CHARS.contains(c) || matches!(c, ':' | '?'))
        || IRREGULAR_OPERATORS.contains(&text)
}

/// An identifier: a value, type, module, field or case name.
///
/// Any text F# can spell between double backticks, except:
///
/// * empty text, and `_`, which is a wildcard rather than a name;
/// * a backtick, tab or line break, which double backticks cannot hold;
/// * an `@`, which F# reserves for the names it generates (warning FS1104);
/// * text made only of operator characters (`+`, `>>=`, `?`), and `.[]`, `.()`,
///   `.()<-` and `.. ..`: F# spells operators so, and a reader could not tell
///   ``` ``+`` ``` from `( + )` where both bind a pattern. Text that only looks
///   like an operator (`//`, `??`) is refused with them. Name an operator with
///   [`Operator`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ident(String);

/// Why text is not an [`Ident`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentError {
    /// The text is empty.
    Empty,
    /// The text is `_`.
    Wildcard,
    /// The text holds a character double backticks cannot.
    Unspellable(char),
    /// The text holds an `@`, which marks a compiler-generated name.
    CompilerGenerated,
    /// The text is spelled as an operator is.
    OperatorLike,
}

impl Ident {
    /// `text` as an identifier.
    pub fn new(text: &str) -> Result<Self, IdentError> {
        if text.is_empty() {
            return Err(IdentError::Empty);
        }
        if text == "_" {
            return Err(IdentError::Wildcard);
        }
        if let Some(c) = text.chars().find(|c| matches!(c, '`' | '\t' | '\n' | '\r')) {
            return Err(IdentError::Unspellable(c));
        }
        if text.contains('@') {
            return Err(IdentError::CompilerGenerated);
        }
        if is_operator_spelling(text) {
            return Err(IdentError::OperatorLike);
        }
        Ok(Ident(text.to_owned()))
    }

    /// The identifier that `token`, one token of F# source, is: text in double
    /// backticks, or a word that is no keyword. `None` of any other token, so
    /// of an operator's, and of `global`, `base`, `mod` or `new`, which where
    /// they stand bare are not the names ``` ``global`` ```, … that
    /// [`Ident::new`] takes their text for. Words that F#
    /// reserves (`params`), or did once (`land`), are names to it, and are
    /// refused bare with the keywords, as the printer quotes them.
    pub fn of_token(token: &str) -> Option<Self> {
        let quoted = token.strip_prefix("``").and_then(|t| t.strip_suffix("``"));
        if let Some(text) = quoted {
            return Ident::new(text).ok();
        }
        let is_word = token.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && token
                .chars()
                .all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '_' | '\''));
        if !is_word || QUOTED_WORDS.contains(&token) {
            return None;
        }
        Ident::new(token).ok()
    }

    /// The identifier's text, unquoted.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the identifier can be written without double backticks.
    pub(crate) fn is_plain(&self) -> bool {
        is_plain_word(&self.0) && !QUOTED_WORDS.contains(&self.0.as_str())
    }
}

/// `[A-Za-z_][A-Za-z0-9_']*`, the ASCII shape of an identifier token.
fn is_plain_word(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
}

/// The characters F#'s checker refuses in the name of a type, module,
/// namespace, union case or exception (FCS's
/// `IllegalCharactersInTypeAndNamespaceNames`, FS0883). A backtick is one too,
/// but no [`Ident`] holds one.
const ENTITY_NAME_REFUSED: &[char] = &['.', '+', '$', '&', '[', ']', '/', '\\', '*', '"'];

/// The name of a type, nested module, union case or exception: an [`Ident`]
/// without the characters F#'s checker refuses there (FS0883).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityName(Ident);

impl EntityName {
    /// `ident` as an entity's name, or `ident` back if it holds a character
    /// F# refuses there.
    pub fn new(ident: Ident) -> Result<Self, Ident> {
        if ident.as_str().contains(ENTITY_NAME_REFUSED) {
            Err(ident)
        } else {
            Ok(EntityName(ident))
        }
    }

    pub fn ident(&self) -> &Ident {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A dotted path of entity names, `A.B`: what a file's `module` or
/// `namespace` declares.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityPath(pub Vec1<EntityName>);

impl EntityPath {
    /// The segments, in order.
    pub fn segments(&self) -> &[EntityName] {
        self.0.as_slice()
    }
}

/// The name of a union case: an [`EntityName`] that F# reads as starting with
/// an upper-case letter, by `borzoi-cst`'s mirror of FCS's rule
/// ([`borzoi_cst::parser::ident_leads_uppercase`]), or one of the names FCS
/// gives `[]` and `::` (FS0053). F# 7 also admits a lower-case case in a type
/// with the `RequireQualifiedAccess` attribute, which takes resolving the
/// attribute's name to see, so the name refuses it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionCaseName(EntityName);

impl UnionCaseName {
    /// `ident` as a union case's name, or `ident` back if F# refuses it as
    /// one.
    pub fn new(ident: Ident) -> Result<Self, Ident> {
        let name = EntityName::new(ident)?;
        if leads_uppercase(&name) || matches!(name.as_str(), "op_Nil" | "op_ColonColon") {
            Ok(UnionCaseName(name))
        } else {
            Err(name.0)
        }
    }

    pub fn ident(&self) -> &Ident {
        self.0.ident()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The name of the property F# 9 generates to test for the case:
    /// `IsA` for `A`, and `IsEmpty` and `IsCons` for `[]` and `::`.
    pub fn tester(&self) -> String {
        match self.as_str() {
            "op_Nil" => "IsEmpty".to_owned(),
            "op_ColonColon" => "IsCons".to_owned(),
            name => format!("Is{name}"),
        }
    }
}

/// The name of an exception: an [`EntityName`] that F# reads as starting with
/// an upper-case letter (FS0053), with no exception for `[]` and `::`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExceptionName(EntityName);

impl ExceptionName {
    /// `ident` as an exception's name, or `ident` back if F# refuses it as
    /// one.
    pub fn new(ident: Ident) -> Result<Self, Ident> {
        let name = EntityName::new(ident)?;
        if leads_uppercase(&name) {
            Ok(ExceptionName(name))
        } else {
            Err(name.0)
        }
    }

    pub fn ident(&self) -> &Ident {
        self.0.ident()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Whether F# reads `name` as starting with an upper-case letter, by FCS's
/// rule, which asks the .NET runtime's Unicode tables. Rust's are a different
/// version, and Unicode moves letters between categories (U+0295 is a
/// letter of another case to FCS, U+A7CE no letter at all), so only a
/// capital whose case every version agrees on is admitted: ASCII's,
/// Latin-1's, and basic Greek's and Cyrillic's.
fn leads_uppercase(name: &EntityName) -> bool {
    leads_stably_uppercase(name.as_str())
}

/// Whether `text` starts with a capital whose case every Unicode version
/// agrees on: an ASCII, Latin-1, basic Greek or basic Cyrillic one, which
/// FCS and `borzoi-cst`'s parser both read as upper case.
pub fn leads_stably_uppercase(text: &str) -> bool {
    text.chars().next().is_some_and(|c| {
        matches!(c, 'A'..='Z' | 'À'..='Þ' | 'Α'..='Ω' | 'Ѐ'..='Я') && c.is_uppercase()
    }) && borzoi_cst::parser::ident_leads_uppercase(text)
}

/// A name F# reads as a variable where a pattern may also name a constructor:
/// an [`Ident`] that does not start with an upper-case letter. FCS reads an
/// upper-case name there as a constructor's, or as a variable only if none
/// resolves. Its rule asks the .NET runtime's Unicode tables, whose version
/// differs from Rust's, so only a first character every version agrees is
/// not upper case is admitted: an ASCII character other than a capital, or a
/// lower-case letter of Latin-1, basic Greek or basic Cyrillic. A name spelled
/// as an active pattern's is refused too ([`is_active_pattern_spelling`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VarName(Ident);

impl VarName {
    /// `ident` as a variable's name, or `ident` back if F# could read it as a
    /// constructor's.
    pub fn new(ident: Ident) -> Result<Self, Ident> {
        let stable = ident.as_str().chars().next().is_some_and(|c| {
            (c.is_ascii() && !c.is_ascii_uppercase())
                || (matches!(c, 'ß'..='ÿ' | 'α'..='ω' | 'а'..='џ') && c.is_lowercase())
        });
        if stable
            && !is_active_pattern_spelling(ident.as_str())
            && !borzoi_cst::parser::ident_leads_uppercase(ident.as_str())
        {
            Ok(VarName(ident))
        } else {
            Err(ident)
        }
    }

    pub fn ident(&self) -> &Ident {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Whether FCS may read `text` as an active pattern's name, quoted or not, as
/// it reads `|A|B|`: a superset of its `IsActivePatternName`, any text of
/// three characters or more between `|`s, so a pattern bound to such a name
/// matches by an active pattern rather than binding (FS1209).
pub fn is_active_pattern_spelling(text: &str) -> bool {
    text.len() >= 3 && text.starts_with('|') && text.ends_with('|')
}

/// A dotted path of identifiers, `A.B.c`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LongIdent(pub Vec1<Ident>);

impl LongIdent {
    /// The single-segment path `ident`.
    pub fn single(ident: Ident) -> Self {
        LongIdent(Vec1::new(ident, Vec::new()))
    }

    /// The segments, in order.
    pub fn segments(&self) -> &[Ident] {
        self.0.as_slice()
    }
}

/// A type variable's name: `a` in `'a`.
///
/// Type variables have no quoted form, so the name is an ASCII letter followed
/// by ASCII letters, digits and underscores, and is not a keyword. A `'` is
/// refused because `'a'` would lex as a character literal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TyparName(String);

/// Why text is not a [`TyparName`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TyparNameError {
    /// The text is not `[A-Za-z][A-Za-z0-9_]*`.
    NotPlain,
    /// The text is a keyword or reserved word.
    Keyword,
}

impl TyparName {
    /// `text` as a type variable's name.
    pub fn new(text: &str) -> Result<Self, TyparNameError> {
        let mut chars = text.chars();
        let plain = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain {
            return Err(TyparNameError::NotPlain);
        }
        if QUOTED_WORDS.contains(&text) {
            return Err(TyparNameError::Keyword);
        }
        Ok(TyparName(text.to_owned()))
    }

    /// The name, without its leading `'`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A symbolic operator's name: `+`, `>>=`, `~-`.
///
/// An infix operator (see [`Operator::is_infix`]) can sit between two operands.
/// A name starting with `~`, or with `!` but not `!=`, is a prefix operator's; F# names the prefix forms of `-`, `+`, `-.` and `+.` `~-`, `~+`,
/// `~-.` and `~+.`, so `(~-) x` negates and `(-) x` subtracts from `x`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Operator(String);

/// Why text is not an [`Operator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorError {
    /// The text is empty.
    Empty,
    /// The text holds a character no operator name holds.
    NotOperatorChar(char),
    /// The text is a symbol F# reserves (`|`, `->`, `..`, …) or would lex as
    /// something else (a comment, a quotation bracket).
    Reserved,
    /// The text starts with `~` but is not a prefix operator name F# accepts.
    InvalidPrefix,
}

/// Symbols spelled with operator characters that are punctuation, not operators.
const RESERVED_SYMBOLS: &[&str] = &[".", "..", "|", "&", "->", "<-", "~"];

/// The `~` names F# accepts besides runs of `~`: the prefix forms of the
/// operators that are also infix (FCS's `IsValidPrefixOperatorDefinitionName`,
/// less the `~?+`/`~?-` this type's `?`-free alphabet cannot spell).
const TILDE_OPERATORS: &[&str] = &["~+", "~-", "~+.", "~-.", "~%", "~%%", "~&", "~&&"];

/// Substrings that lex as something other than part of an operator.
const RESERVED_SUBSTRINGS: &[&str] = &["//", "<@", "@>"];

impl Operator {
    /// `text` as an operator name.
    pub fn new(text: &str) -> Result<Self, OperatorError> {
        if text.is_empty() {
            return Err(OperatorError::Empty);
        }
        if text != ":=" {
            if let Some(c) = text.chars().find(|c| !OPERATOR_CHARS.contains(*c)) {
                return Err(OperatorError::NotOperatorChar(c));
            }
            if text.starts_with('.')
                || RESERVED_SYMBOLS.contains(&text)
                || RESERVED_SUBSTRINGS.iter().any(|s| text.contains(s))
            {
                return Err(OperatorError::Reserved);
            }
            // FCS reserves `$` in operator names; `$` alone is the one operator.
            if text.contains('$') && text != "$" {
                return Err(OperatorError::Reserved);
            }
            if text.starts_with('~')
                && !text.chars().all(|c| c == '~')
                && !TILDE_OPERATORS.contains(&text)
            {
                return Err(OperatorError::InvalidPrefix);
            }
        }
        Ok(Operator(text.to_owned()))
    }

    /// The operator's spelling.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the operator can be applied infix, `a op b`.
    pub fn is_infix(&self) -> bool {
        !(self.0.starts_with('~') || self.0.starts_with('!') && !self.0.starts_with("!="))
    }
}

/// An operator that can be applied infix: an [`Operator`] for which
/// [`Operator::is_infix`] holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InfixOperator(Operator);

impl InfixOperator {
    /// `op`, or `None` if it is a prefix operator.
    pub fn new(op: Operator) -> Option<Self> {
        op.is_infix().then_some(InfixOperator(op))
    }

    /// The operator.
    pub fn operator(&self) -> &Operator {
        &self.0
    }
}

/// An operator written before its operand: `-x`, `!x`, `~~~x`
/// ([`crate::tree::Expr::Prefix`]).
///
/// These are the operators F# accepts before an operand (FCS's
/// `IsValidPrefixOperatorUse` and its grammar's `mkSynPrefix`), less the ones
/// the tree has no name for. F# refuses any other operator there (FS1208),
/// the prefix names among them: `~-x` is an error, and `(~-) x` is how that
/// name is applied as a function value. So this is not an [`Operator`]: the
/// operator a prefix application applies is [`PrefixOperator::applies`],
/// which for the first six is not the operator as it is written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PrefixOperator {
    /// `-x`, which applies `~-`.
    Minus,
    /// `+x`, which applies `~+`.
    Plus,
    /// `-.x`, which applies `~-.`.
    MinusDot,
    /// `+.x`, which applies `~+.`.
    PlusDot,
    /// `%x`, which applies `~%`; in a quotation, a splice.
    Percent,
    /// `%%x`, which applies `~%%`; in a quotation, an untyped splice.
    PercentPercent,
    /// An operator that is only ever prefix, applied by its own name.
    PrefixOnly(PrefixOnlyOperator),
}

/// An operator that is only ever prefix: one whose name is led by `!` and not
/// by `!=` (which lexes as an infix comparison), or is a run of two or more
/// `~` (`~` alone is reserved). It is applied by its own name: `!x` applies
/// `!`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrefixOnlyOperator(Operator);

impl PrefixOnlyOperator {
    /// `op`, or `op` back if it is not only ever prefix.
    pub fn new(op: Operator) -> Result<Self, Operator> {
        let text = op.as_str();
        let bang = text.starts_with('!') && !text.starts_with("!=");
        let tildes = text.chars().all(|c| c == '~');
        if !(bang || tildes) {
            return Err(op);
        }
        debug_assert!(text.len() >= 2 || bang, "`~` alone is no operator");
        Ok(PrefixOnlyOperator(op))
    }

    /// The operator.
    pub fn operator(&self) -> &Operator {
        &self.0
    }
}

/// Why text is not a [`PrefixOperator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixOperatorError {
    /// `?+` or `?-`, which F# accepts before an operand: they apply `~?+` and
    /// `~?-`, and no [`Operator`] holds a `?` (#1562).
    Unnamed,
    /// `&` or `&&`, which before an operand take its address: not an
    /// application of an operator.
    AddressOf,
    /// The text is no [`Operator`]. A name led by `!` that holds a `?` is
    /// one F# accepts before an operand, and the tree has no name for (#1562).
    NotAnOperator(OperatorError),
    /// An operator F# refuses before an operand (FS1208): an infix one other
    /// than the six F# renames there, or the name such an operator applies
    /// there (`~-`).
    NotPrefix,
}

impl PrefixOperator {
    /// `text`, as it is written before an operand, as a prefix operator.
    pub fn new(text: &str) -> Result<Self, PrefixOperatorError> {
        Ok(match text {
            "-" => PrefixOperator::Minus,
            "+" => PrefixOperator::Plus,
            "-." => PrefixOperator::MinusDot,
            "+." => PrefixOperator::PlusDot,
            "%" => PrefixOperator::Percent,
            "%%" => PrefixOperator::PercentPercent,
            "?+" | "?-" => return Err(PrefixOperatorError::Unnamed),
            "&" | "&&" => return Err(PrefixOperatorError::AddressOf),
            _ => {
                let op = Operator::new(text).map_err(PrefixOperatorError::NotAnOperator)?;
                PrefixOperator::PrefixOnly(
                    PrefixOnlyOperator::new(op).map_err(|_| PrefixOperatorError::NotPrefix)?,
                )
            }
        })
    }

    /// The operator as it is written before an operand: `-`.
    pub fn as_str(&self) -> &str {
        match self {
            PrefixOperator::Minus => "-",
            PrefixOperator::Plus => "+",
            PrefixOperator::MinusDot => "-.",
            PrefixOperator::PlusDot => "+.",
            PrefixOperator::Percent => "%",
            PrefixOperator::PercentPercent => "%%",
            PrefixOperator::PrefixOnly(op) => op.operator().as_str(),
        }
    }

    /// The operator its application applies: `~-` for `-`, and a
    /// [`PrefixOnlyOperator`] itself.
    pub fn applies(&self) -> Operator {
        let renamed = |name: &str| Operator::new(name).expect("a prefix operator's name");
        match self {
            PrefixOperator::Minus => renamed("~-"),
            PrefixOperator::Plus => renamed("~+"),
            PrefixOperator::MinusDot => renamed("~-."),
            PrefixOperator::PlusDot => renamed("~+."),
            PrefixOperator::Percent => renamed("~%"),
            PrefixOperator::PercentPercent => renamed("~%%"),
            PrefixOperator::PrefixOnly(op) => op.operator().clone(),
        }
    }
}

/// The name a binding gives a value: an identifier or an operator.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ValueName {
    /// `let x = …`
    Ident(Ident),
    /// `let ( +++ ) = …`
    Operator(Operator),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text of at most three characters drawn from F#'s operator
    /// characters (FCS's `op_char` and `ignored_op_char`).
    fn short_operator_texts() -> Vec<String> {
        const CHARS: &str = "!$%&*+-./<=>?@^|~:";
        let mut texts = vec![String::new()];
        let mut last = vec![String::new()];
        for _ in 0..3 {
            last = last
                .iter()
                .flat_map(|t| CHARS.chars().map(move |c| format!("{t}{c}")))
                .collect();
            texts.extend(last.iter().cloned());
        }
        texts
    }

    /// A prefix operator is written as the text it was made from, and is
    /// exactly one of the table's rows: one of the six F# renames before an
    /// operand, applying its `~` name, or an operator name led by `!` and
    /// not `!=`, or a run of `~`, applying itself.
    #[test]
    fn a_prefix_operator_is_a_row_of_the_table_and_spelled_as_made() {
        const RENAMED: &[&str] = &["-", "+", "-.", "+.", "%", "%%"];
        let mut made = 0;
        for text in short_operator_texts() {
            let Ok(op) = PrefixOperator::new(&text) else {
                continue;
            };
            made += 1;
            assert_eq!(op.as_str(), text);
            let applies = op.applies();
            if RENAMED.contains(&text.as_str()) {
                assert_eq!(applies.as_str(), format!("~{text}"));
            } else {
                assert_eq!(applies.as_str(), text);
                assert_eq!(Operator::new(&text).as_ref(), Ok(&applies));
                assert!(
                    text.starts_with('!') && !text.starts_with("!=")
                        || text.len() >= 2 && text.chars().all(|c| c == '~'),
                    "{text:?}"
                );
            }
            assert!(!applies.is_infix(), "{text:?} applies an infix operator");
        }
        assert!(made > RENAMED.len());
        for text in ["?+", "?-"] {
            assert_eq!(PrefixOperator::new(text), Err(PrefixOperatorError::Unnamed));
        }
        for text in ["&", "&&"] {
            assert_eq!(
                PrefixOperator::new(text),
                Err(PrefixOperatorError::AddressOf)
            );
        }
        for text in ["~-", "~&", "!=", "!==", "~", "*", "-+"] {
            assert!(PrefixOperator::new(text).is_err(), "{text:?}");
        }
    }
}
