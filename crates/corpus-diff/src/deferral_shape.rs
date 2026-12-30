//! Explain why Borzoi couldn't resolve a name that F# Compiler Service (FCS)
//! reported in a project.
//!
//! A guard is a check that stops the resolver from choosing a definition it
//! can't be sure of. Sometimes Borzoi records which guard stopped it. Other
//! times it skips the name entirely. For example, in `s.Length` the resolver
//! may know which `s` this is but need type inference to identify `Length`.
//!
//! Call [`DeferralCause::of`] with the range FCS reported. If no guard is
//! recorded, the result describes a recognisable case like
//! [`MemberAccessOnValue`](DeferralShape::MemberAccessOnValue), or leaves
//! the deferral [unexplained](DeferralCause::Unexplained). The classification
//! uses Borzoi's syntax and resolutions. Knowing that FCS found a field, for
//! example, wouldn't tell us why Borzoi missed it.

use borzoi_cst::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{DeclineSite, Resolution, ResolvedFile};

/// What we know about a name that Borzoi didn't resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferralCause {
    /// The resolver recorded [which guard stopped it](ResolvedFile::decline_site).
    Guard(DeclineSite),
    /// No guard was recorded, but the syntax suggests why the name didn't resolve.
    Shape(DeferralShape),
    /// We found no explanation for this deferral.
    Unexplained,
}

impl DeferralCause {
    /// Explain a deferral at the range `record` reported by FCS. Pass
    /// the syntax tree and resolution results for the same file. A guard
    /// recorded at this range takes precedence over a [`DeferralShape`].
    pub fn of(root: &SyntaxNode, rf: &ResolvedFile, record: TextRange) -> DeferralCause {
        match rf.decline_site(record) {
            Some(site) => DeferralCause::Guard(site),
            None => match classify(root, rf, record) {
                Some(shape) => DeferralCause::Shape(shape),
                None => DeferralCause::Unexplained,
            },
        }
    }
}

/// A use of a name that the resolver can't handle on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeferralShape {
    /// A name in a signature file (`.fsi`). Borzoi uses the signature to
    /// limit what the file exports, but records no resolutions inside it.
    SignatureFile,
    /// A binding in an object expression such as `{ new T() with X = e }`.
    /// Also covers the body if the parser recovered an alias for the base
    /// call (`{ new B() as b with … }`), which FCS rejects.
    ObjectExpressionBody,
    /// An argument such as `Flags.X` in `[<A(Flags.X)>]`. The resolver
    /// looks up the attribute's type name `A` and skips its arguments.
    AttributeArgument,
    /// A type inside a member constraint such as
    /// `when ^T : (static member Zero : ^T)`. The resolver skips these
    /// signatures but visits the types of abstract members and `val` fields.
    MemberSignature,
    /// A generic type parameter such as `'a` or `^T`. The resolver can
    /// find an explicit `<'a>` on an enclosing type, member or `let`. It
    /// skips implicit parameters and the `'a` in `when 'a : equality`.
    TypeParameter,
    /// A unit of measure such as `pos` in `1<pos>`.
    Measure,
    /// Part of the path in a `namespace`, `module` or `open` declaration,
    /// or the target of a module abbreviation.
    DeclarationPath,
    /// A member name such as `ToString` in `override _.ToString() = …`.
    /// FCS can identify which member this implements or overrides.
    MemberDefinitionName,
    /// A field name in a record expression, update or pattern, such as
    /// `F` in `{ r with F = 1 }`. Also covers `field` in `Case (field = p)`.
    FieldLabel,
    /// A possible argument name, such as `Name` in `M (Name = v)`. The
    /// resolver can't tell whether the caller is setting a property or
    /// testing two values for equality.
    NamedArgument,
    /// A symbolic operator such as `&&`, `|>`, `::`, `..` or `&`.
    Operator,
    /// A name that qualifies another, such as `List` in `List.map`.
    /// The resolver can find `List.map` without resolving `List` separately.
    Qualifier,
    /// A member or field accessed through a value. For example, finding
    /// `s` in `s.Length` still leaves the question of which `Length` to use.
    /// That depends on the type of `s`.
    MemberAccessOnValue,
    /// A member or field accessed through an expression such as `f()` in
    /// `f().ToString`. Here too the resolver needs the expression's type.
    MemberAccessOnExpression,
    /// An indexer such as `xs.[i]`, which accesses the `Item` property.
    Indexer,
    /// A member of a type in a referenced assembly. For example, in
    /// `Path.Combine` the resolver may find `Path` but be unable to choose
    /// an overload of `Combine`. This also covers instance members accessed
    /// through a type and members missing from Borzoi's view of the assembly.
    AssemblyTypeMember,
}

