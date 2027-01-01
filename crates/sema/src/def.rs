//! The definition model: a name introduced by F# source, and what sort of
//! binder it is.

use crate::FcsRange as _;
use std::borrow::Cow;

use borzoi_assembly::op_name::{compile_op_name, is_operator_spelling, prefix_op_name};
use borzoi_cst::syntax::SyntaxToken;
use borzoi_cst::syntax::TextRange;

use crate::AssemblyEnv;
use crate::names::{Name, NameTable};

/// A name introduced by a source declaration or pattern. Use [`Self::spelling`]
/// with the original assembly environment to display the name exactly as
/// written, including backticks or operator symbols.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Def {
    /// The logical name: [`id_text`] of the spelling.
    name: Name,
    /// How the source spelled [`Self::name`].
    spelling: Spelling,
    /// Byte range of the defining name.
    pub range: TextRange,
    /// What this declaration introduces.
    pub kind: DefKind,
    /// Whether a pattern name could refer to an existing constructor or
    /// literal. For example, `None` in a match pattern usually refers to a
    /// union case, but `X` in `let f X = X` can introduce a parameter. Name
    /// resolution checks these provisional definitions.
    pub provisional: bool,
}

/// How a [`Def`]'s source spelled its logical name.
///
/// Almost every definition is spelled as its logical name or as that name in
/// double backticks, so neither of those costs a string. The rest keep their
/// spelling: an operator binder (`+`, whose name is `op_Addition`) and an
/// active-pattern recognizer (`(|Even|Odd|)`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Spelling {
    /// The logical name's text.
    AsName,
    /// The logical name's text in double backticks.
    Quoted,
    /// Anything else, as written.
    Verbatim(Box<str>),
}

impl Spelling {
    /// How `spelling` writes `logical`, its [`ident_name`].
    fn of(spelling: &str, logical: &str) -> Self {
        if spelling == logical {
            Spelling::AsName
        } else if spelling.len() == logical.len() + 4
            && spelling.starts_with("``")
            && spelling.ends_with("``")
            && &spelling[2..spelling.len() - 2] == logical
        {
            Spelling::Quoted
        } else {
            Spelling::Verbatim(spelling.into())
        }
    }
}

/// What kind of name a definition introduces. For editor highlighting, see
/// [`Self::semantic_class`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefKind {
    /// A `let` binding. The function form `let f x = …` sets `is_function`. A
    /// plain binding such as `let x = …` leaves it clear.
    Value { is_function: bool },
    /// A parameter of a lambda or named function.
    Parameter,
    /// A name bound by a pattern such as `n` in `match value with Some n -> …`.
    PatternLocal,
    /// A name declared by `type`. This is distinct from a value with the same
    /// name.
    Type,
    /// A union case, such as `B` in `type T = A | B of int`. It can appear in a
    /// constructor expression (`B 3`) or a pattern (`B n`).
    UnionCase,
    /// An exception constructor or its abbreviation. For example, `E` in
    /// `exception E of string` can be used in `raise (E msg)` and in a handler
    /// pattern.
    ExceptionCase,
    /// The function that recognises an active pattern. For `let (|Even|Odd|) …`
    /// the range covers `|Even|Odd|`. Uses of `Even` and `Odd` both point to
    /// this definition.
    ActivePattern,
    /// The individual case name at its declaration, for example `Even` in
    /// `(|Even|Odd|)`. Uses point to [`Self::ActivePattern`]. The trailing `_`
    /// in a partial active pattern isn't a case.
    ActivePatternCase,
    /// An enum case such as `Color.Red`. F# requires the type qualifier.
    EnumCase,
    /// A static member declared on a type or in a same-file augmentation. A
    /// qualified use like `Color.Red` can resolve to this definition even when
    /// the declaration token itself has no recorded resolution.
    Member,
    /// A field of a record, such as `N` in `type R = { N: int }`.
    RecordField,
    /// A type parameter scoped to the definition that declares it. Its range
    /// includes the initial `'` or `^` in `'T` or `^T`.
    TypeParam,
}

