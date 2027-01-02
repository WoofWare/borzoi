//! Choose a name that F# accepts where you plan to use it.
//!
//! For example, `Order.Total` can name a member of `Order`. A dot cannot
//! appear in the name of the type itself. Build the two identifiers
//! separately if you want a qualified name.
//!
//! ```
//! use borzoi_print::names::{EntityName, Ident, IdentError, LongIdent};
//! use borzoi_print::vec::Vec1;
//!
//! let order = Ident::new("Order").unwrap();
//! let total = Ident::new("Total").unwrap();
//! let path = LongIdent(Vec1::new(order, vec![total]));
//! assert_eq!(path.segments()[1].as_str(), "Total");
//!
//! let dotted = Ident::new("Order.Total").unwrap();
//! assert_eq!(EntityName::new(dotted.clone()), Err(dotted));
//! assert_eq!(Ident::new("_"), Err(IdentError::Wildcard));
//! ```

use crate::vec::{Vec1, Vec2};

/// F# keywords, reserved words and internal token names that need quoting.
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

/// Characters accepted in symbolic operators. The special case `:=` also uses a colon.
const OPERATOR_CHARS: &str = "!$%&*+-./<=>@^|~";

/// Operator spellings that include brackets or parentheses.
const IRREGULAR_OPERATORS: &[&str] = &[".[]", ".()", ".()<-"];

/// Returns true for names that could be mistaken for operators.
/// This also covers punctuation such as `->` and the start of a comment, `//`.
fn is_operator_spelling(text: &str) -> bool {
    text.chars()
        .all(|c| OPERATOR_CHARS.contains(c) || matches!(c, ':' | '?'))
        || IRREGULAR_OPERATORS.contains(&text)
        || is_range_step(text)
}

/// Whether `text` is `.. ..`, which F# takes with any number of spaces in it.
fn is_range_step(text: &str) -> bool {
    let between = text.strip_prefix("..").and_then(|t| t.strip_suffix(".."));
    between.is_some_and(|spaces| spaces.chars().all(|c| c == ' '))
}

/// A single identifier, such as a variable or a field name.
///
/// Pass the unquoted text to [`Ident::new`]. For example, `"type"` is valid.
/// The printer adds double backticks because `type` is an F# keyword.
///
/// Some positions have stricter rules. Use [`EntityName`] for a type or
/// module declaration and [`VarName`] for a variable in a pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ident(String);

/// Why [`Ident::new`] rejected a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentError {
    /// The text is empty.
    Empty,
    /// The text is `_`.
    Wildcard,
    /// The name contains a backtick, a tab or a line break.
    Unspellable(char),
    /// F# reserves names containing `@` for the compiler (FS1104).
    CompilerGenerated,
    /// The name looks like an operator, even if it isn't a valid one.
    OperatorLike,
}