impl DeferralShape {
    /// All categories, including those the current run should report as zero.
    pub const ALL: &'static [DeferralShape] = &[
        DeferralShape::SignatureFile,
        DeferralShape::ObjectExpressionBody,
        DeferralShape::AttributeArgument,
        DeferralShape::MemberSignature,
        DeferralShape::TypeParameter,
        DeferralShape::Measure,
        DeferralShape::DeclarationPath,
        DeferralShape::MemberDefinitionName,
        DeferralShape::FieldLabel,
        DeferralShape::NamedArgument,
        DeferralShape::Operator,
        DeferralShape::Qualifier,
        DeferralShape::MemberAccessOnValue,
        DeferralShape::MemberAccessOnExpression,
        DeferralShape::Indexer,
        DeferralShape::AssemblyTypeMember,
    ];

    /// The stable key used to count this category across runs.
    pub fn label(self) -> &'static str {
        match self {
            DeferralShape::SignatureFile => "signature_file",
            DeferralShape::ObjectExpressionBody => "object_expression_body",
            DeferralShape::AttributeArgument => "attribute_argument",
            DeferralShape::MemberSignature => "member_signature",
            DeferralShape::TypeParameter => "type_parameter",
            DeferralShape::Measure => "measure",
            DeferralShape::DeclarationPath => "declaration_path",
            DeferralShape::MemberDefinitionName => "member_definition_name",
            DeferralShape::FieldLabel => "field_label",
            DeferralShape::NamedArgument => "named_argument",
            DeferralShape::Operator => "operator",
            DeferralShape::Qualifier => "qualifier",
            DeferralShape::MemberAccessOnValue => "member_access_on_value",
            DeferralShape::MemberAccessOnExpression => "member_access_on_expression",
            DeferralShape::Indexer => "indexer",
            DeferralShape::AssemblyTypeMember => "assembly_type_member",
        }
    }
}

/// Classify a deferral by the syntax and resolutions around the range that FCS
/// reported. Returns `None` for a case we don't recognise. Use [`DeferralCause::of`]
/// to check for a recorded guard first.
pub fn classify(root: &SyntaxNode, rf: &ResolvedFile, record: TextRange) -> Option<DeferralShape> {
    if root.kind() == SyntaxKind::SIG_FILE {
        return Some(DeferralShape::SignatureFile);
    }
    if record.is_empty() {
        return None;
    }
    // Probe the final byte, just as served_answer does. A range can
    // cover a whole path even when the use names only its last segment.
    let probe = record.end() - TextSize::from(1);
    let token = root.token_at_offset(probe).right_biased()?;
    if let Some(region) = skipped_construct(&token) {
        return Some(region);
    }
    let parent = token.parent()?;
    match parent.kind() {
        SyntaxKind::TYPAR_DECL | SyntaxKind::VAR_TYPE | SyntaxKind::TYPAR_EXPR => {
            return Some(DeferralShape::TypeParameter);
        }
        SyntaxKind::DOT_INDEXED_GET_EXPR => return Some(DeferralShape::Indexer),
        SyntaxKind::NAME_PAT_PAIR => return Some(DeferralShape::FieldLabel),
        _ => {}
    }
    if is_operator(&token) {
        return Some(DeferralShape::Operator);
    }
    if parent.kind() != SyntaxKind::LONG_IDENT {
        return single_name_shape(rf, &token, &parent);
    }
    let path = parent;
    let holder = path.parent()?;
    match holder.kind() {
        SyntaxKind::MODULE_OR_NAMESPACE
        | SyntaxKind::OPEN_DECL
        | SyntaxKind::NESTED_MODULE_DECL
        | SyntaxKind::MODULE_ABBREV_DECL => return Some(DeferralShape::DeclarationPath),
        SyntaxKind::MEASURE_NAMED => return Some(DeferralShape::Measure),
        SyntaxKind::RECORD_FIELD | SyntaxKind::RECORD_PAT_FIELD => {
            return Some(DeferralShape::FieldLabel);
        }
        SyntaxKind::DOT_GET_EXPR => return Some(DeferralShape::MemberAccessOnExpression),
        SyntaxKind::LONG_IDENT_PAT if is_member_head(&holder) => {
            return Some(DeferralShape::MemberDefinitionName);
        }
        _ => {}
    }
    let segments: Vec<SyntaxToken> = path
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .collect();
    let (Some(head), Some(last)) = (segments.first(), segments.last()) else {
        return None;
    };
    // Look for the longest resolved prefix before this member. The
    // resolver can record a whole path or just the segment that names
    // a type in a referenced assembly. Try both at each dot.
    let receiver = segments
        .iter()
        .rev()
        .filter(|seg| seg.text_range().end() < record.end())
        .flat_map(|seg| {
            [
                TextRange::new(head.text_range().start(), seg.text_range().end()),
                seg.text_range(),
            ]
        })
        .find_map(|range| match rf.committed_resolution_at(range)? {
            Resolution::Deferred(_) | Resolution::Unresolved => None,
            committed => Some(committed),
        });
    match receiver {
        Some(
            Resolution::Local(_)
            | Resolution::Item(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. },
        ) => {
            return Some(DeferralShape::MemberAccessOnValue);
        }
        Some(Resolution::Entity(_)) => return Some(DeferralShape::AssemblyTypeMember),
        // The resolver records a type from an earlier file only when
        // it stands alone, so we can't use it as a receiver here.
        Some(
            Resolution::EarlierFileType { .. } | Resolution::Deferred(_) | Resolution::Unresolved,
        )
        | None => {}
    }
    if record.end() < last.text_range().end() {
        return Some(DeferralShape::Qualifier);
    }
    None
}