/// A classification for semantic highlighting. For example, an editor can give
/// function names and parameter names different colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticClass {
    /// A function binding with parameters, as in `let f x = …`.
    Function,
    /// A value binding written without parameters. For example, `let g = fun x
    /// -> x` counts as a value even though its type is a function.
    Value,
    /// A parameter of a named function or lambda.
    Parameter,
    /// A pattern binding, such as `n` in `Some n` in a match arm.
    PatternLocal,
    /// A type name, including a record, union, enum, class or abbreviation.
    Type,
    /// A union case in a constructor expression or pattern.
    UnionCase,
    /// An exception constructor, such as `E` in `exception E of string`.
    ExceptionCase,
    /// An active pattern recogniser or an individual case in its name.
    ActivePattern,
    /// An enum case, such as `Red` in `Color.Red`.
    EnumCase,
    /// A static member defined in this file. The resolver doesn't distinguish
    /// methods and properties here.
    Member,
    /// A type parameter, such as `'T` or `^T`.
    TypeParameter,
    /// An F# module from a referenced assembly.
    Module,
    /// A method from a referenced assembly.
    Method,
    /// A property or field from a referenced assembly, or a field of a record in
    /// this project. They all use the same highlighting category.
    Property,
    /// An event from a referenced assembly.
    Event,
}

impl DefKind {
    /// Return the highlighting category for this kind of definition.
    pub fn semantic_class(self) -> SemanticClass {
        match self {
            DefKind::Value { is_function: true } => SemanticClass::Function,
            DefKind::Value { is_function: false } => SemanticClass::Value,
            DefKind::Parameter => SemanticClass::Parameter,
            DefKind::PatternLocal => SemanticClass::PatternLocal,
            DefKind::Type => SemanticClass::Type,
            DefKind::UnionCase => SemanticClass::UnionCase,
            DefKind::ExceptionCase => SemanticClass::ExceptionCase,
            DefKind::ActivePattern | DefKind::ActivePatternCase => SemanticClass::ActivePattern,
            DefKind::EnumCase => SemanticClass::EnumCase,
            DefKind::Member => SemanticClass::Member,
            DefKind::RecordField => SemanticClass::Property,
            DefKind::TypeParam => SemanticClass::TypeParameter,
        }
    }
}

/// Whether a definition comes from a file's declarations or a local scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DefSpace {
    /// A def interned while the walk is outside every expression: a type, a
    /// case, a module-level value, a member, their parameters. Numbered in
    /// the order the declaration walk meets them, so the numbering does not
    /// depend on what any body binds.
    Declaration,
    /// A def interned while the walk is inside an expression: a `let` in a
    /// body, a lambda's or a match clause's binders.
    Local,
}

/// A definition's identity within one file. Look it up with
/// [`crate::ResolvedFile::def`] on the file that supplied it. Use
/// [`crate::ItemId`] for references across files.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DefId {
    space: DefSpace,
    index: u32,
}

impl DefId {
    fn new(space: DefSpace, index: usize) -> Self {
        DefId {
            space,
            index: u32::try_from(index).expect("more than u32::MAX defs in one file"),
        }
    }

    /// Where the definition belongs in this file.
    pub fn space(self) -> DefSpace {
        self.space
    }
}

impl std::fmt::Debug for DefId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let space = match self.space {
            DefSpace::Declaration => "D",
            DefSpace::Local => "L",
        };
        write!(f, "DefId({space}{})", self.index)
    }
}

/// The defs of one [`DefSpace`], each [`DefId`] of that space indexing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpaceDefs {
    space: DefSpace,
    defs: Vec<Def>,
}

impl SpaceDefs {
    pub(crate) fn new(space: DefSpace) -> Self {
        SpaceDefs {
            space,
            defs: Vec::new(),
        }
    }

    /// Add `def`, returning its id.
    pub(crate) fn push(&mut self, def: Def) -> DefId {
        let id = DefId::new(self.space, self.defs.len());
        self.defs.push(def);
        id
    }

    /// The def `id` names, or `None` when `id` is of another space or past
    /// the end.
    pub(crate) fn get(&self, id: DefId) -> Option<&Def> {
        (id.space == self.space)
            .then(|| self.defs.get(id.index as usize))
            .flatten()
    }

    /// Every def, in interning order.
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Def> {
        self.defs.iter()
    }

    /// Every def, mutably, in interning order.
    #[cfg(feature = "test-support")]
    pub(crate) fn iter_mut(&mut self) -> std::slice::IterMut<'_, Def> {
        self.defs.iter_mut()
    }
}

impl std::ops::Index<DefId> for SpaceDefs {
    type Output = Def;

    fn index(&self, id: DefId) -> &Def {
        assert_eq!(
            id.space, self.space,
            "a {:?} def indexed into the {:?} defs",
            id.space, self.space
        );
        &self.defs[id.index as usize]
    }
}