impl Ident {
    /// Checks one identifier. To build a path like `A.B`, pass the two
    /// names separately to [`LongIdent`].
    ///
    /// # Errors
    ///
    /// Rejects the empty string, the wildcard `_`, and names containing
    /// backticks, tabs, line breaks or `@`. Also rejects names made entirely
    /// of operator characters and the special forms `.[]`, `.()`, `.()<-`
    /// and `.. ..`, however many spaces it has. Use [`Operator`] for symbolic operators.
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
        // In a binding, quoting an operator like ``+`` can produce
        // the same name as ( + ). Reserve those names for Operator.
        if is_operator_spelling(text) {
            return Err(IdentError::OperatorLike);
        }
        Ok(Ident(text.to_owned()))
    }

    /// The identifier's text, unquoted.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the identifier can be written without double backticks.
    pub(crate) fn is_plain(&self) -> bool {
        // F# warns about reserved words such as `params` and `virtual`
        // (FS0046). It reads names such as `__token_OEND` as internal
        // tokens. The round-trip tests in borzoi-cst check the list
        // against the F# compiler's keyword table and our own lexer.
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

/// Characters that the F# compiler rejects in an entity name (FS0883).
/// [`Ident`] already excludes backticks.
const ENTITY_NAME_REFUSED: &[char] = &['.', '+', '$', '&', '[', ']', '/', '\\', '*', '"'];

/// The name of a type, module, namespace segment, union case or exception.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityName(Ident);

impl EntityName {
    /// Returns the original identifier if the name contains a character
    /// F# disallows here, such as the dot in `A.B` (FS0883).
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

/// A module or namespace path. For `namespace A.B`, supply two [`EntityName`]s.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityPath(pub Vec1<EntityName>);

impl EntityPath {
    /// The segments, in order.
    pub fn segments(&self) -> &[EntityName] {
        self.0.as_slice()
    }
}

/// The name of a discriminated union case, such as `Some`.
///
/// A case name must start with a letter recognised by
/// [`leads_stably_uppercase`]. The two exceptions are `op_Nil` and
/// `op_ColonColon`, the names F# gives to `[]` and `::`.
///
/// Since F# 7, a type with `RequireQualifiedAccess` can declare lowercase
/// cases. This constructor rejects them because it can't resolve attributes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionCaseName(EntityName);

impl UnionCaseName {
    /// Returns the original identifier if it fails the checks for a case name.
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

    /// Returns the name of the property F# 9 generates to test for this
    /// case. For example, `Some` gives `IsSome`. The two list cases `[]` and
    /// `::` give `IsEmpty` and `IsCons`.
    pub fn tester(&self) -> String {
        match self.as_str() {
            "op_Nil" => "IsEmpty".to_owned(),
            "op_ColonColon" => "IsCons".to_owned(),
            name => format!("Is{name}"),
        }
    }
}

/// An exception name must be a valid [`EntityName`] that starts with a
/// letter recognised by [`leads_stably_uppercase`]. The special list case
/// names accepted by [`UnionCaseName`] don't apply to exceptions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExceptionName(EntityName);

impl ExceptionName {
    /// Returns the original identifier if it fails the checks for an exception name.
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

/// Checks the initial letter of a validated entity name.
fn leads_uppercase(name: &EntityName) -> bool {
    leads_stably_uppercase(name.as_str())
}

/// Returns `true` if the F# compiler and Borzoi can both treat the first
/// character as uppercase. The check accepts capitals from ASCII, Latin-1,
/// basic Greek and basic Cyrillic. It returns `false` for other scripts.
pub fn leads_stably_uppercase(text: &str) -> bool {
    // Rust and .NET can use different Unicode tables. For instance,
    // they can disagree on the category of U+0295 or U+A7CE.
    text.chars().next().is_some_and(|c| {
        matches!(c, 'A'..='Z' | 'À'..='Þ' | 'Α'..='Ω' | 'Ѐ'..='Я') && c.is_uppercase()
    }) && borzoi_cst::parser::ident_leads_uppercase(text)
}

/// A name that binds a variable in a pattern.
///
/// For example, `Some x` binds `x`. In the same position, `None` could
/// match a union case already in scope. Use [`VarName::new`] when you need
/// to rule out a constructor or active pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VarName(Ident);

impl VarName {
    /// Returns the identifier on failure. Use an ASCII initial other than
    /// an uppercase letter, or a lowercase letter from Latin-1, basic Greek
    /// or basic Cyrillic. Active pattern names such as `|Even|Odd|` are
    /// also rejected, even when quoted.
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

/// Could F# read this name as an active pattern, such as `|Even|Odd|`?
///
/// This checks only for an opening and closing `|` with text between them.
/// It can return `true` for a name that F# would reject.
pub fn is_active_pattern_spelling(text: &str) -> bool {
    text.len() >= 3 && text.starts_with('|') && text.ends_with('|')
}

/// A path such as `A.B.c`, with one [`Ident`] per component. Where F# also takes
/// `global.A.B.c`, the tree has an [`EntityRef`] or a [`ValueRef`] instead.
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

/// The name of a type, an attribute, a module or a namespace, where it is used and
/// not where it is declared. For example, `IDisposable` or `global.System.Int32`.
///
/// F# looks a [`Self::Plain`] name up in the namespaces and modules that are open
/// before it tries the root. Suppose that a file has `open Outer`, and that
/// `Outer` has a namespace `System`. Then `System.Int32` means
/// `Outer.System.Int32`. Use [`Self::Global`] for a full name that has to mean the
/// same thing whatever is open.
///
/// F# doesn't find a declaration of a `namespace global` in the same file from
/// `global` (FS0039).
///
/// ```
/// use borzoi_print::names::{EntityRef, Ident, LongIdent};
/// use borzoi_print::vec::Vec1;
///
/// let id = |name| Ident::new(name).unwrap();
/// let int32 = LongIdent(Vec1::new(id("System"), vec![id("Int32")]));
/// // `global.System.Int32`
/// let full = EntityRef::Global(int32);
/// // `int`
/// let short = EntityRef::single(id("int"));
/// assert_ne!(full, short);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EntityRef {
    /// `A.B`
    Plain(LongIdent),
    /// `global.A.B`, which F# looks up from the root.
    Global(LongIdent),
}

impl EntityRef {
    /// The plain name `ident`.
    pub fn single(ident: Ident) -> Self {
        EntityRef::Plain(LongIdent::single(ident))
    }

    /// The name without any `global.` before it.
    pub fn path(&self) -> &LongIdent {
        match self {
            EntityRef::Plain(path) | EntityRef::Global(path) => path,
        }
    }
}

impl From<LongIdent> for EntityRef {
    fn from(path: LongIdent) -> Self {
        EntityRef::Plain(path)
    }
}

/// A name in an expression or a pattern, such as `x`, `List.map`, `Some` or
/// `global.Shop.Size.Small`. In a pattern, a plain name can also bind a variable.
///
/// [`EntityRef`] says when to use [`Self::Global`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ValueRef {
    /// `x` or `A.B.c`
    Plain(LongIdent),
    /// `global.A.B.c`, which F# looks up from the root. There are at least two
    /// names after `global`. With only one, F# ignores the `global` in an
    /// expression, and refuses the name in a pattern (FS0039). To construct a type
    /// that is in no namespace, use `new`, whose type is an [`EntityRef`].
    Global(Vec2<Ident>),
}

impl ValueRef {
    /// The plain name `ident`. In a pattern this can bind a variable.
    pub fn single(ident: Ident) -> Self {
        ValueRef::Plain(LongIdent::single(ident))
    }

    /// The name's only segment, if it is plain and has one. A name that binds a
    /// variable has to be like that.
    pub fn as_single(&self) -> Option<&Ident> {
        match self {
            ValueRef::Plain(path) => match path.segments() {
                [only] => Some(only),
                _ => None,
            },
            ValueRef::Global(_) => None,
        }
    }
}

impl From<LongIdent> for ValueRef {
    fn from(path: LongIdent) -> Self {
        ValueRef::Plain(path)
    }
}

/// The name of a type parameter. Pass `"a"` to represent `'a`.
///
/// Use an ASCII letter followed by ASCII letters, digits or underscores.
/// The name can't be a keyword. An apostrophe could turn `'a` into
/// the character literal `'a'`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TyparName(String);

/// Why [`TyparName::new`] rejected a type parameter name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TyparNameError {
    /// The text is not `[A-Za-z][A-Za-z0-9_]*`.
    NotPlain,
    /// The text is a keyword or reserved word.
    Keyword,
}

impl TyparName {
    /// Checks a type parameter name without its leading apostrophe.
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

/// A symbolic operator name such as `+`, `>>=` or `~-`.
///
/// For example, F# uses `-` for subtraction and `~-` for negation.
/// To generate `-x`, use [`PrefixOperator::Minus`]. To refer to the
/// negation function as a value, use `Operator::new("~-")`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Operator(String);

/// Why [`Operator::new`] rejected an operator name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorError {
    /// The text is empty.
    Empty,
    /// The operator contains this unsupported character.
    NotOperatorChar(char),
    /// The text is a symbol F# reserves (`|`, `->`, `..`, …) or would lex as
    /// something else (a comment, a quotation bracket).
    Reserved,
    /// The text starts with `~` but is not a prefix operator name F# accepts.
    InvalidPrefix,
}

/// Punctuation that F# reserves even though it looks like an operator.
const RESERVED_SYMBOLS: &[&str] = &[".", "..", "|", "&", "->", "<-", "~"];

/// Prefix names for operators that can also appear between two operands.
/// F# also accepts `~?+` and `~?-`, but [`Operator`] excludes `?`.
const TILDE_OPERATORS: &[&str] = &["~+", "~-", "~+.", "~-.", "~%", "~%%", "~&", "~&&"];

/// Substrings that lex as something other than part of an operator.
const RESERVED_SUBSTRINGS: &[&str] = &["//", "<@", "@>"];

impl Operator {
    /// Checks the name without the surrounding parentheses. For example,
    /// pass `"+"` to represent `( + )`.
    ///
    /// # Errors
    ///
    /// Returns an [`OperatorError`] for an empty name, an unsupported
    /// character, reserved punctuation or an invalid prefix operator name.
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
            // Only the operator `$` itself may contain a dollar sign.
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

/// An operator you can place between two operands, as in `a + b`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InfixOperator(Operator);

impl InfixOperator {
    /// Returns `None` if [`Operator::is_infix`] is false.
    pub fn new(op: Operator) -> Option<Self> {
        op.is_infix().then_some(InfixOperator(op))
    }

    /// The operator.
    pub fn operator(&self) -> &Operator {
        &self.0
    }
}

/// An operator written before its operand, as in `-x`, `!x` or `~~~x`.
/// Use this with [`crate::tree::Expr::Prefix`].
///
/// The spelling in source can differ from the function name. For example,
/// `-x` calls `(~-) x`. Writing `~-x` gives compiler error FS1208.
///
/// ```
/// use borzoi_print::names::{PrefixOperator, PrefixOperatorError};
///
/// let minus = PrefixOperator::new("-").unwrap();
/// assert_eq!(minus.as_str(), "-");
/// assert_eq!(minus.applies().as_str(), "~-");
/// assert_eq!(PrefixOperator::new("~-"), Err(PrefixOperatorError::NotPrefix));
/// ```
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
    /// `%x` applies `~%`. In a quotation it splices a typed expression.
    Percent,
    /// `%%x` applies `~%%`. In a quotation it splices an untyped expression.
    PercentPercent,
    /// A prefix-only operator such as `!` that uses its own name.
    PrefixOnly(PrefixOnlyOperator),
}

/// A prefix operator whose name is also its spelling before an operand.
///
/// For example, `!x` calls `(!) x`. The name can start with `!` unless
/// it starts with `!=`. A sequence of two or more tildes also works.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrefixOnlyOperator(Operator);

impl PrefixOnlyOperator {
    /// Returns the original operator if it can't be used as a prefix
    /// under its own name.
    pub fn new(op: Operator) -> Result<Self, Operator> {
        let text = op.as_str();
        let bang = text.starts_with('!') && !text.starts_with("!=");
        let tildes = text.chars().all(|c| c == '~');
        if !(bang || tildes) {
            return Err(op);
        }
        debug_assert!(text.len() >= 2 || bang, "a single `~` is reserved");
        Ok(PrefixOnlyOperator(op))
    }

    /// The operator.
    pub fn operator(&self) -> &Operator {
        &self.0
    }
}

/// Why [`PrefixOperator::new`] rejected a prefix spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixOperatorError {
    /// F# accepts `?+` and `?-`, but their names `~?+` and `~?-` contain
    /// `?`, which [`Operator`] doesn't support (#1562).
    Unnamed,
    /// Before an operand, `&` and `&&` take its address.
    AddressOf,
    /// [`Operator::new`] rejected this text. For example, F# accepts some
    /// prefix names starting with `!` that contain `?`, which the tree
    /// can't represent (#1562).
    NotAnOperator(OperatorError),
    /// The name is valid but can't appear before an operand (FS1208).
    /// For example, write `-x` to call `~-`.
    NotPrefix,
}

impl PrefixOperator {
    /// Checks the text as it appears before the operand. For `-x` pass `"-"`.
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

    /// Returns the source spelling, such as `-` in `-x`.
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

    /// Returns the name of the function that F# calls. For example,
    /// `-x` calls `~-` and `!x` calls `!`.
    pub fn applies(&self) -> Operator {
        let renamed = |name: &str| {
            Operator::new(name).expect("the prefix spelling must map to a valid operator name")
        };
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

    /// Check every short prefix spelling. F# adds `~` to six function names
    /// and uses the spelling itself for all the others.
    #[test]
    fn prefix_operators_preserve_their_spelling_and_resolve_to_the_expected_name() {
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