/// Classify a name outside a dotted path.
fn single_name_shape(
    rf: &ResolvedFile,
    token: &SyntaxToken,
    parent: &SyntaxNode,
) -> Option<DeferralShape> {
    // If the resolver recorded the left operand, it interpreted the
    // expression as an equality test. Rule out that case first.
    if parent.kind() == SyntaxKind::IDENT_EXPR
        && rf.committed_resolution_at(token.text_range()).is_none()
        && is_named_argument_name(parent)
    {
        return Some(DeferralShape::NamedArgument);
    }
    None
}

/// Find the innermost construct whose contents the resolver skips.
fn skipped_construct(token: &SyntaxToken) -> Option<DeferralShape> {
    let mut child: Option<SyntaxNode> = None;
    for node in token.parent_ancestors() {
        let child_kind = child.as_ref().map(SyntaxNode::kind);
        match node.kind() {
            SyntaxKind::OBJ_EXPR
                if child_kind.is_some_and(|k| {
                    k == SyntaxKind::BINDING
                        || (k != SyntaxKind::NEW_EXPR
                            && node
                                .children_with_tokens()
                                .any(|el| el.kind() == SyntaxKind::AS_TOK))
                }) =>
            {
                return Some(DeferralShape::ObjectExpressionBody);
            }
            SyntaxKind::ATTRIBUTE
                if child_kind.is_some_and(|k| {
                    k != SyntaxKind::LONG_IDENT && k != SyntaxKind::ATTRIBUTE_TARGET
                }) =>
            {
                return Some(DeferralShape::AttributeArgument);
            }
            SyntaxKind::MEMBER_SIG => {
                return Some(DeferralShape::MemberSignature);
            }
            _ => {}
        }
        child = Some(node);
    }
    None
}

/// Does this token represent an operator, including one such as `|>`
/// that the lexer treats as an identifier?
fn is_operator(token: &SyntaxToken) -> bool {
    match token.kind() {
        SyntaxKind::IDENT_TOK => token
            .text()
            .chars()
            .next()
            .is_some_and(|c| !(c.is_alphanumeric() || c == '_' || c == '`')),
        SyntaxKind::COLON_COLON_TOK
        | SyntaxKind::DOT_DOT_TOK
        | SyntaxKind::AMP_TOK
        | SyntaxKind::GREATER_TOK
        | SyntaxKind::LESS_TOK
        | SyntaxKind::STAR_TOK
        | SyntaxKind::HAT_TOK => true,
        _ => false,
    }
}