/// A file's defs as the walk interns them, in two arenas ([`DefSpace`]):
/// each [`DefId`] indexes the arena its space names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DefArena {
    declarations: SpaceDefs,
    locals: SpaceDefs,
}

impl Default for DefArena {
    fn default() -> Self {
        DefArena {
            declarations: SpaceDefs::new(DefSpace::Declaration),
            locals: SpaceDefs::new(DefSpace::Local),
        }
    }
}

impl DefArena {
    fn arena(&self, space: DefSpace) -> &SpaceDefs {
        match space {
            DefSpace::Declaration => &self.declarations,
            DefSpace::Local => &self.locals,
        }
    }

    /// Add `def` to `space`'s arena, returning its id.
    pub(crate) fn push(&mut self, space: DefSpace, def: Def) -> DefId {
        match space {
            DefSpace::Declaration => self.declarations.push(def),
            DefSpace::Local => self.locals.push(def),
        }
    }

    /// The two arenas: the declarations, then the locals.
    pub(crate) fn into_spaces(self) -> (SpaceDefs, SpaceDefs) {
        (self.declarations, self.locals)
    }
}

impl std::ops::Index<DefId> for DefArena {
    type Output = Def;

    fn index(&self, id: DefId) -> &Def {
        &self.arena(id.space)[id]
    }
}

impl Def {
    /// A `Def` spelled `spelling` (verbatim, as the source wrote it), whose
    /// logical name is interned in `names`.
    fn new(
        names: &NameTable,
        spelling: &str,
        range: TextRange,
        kind: DefKind,
        provisional: bool,
    ) -> Self {
        let logical = ident_name(spelling);
        Self {
            spelling: Spelling::of(spelling, &logical),
            name: names.logical(&logical),
            range,
            kind,
            provisional,
        }
    }

    /// Build a definite (non-provisional) `Def` from an identifier token and
    /// its kind.
    pub(crate) fn from_token(names: &NameTable, token: &SyntaxToken, kind: DefKind) -> Self {
        Self::new(names, token.text(), token.fcs_range(), kind, false)
    }

    /// Build a definite (non-provisional) `Def` from a spelling and an
    /// explicit range, for a binder whose span is not a single identifier
    /// token: a type parameter's `'T` occurrence (sigil + name, the
    /// `TYPAR_DECL` node), an active pattern (whose recognizer is spelled
    /// with its parentheses), or an operator-named case (see
    /// [`Self::from_op_name`]).
    pub(crate) fn from_range(
        names: &NameTable,
        spelling: &str,
        range: TextRange,
        kind: DefKind,
    ) -> Self {
        Self::new(names, spelling, range, kind, false)
    }

    /// Build a `Def` for an operator-named union/enum case — its compiled
    /// `op_Nil` / `op_ColonColon` name and the source range of the operator
    /// tokens (see `UnionCase::operator_name`). Unlike [`Self::from_token`] there
    /// is no single identifier token, so the name and range are passed directly.
    pub(crate) fn from_op_name(
        names: &NameTable,
        name: &str,
        range: TextRange,
        kind: DefKind,
    ) -> Self {
        Self::from_range(names, name, range, kind)
    }

    /// Build a *provisional* maybe-var `Def` (see [`Def::provisional`]).
    pub(crate) fn provisional_from_token(
        names: &NameTable,
        token: &SyntaxToken,
        kind: DefKind,
    ) -> Self {
        Self::new(names, token.text(), token.fcs_range(), kind, true)
    }

    /// The name this binder is keyed by in the name environment: [`id_text`]
    /// of its spelling.
    pub(crate) fn name(&self) -> Name {
        self.name
    }

    /// Return the name as written in source, including any backticks or
    /// operator symbols. Pass the environment used to resolve the file.
    pub fn spelling<'s>(&'s self, env: &'s AssemblyEnv) -> Cow<'s, str> {
        self.spelling_in(env.names())
    }

    /// [`Self::spelling`], read from the table.
    pub(crate) fn spelling_in<'s>(&'s self, names: &'s NameTable) -> Cow<'s, str> {
        let text = names.text(self.name);
        match &self.spelling {
            Spelling::AsName => Cow::Borrowed(text),
            Spelling::Quoted => Cow::Owned(format!("``{text}``")),
            Spelling::Verbatim(spelling) => Cow::Borrowed(&**spelling),
        }
    }