/// Is `pat` the member name in a definition, such as `this.Apply` in
/// `member this.Apply x = …`?
fn is_member_head(pat: &SyntaxNode) -> bool {
    let Some(binding) = pat.parent() else {
        return false;
    };
    let head_of_binding = binding.kind() == SyntaxKind::BINDING
        && binding.children().next().is_some_and(|first| &first == pat);
    let owner = if head_of_binding {
        binding.parent()
    } else {
        Some(binding)
    };
    owner.is_some_and(|o| {
        matches!(
            o.kind(),
            SyntaxKind::MEMBER_DEFN | SyntaxKind::GET_SET_MEMBER | SyntaxKind::ABSTRACT_SLOT
        )
    })
}

/// Could this be a named argument? Look for the name on the left
/// of `=` in a call such as `M (Name = v)` or an attribute such as
/// `[<A(Name = v)>]`.
fn is_named_argument_name(ident_expr: &SyntaxNode) -> bool {
    let Some(infix) = ident_expr.parent() else {
        return false;
    };
    let mut operands = infix.children();
    if infix.kind() != SyntaxKind::INFIX_APP_EXPR
        || operands.next().as_ref() != Some(ident_expr)
        || !operands
            .next()
            .is_some_and(|op| op.text().to_string().trim() == "=")
    {
        return false;
    }
    // `Name = v` parses as an application of the infix `Name =` to `v`.
    let Some(arg) = infix.parent() else {
        return false;
    };
    if arg.kind() != SyntaxKind::APP_EXPR || arg.children().next().as_ref() != Some(&infix) {
        return false;
    }
    let mut arg = arg;
    let mut parenthesised = false;
    while let Some(up) = arg.parent() {
        match up.kind() {
            SyntaxKind::TUPLE_EXPR => arg = up,
            SyntaxKind::PAREN_EXPR => {
                parenthesised = true;
                arg = up;
            }
            SyntaxKind::APP_EXPR | SyntaxKind::NEW_EXPR | SyntaxKind::ATTRIBUTE => {
                return parenthesised;
            }
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use borzoi::handlers::served_resolution_with_range;
    use borzoi_assembly::EntityKind;
    use borzoi_cst::parser::{parse, parse_sig};
    use borzoi_cst::syntax::{AstNode, ImplFile};
    use borzoi_sema::{AssemblyEnv, ProjectItems, SyntaxRecovery, resolve_file};

    /// F# examples for the cases in [`ROWS`]. Only `Demo.Widget` needs
    /// a referenced assembly.
    const FIXTURE: &str = "\
module Fixture

type N = N

type R = { Field : N }

type U<'a> =
    | Case of value : 'a

type I =
    abstract Apply : R -> N

type C () =
    static member Make (name : N) = name
    member this.Run () = this.Run ()

module Inner =
    let v = N

let w = Demo.Widget.Missing
let k (x : 'b) = x
let mk<'c when 'c : equality> (x : 'c) = x
let inline zero< ^d when ^d : (static member Zero : ^d)> () = ()

open Inner

[<Measure>] type pos

[<Obsolete(Inner.v)>]
let f (r : R) = r.Field
let g () = { Field = N }
let h (x : U<N>) =
    match x with
    | Case (value = v) -> v
let o =
    { new I with
        member _.Apply r = r.Field }
let b = { new C () with Run = q }
let q = Inner.v
let s = 1<pos>
let n = C.Make (name = N)
let e = (g ()).Field
let arr = [| N |]
let i = arr.[0]
let p = g () |> f
";

    /// Supply the referenced type used in the fixture.
    fn env() -> AssemblyEnv {
        AssemblyEnv::from_entities(vec![crate::tests::fixture_entity(
            "Widget",
            EntityKind::Class,
            0,
            &["Value"],
        )])
    }

    /// Find the byte range FCS would report for `record` within the
    /// unique occurrence of `context` in `src`.
    fn range_in(src: &str, context: &str, record: &str) -> TextRange {
        let mut at = src.match_indices(context);
        let (start, _) = at
            .next()
            .unwrap_or_else(|| panic!("{context:?} is not in the fixture"));
        assert!(at.next().is_none(), "{context:?} is not unique");
        let offset = context
            .find(record)
            .unwrap_or_else(|| panic!("{record:?} is not in {context:?}"));
        let start = start + offset;
        TextRange::new(
            TextSize::try_from(start).expect("fits"),
            TextSize::try_from(start + record.len()).expect("fits"),
        )
    }

    /// Each example identifies a source fragment, a range within it and
    /// the category we expect. First check that Borzoi still defers there
    /// so an improvement in resolution forces us to update the example.
    const ROWS: &[(&str, &str, DeferralShape)] = &[
        ("module Fixture", "Fixture", DeferralShape::DeclarationPath),
        ("open Inner", "Inner", DeferralShape::DeclarationPath),
        ("(x : 'b)", "'b", DeferralShape::TypeParameter),
        ("'c : equality", "'c", DeferralShape::TypeParameter),
        ("Zero : ^d", "^d", DeferralShape::MemberSignature),
        (
            "Obsolete(Inner.v)",
            "Inner",
            DeferralShape::AttributeArgument,
        ),
        (
            "= r.Field\nlet g",
            "r.Field",
            DeferralShape::MemberAccessOnValue,
        ),
        ("{ Field = N }", "Field", DeferralShape::FieldLabel),
        ("(value = v)", "value", DeferralShape::FieldLabel),
        (
            "Apply r = r.Field",
            "r.Field",
            DeferralShape::MemberAccessOnValue,
        ),
        (
            "_.Apply r = r",
            "Apply",
            DeferralShape::MemberDefinitionName,
        ),
        ("Run = q", "q", DeferralShape::ObjectExpressionBody),
        ("q = Inner.v", "Inner", DeferralShape::Qualifier),
        ("1<pos>", "pos", DeferralShape::Measure),
        ("(name = N)", "name", DeferralShape::NamedArgument),
        (
            "(g ()).Field",
            "Field",
            DeferralShape::MemberAccessOnExpression,
        ),
        ("arr.[0]", "arr.[0]", DeferralShape::Indexer),
        ("|>", "|>", DeferralShape::Operator),
        (
            "member this.Run",
            "Run",
            DeferralShape::MemberDefinitionName,
        ),
        ("= this.Run", "this.Run", DeferralShape::MemberAccessOnValue),
        (
            "Demo.Widget.Missing",
            "Demo.Widget.Missing",
            DeferralShape::AssemblyTypeMember,
        ),
    ];

    #[test]
    fn every_shape_is_named_at_its_site() {
        let p = parse(FIXTURE);
        assert!(p.errors.is_empty(), "fixture parse errors: {:?}", p.errors);
        let recovery = SyntaxRecovery::of(&p);
        let root = p.root.clone();
        let file = ImplFile::cast(p.root).expect("impl file");
        let rf = resolve_file(&file, &ProjectItems::default(), &env(), &recovery);
        let mut wrong = Vec::new();
        for &(context, needle, shape) in ROWS {
            let record = range_in(FIXTURE, context, needle);
            let probe = usize::from(record.end()) - 1;
            if let Some((_, res @ (Resolution::Local(_) | Resolution::Item(_))))
            | Some((_, res @ (Resolution::Entity(_) | Resolution::Member { .. }))) =
                served_resolution_with_range(&rf, None, probe)
            {
                wrong.push(format!(
                    "{needle:?} in {context:?}: served {res:?}, not a deferral"
                ));
                continue;
            }
            let got = DeferralCause::of(&root, &rf, record);
            if got != DeferralCause::Shape(shape) {
                wrong.push(format!(
                    "{needle:?} in {context:?}: {got:?}, expected {shape:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Every category needs a test case.
    #[test]
    fn every_shape_has_a_row() {
        let missing: Vec<_> = DeferralShape::ALL
            .iter()
            .filter(|s| {
                **s != DeferralShape::SignatureFile && !ROWS.iter().any(|(_, _, r)| r == *s)
            })
            .collect();
        assert!(missing.is_empty(), "shapes with no row: {missing:?}");
    }

    /// Every use in a signature file belongs to the same category,
    /// regardless of its syntax.
    #[test]
    fn everything_in_a_signature_file_is_its_shape() {
        let sig = parse_sig("module Fixture\nval f : int -> int\n");
        let p = parse("module Fixture\n");
        let recovery = SyntaxRecovery::of(&p);
        let file = ImplFile::cast(p.root).expect("impl file");
        let rf = resolve_file(&file, &ProjectItems::default(), &env(), &recovery);
        let src = sig.root.text().to_string();
        for needle in ["Fixture", "f :", "int ->"] {
            assert_eq!(
                DeferralCause::of(&sig.root, &rf, range_in(&src, needle, needle)),
                DeferralCause::Shape(DeferralShape::SignatureFile),
                "{needle}"
            );
        }
    }
}