    /// This definition with its name interned in `to` rather than `from`.
    #[cfg(feature = "test-support")]
    pub(crate) fn rekey(&self, from: &NameTable, to: &NameTable) -> Self {
        Self {
            name: crate::names::rekey_name(from, to, self.name),
            ..self.clone()
        }
    }
}

/// FCS `idText` semantics: the name an identifier token denotes.
///
/// A double-backtick-quoted identifier (`` ``my name`` ``) denotes the same
/// name as the bare form, so the delimiters are stripped. An unquoted operator
/// spelling denotes its compiled name ([`compile_op_name`]: `+` is
/// `op_Addition`), which is what FCS's parser stores in `Ident.idText` and so
/// what its name environment is keyed by. A *quoted* operator spelling is not
/// compiled — `` ``+`` `` is the identifier `+`, a different name from the
/// operator. Every other spelling is returned unchanged.
///
/// The operator of a **prefix** application is named after its position
/// ([`prefix_op_name`]): `-x` uses `~-` (`op_UnaryNegation`), not the binary
/// `-` its token spells, so the token's place in the tree is part of its name.
///
/// It takes a **token**, not a string, because it is not idempotent: the
/// name of `` ``+`` `` is `+`, whose own name would be `op_Addition`. A
/// function handed a name that is already canonical must use it as it is, and
/// the type keeps it from normalising twice. A binder's spelling goes
/// through [`Def`]'s constructors, the one other entry point.
pub(crate) fn id_text(tok: &SyntaxToken) -> Cow<'_, str> {
    if is_prefix_operator(tok) {
        prefix_op_name(tok.text())
    } else {
        ident_name(tok.text())
    }
}

/// Whether `tok` is the operator of a prefix application (`-x`, `!r`).
///
/// The parser builds one, as FCS's `mkSynPrefix` does, as an `APP_EXPR` whose
/// function is a bare single-operator `LONG_IDENT_EXPR`; nothing else puts a
/// bare operator there. An infix operator sits in an `INFIX_APP_EXPR`, and an
/// operator value (`(+) a b`) keeps its parentheses in the `LONG_IDENT`.
fn is_prefix_operator(tok: &SyntaxToken) -> bool {
    use borzoi_cst::syntax::SyntaxKind;
    let Some(long_ident) = tok.parent() else {
        return false;
    };
    let Some(expr) = long_ident.parent() else {
        return false;
    };
    // `take(2)`: a dotted path's every segment comes through here, so counting
    // all of the path's children would make a walk over its segments
    // quadratic in its length.
    tok.kind() == SyntaxKind::IDENT_TOK
        && long_ident.kind() == SyntaxKind::LONG_IDENT
        && long_ident
            .children_with_tokens()
            .filter(|c| !c.kind().is_trivia())
            .take(2)
            .count()
            == 1
        && expr.kind() == SyntaxKind::LONG_IDENT_EXPR
        && expr.parent().is_some_and(|app| {
            app.kind() == SyntaxKind::APP_EXPR && app.first_child().as_ref() == Some(&expr)
        })
        && is_operator_spelling(tok.text())
}

/// [`id_text`] over a token's verbatim text. Private: a caller with a string
/// in hand cannot tell whether it is still verbatim.
fn ident_name(raw: &str) -> Cow<'_, str> {
    match raw.strip_prefix("``").and_then(|s| s.strip_suffix("``")) {
        Some(quoted) => Cow::Borrowed(quoted),
        None => compile_op_name(raw),
    }
}

#[cfg(test)]
mod tests {
    //! What a definition publishes about its name: the spelling a consumer
    //! shows, and the logical name the walk keys it by. Every way the walk
    //! makes a [`Def`] is generated, under spellings that differ from their
    //! logical names (quoted identifiers, operators, a quoted operator).

    use super::*;
    use crate::{AssemblyEnv, ProjectItems, SyntaxRecovery, resolve_file};
    use borzoi_cst::parser::parse;
    use borzoi_cst::syntax::{ActivePatName, AstNode, ImplFile, SyntaxKind};
    use proptest::prelude::*;

    /// A value's spellings: plain, quoted, a quoted keyword, a quoted
    /// operator (the identifier `+`, not `op_Addition`).
    const VALUES: &[&str] = &["x", "y", "``x``", "``a b``", "``type``", "``+``"];
    /// A type's, a case's or an active-pattern case's spellings.
    const UPPERS: &[&str] = &["A", "B", "``A``", "``A B``"];
    /// An operator binder's spellings, inside its parentheses.
    const OPERATORS: &[&str] = &["+", "+++", "<*>", "~~~", "|>>"];

    /// One declaration, built from indices into the spelling pools.
    fn declaration() -> impl Strategy<Value = String> {
        let value = || prop::sample::select(VALUES);
        let upper = || prop::sample::select(UPPERS);
        let operator = || prop::sample::select(OPERATORS);
        prop_oneof![
            value().prop_map(|v| format!("let {v} = 0")),
            (value(), value()).prop_map(|(f, p)| format!("let {f} {p} = {p}")),
            operator().prop_map(|o| format!("let ( {o} ) a b = a")),
            (upper(), upper()).prop_map(|(t, c)| format!("type {t}<'T> = | {c} of int | Z")),
            (upper(), upper()).prop_map(|(t, c)| format!("type {t} = | {c} = 0 | Z = 1")),
            upper().prop_map(|e| format!("exception {e} of string")),
            upper().prop_map(|a| format!("let (|{a}|_|) x = None")),
            (upper(), upper()).prop_map(|(a, b)| format!("let (|{a}|{b}|) x = {a}")),
            Just("type L = | ([]) | ( :: ) of int * L".to_string()),
            value().prop_map(|m| format!("type R() =\n    static member {m} = 1")),
            value().prop_map(|v| format!("let m = match 1 with {v} -> {v}")),
            value().prop_map(|v| format!("let g = fun {v} -> {v}")),
        ]
    }

    /// The spelling `def` publishes.
    fn spelling<'e>(def: &'e Def, env: &'e AssemblyEnv) -> Cow<'e, str> {
        def.spelling(env)
    }

    /// The logical name `def` is keyed by.
    fn logical<'e>(def: &'e Def, env: &'e AssemblyEnv) -> Cow<'e, str> {
        Cow::Borrowed(env.names().text(def.name()))
    }

    proptest! {
        #[test]
        fn a_definition_publishes_its_spelling_and_keys_its_logical_name(
            decls in prop::collection::vec(declaration(), 1..6),
        ) {
            let src = format!("module M\n\n{}\n", decls.join("\n\n"));
            let parsed = parse(&src);
            prop_assert!(parsed.errors.is_empty(), "{src:?}: {:?}", parsed.errors);
            let recovery = SyntaxRecovery::of(&parsed);
            let root = parsed.root.clone();
            let file = ImplFile::cast(parsed.root).expect("an impl file");
            let env = AssemblyEnv::default();
            #[cfg(feature = "test-support")]
            let other = AssemblyEnv::default();
            let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
            prop_assert!(resolved.defs().next().is_some());
            for def in resolved.defs() {
                let at = &src[usize::from(def.range.start())..usize::from(def.range.end())];
                let shown = spelling(def, &env);
                // The census's exceptions: a recognizer shows its parenthesised
                // name, a case use its case's name, an operator case its
                // compiled name. Every other definition shows its token.
                let expected: Vec<String> = match def.kind {
                    DefKind::ActivePattern => {
                        let apn = root
                            .covering_element(def.range)
                            .ancestors()
                            .find_map(ActivePatName::cast)
                            .expect("a recognizer span sits in its name");
                        std::iter::once(apn.syntax().text().to_string())
                            .chain(
                                apn.case_tokens()
                                    .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
                                    .map(|t| ident_name(t.text()).into_owned()),
                            )
                            .collect()
                    }
                    DefKind::UnionCase if at == "[]" || at.trim() == "::" => {
                        vec!["op_Nil".to_string(), "op_ColonColon".to_string()]
                    }
                    _ => vec![at.to_string()],
                };
                prop_assert!(
                    expected.iter().any(|e| *e == shown),
                    "{src:?}: {def:?} shows {shown:?}, not one of {expected:?}"
                );
                prop_assert_eq!(
                    &*logical(def, &env),
                    &*ident_name(&shown),
                    "{:?}: {:?}",
                    src,
                    def
                );
                // Re-keyed onto another table, it answers as it did.
                #[cfg(feature = "test-support")]
                {
                    let rekeyed = def.rekey(env.names(), other.names());
                    prop_assert_eq!(&spelling(&rekeyed, &other), &shown, "{:?}", src);
                    prop_assert_eq!(logical(&rekeyed, &other), logical(def, &env), "{:?}", src);
                }
            }
        }
    }
}
