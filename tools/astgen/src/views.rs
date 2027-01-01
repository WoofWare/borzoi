//! Generate a `view()` method for syntax nodes whose callers need to
//! inspect every child except trivia such as whitespace and comments.
//!
//! For example, consider the F# pattern `Case (a = 1)`.
//! `LongIdentPat::args` skips the named fields, so it returns no arguments.
//! `LongIdentPat::view` returns both the `LongIdent` for `Case` and the
//! `NamePatPairs` for `(a = 1)`.
//!
//! Add an entry to [`VIEWS`] when a caller needs this guarantee. The caller
//! should match every variant of the generated child enum without a wildcard.
//! If you add a variant later, Rust will then point out every match that
//! needs updating. If the parser produces a child the view doesn't recognise,
//! `view()` returns `Err(UnexpectedChild)`. The caller must then decline to
//! answer any question that depends on having seen all the children.
//!
//! These views are for use within the workspace. They are separate from
//! the union's lock and the published version-specific APIs.

use std::collections::BTreeSet;

use crate::{CATEGORIES, Node, node_kinds, reformat};

/// Path to the generated views from the repository root.
pub const OUTPUT_PATH: &str = "crates/cst/src/syntax/generated/union_views.rs";

/// The child nodes and tokens that `view()` recognises for one parent type.
pub struct View {
    /// Name of the parent node type in [`CATEGORIES`].
    pub node: &'static str,
    /// A sentence explaining who uses this view, for the generated docs.
    pub reader: &'static str,
    /// Child node types. Each must correspond to exactly one `SyntaxKind`
    /// and gets a variant with the same name. For example, list individual
    /// pattern types such as `NamedPat` and `TuplePat` here.
    pub children: &'static [&'static str],
    /// Node types that `children` leaves out because the parser never puts
    /// them directly under this parent. If `children` lists one variant of a
    /// dispatch enum such as `Pat`, then every other variant must be in
    /// `children` or here, so a new kind of pattern can't be forgotten.
    pub never: &'static [&'static str],
    /// Each token entry pairs a variant name with a `SyntaxKind` name, for
    /// example `("Dot", "DOT_TOK")`. Include zero-width tokens and omit trivia.
    pub tokens: &'static [(&'static str, &'static str)],
}

/// Views in the order they appear in the generated file. The `view-reference`
/// tests check that each view covers the children the parser produces when
/// it parses a file without errors.
pub const VIEWS: &[View] = &[
    View {
        node: "LongIdentPat",
        reader: "`borzoi-sema` uses this view to find the name of an extension member.",
        children: &[
            "LongIdent",
            "ActivePatName",
            "TyparDecls",
            "NamePatPairs",
            // Patterns that can appear as arguments.
            "NamedPat",
            "LongIdentPat",
            "WildcardPat",
            "ParenPat",
            "ConstPat",
            "MeasureLitPat",
            "NullPat",
            "TuplePat",
            "ArrayOrListPat",
            "RecordPat",
            "QuotePat",
            "OptionalValPat",
        ],
        // Patterns that need parentheses to be an argument.
        never: &[
            "TypedPat",
            "AsPat",
            "IsInstPat",
            "ListConsPat",
            "AndsPat",
            "OrPat",
            "AttribPat",
        ],
        // The lex filter can insert a zero-width ERROR before an adjacent
        // argument, as in this.M(x). An ERROR with text comes from recovery.
        tokens: &[
            ("Error", "ERROR"),
            // An argument's access modifier, as in `member x.M internal y = 1`.
            ("Access", "ACCESS_TOK"),
        ],
    },
    View {
        node: "LongIdent",
        reader: "`borzoi-sema` uses this view to find the name of an extension member.",
        children: &["ActivePatName"],
        never: &[],
        tokens: &[
            ("Ident", "IDENT_TOK"),
            ("Dot", "DOT_TOK"),
            ("New", "NEW_TOK"),
            ("LParen", "LPAREN_TOK"),
            ("RParen", "RPAREN_TOK"),
        ],
    },
];

/// Looks up a node type by name across all categories.
fn find_node_type(name: &str) -> Option<&'static Node> {
    CATEGORIES
        .iter()
        .find_map(|c| c.nodes.iter().find(|n| n.name == name))
}

/// Checks whether `name` denotes a dispatch enum, such as `Pat`.
fn is_dispatch_enum(name: &str) -> bool {
    CATEGORIES
        .iter()
        .any(|c| c.enums.iter().any(|e| e.name == name))
}

/// Lists the child nodes in declaration order followed by the tokens.
/// Each entry gives the `SyntaxKind` name, whether the child is a token,
/// and the tag returned by the generated child enum.
///
/// For example, a dot in `LongIdent` gives `("DOT_TOK", true, "Token(Dot)")`.
/// The boolean distinguishes nodes from tokens when they share a kind,
/// as they can for `ERROR`.
///
/// # Panics
///
/// Panics if a child node type is unknown or accepts multiple kinds.
/// Use [`check`] to validate the table first.
pub fn declared_children(view: &View) -> Vec<(String, bool, String)> {
    view.children
        .iter()
        .map(|ty| {
            let child =
                find_node_type(ty).unwrap_or_else(|| panic!("unknown child node type `{ty}`"));
            let [kind] = node_kinds(child)
                .try_into()
                .unwrap_or_else(|kinds: Vec<String>| {
                    panic!("expected one syntax kind for `{ty}`, found {kinds:?}")
                });
            (kind, false, tag(ty, None))
        })
        .chain(
            view.tokens
                .iter()
                .map(|(variant, k)| ((*k).to_string(), true, tag("Token", Some(variant)))),
        )
        .collect()
}

/// Formats a node or token variant for both the reference table and `tag()`.
fn tag(variant: &str, token: Option<&str>) -> String {
    match token {
        Some(token) => format!("{variant}({token})"),
        None => variant.to_string(),
    }
}

/// Checks that each view names a known parent node type and that each type
/// has at most one view.
///
/// Returns a list of errors if these checks fail, a child node type is
/// unknown or accepts multiple kinds, two variants match the same child,
/// a variant name appears twice in an enum, or the view lists one variant
/// of a dispatch enum without saying of each other one whether it can be a
/// child ([`View::never`]).
pub fn check(views: &[View]) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    let mut seen = BTreeSet::new();
    for view in views {
        if !seen.insert(view.node) {
            errors.push(format!("`{}` has two views", view.node));
        }
        if find_node_type(view.node).is_none() {
            errors.push(format!("unknown parent node type `{}`", view.node));
            continue;
        }
        let before = errors.len();
        // If we accepted a dispatch enum or a node with several kinds, a
        // new kind could enter the view without adding a variant for callers
        // to handle.
        for ty in view.children {
            match find_node_type(ty) {
                Some(n) if node_kinds(n).len() == 1 => {}
                Some(n) => errors.push(format!(
                    "the view for `{}` requires one syntax kind per child node type. \
                     `{ty}` accepts {:?}",
                    view.node,
                    node_kinds(n)
                )),
                None if is_dispatch_enum(ty) => errors.push(format!(
                    "the view for `{}` lists `{ty}` as a child, but it is a dispatch enum. \
                     List each of its node types separately",
                    view.node
                )),
                None => errors.push(format!(
                    "the view for `{}` lists an unknown child node type `{ty}`",
                    view.node
                )),
            }
        }
        check_enums_are_whole(view, &mut errors);
        if errors.len() > before {
            continue;
        }
        let mut kinds = BTreeSet::new();
        for (kind, is_token, _) in declared_children(view) {
            if !kinds.insert((kind.clone(), is_token)) {
                errors.push(format!(
                    "the view for `{}` matches `{kind}` in two variants",
                    view.node
                ));
            }
        }
        let mut names = BTreeSet::new();
        // The child enum groups all tokens under a single Token variant.
        let token_variant = (!view.tokens.is_empty()).then_some("Token");
        for name in view.children.iter().copied().chain(token_variant) {
            if !names.insert(name) {
                errors.push(format!(
                    "the view for `{}` has two variants named `{name}`",
                    view.node
                ));
            }
        }
        let mut token_names = BTreeSet::new();
        for (name, _) in view.tokens {
            if !token_names.insert(*name) {
                errors.push(format!(
                    "the view for `{}` has two token variants named `{name}`",
                    view.node
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Checks that if `view` lists one variant of a dispatch enum as a child, it
/// says of every variant whether it can be one.
fn check_enums_are_whole(view: &View, errors: &mut Vec<String>) {
    let mut unexplained: BTreeSet<&str> = view.never.iter().copied().collect();
    for e in CATEGORIES.iter().flat_map(|c| c.enums) {
        if !e.variants.iter().any(|(_, ty)| view.children.contains(ty)) {
            continue;
        }
        for (_, ty) in e.variants {
            unexplained.remove(ty);
            match (view.children.contains(ty), view.never.contains(ty)) {
                (true, false) | (false, true) => {}
                (true, true) => errors.push(format!(
                    "the view for `{}` both lists `{ty}` as a child and says it never is one",
                    view.node
                )),
                (false, false) => errors.push(format!(
                    "the view for `{}` lists some variants of `{}` as children, and `{}` has a \
                     variant `{ty}`. Add it to `children`, or to `never` if the parser can't put \
                     it there",
                    view.node, e.name, e.name
                )),
            }
        }
    }
    for ty in unexplained {
        errors.push(format!(
            "the view for `{}` says that `{ty}` is never a child, but no dispatch enum that it \
             lists a child from has that variant",
            view.node
        ));
    }
}

/// Returns the formatted Rust source for all views in [`VIEWS`].
///
/// # Panics
///
/// Panics if [`check`] rejects the table or `rustfmt` fails.
pub fn generate() -> String {
    if let Err(errors) = check(VIEWS) {
        panic!("invalid child views:\n  {}", errors.join("\n  "));
    }
    let mut out = format!(
        "// Generated by `tools/astgen`. Do not edit by hand.\n\
         // Regenerate with `cargo run -p borzoi-astgen --example generate`.\n\n\
         //! Use `view()` when you need to account for every child of a node\n\
         //! except trivia such as whitespace and comments.\n\
         //!\n\
         //! For example, in `A.B`, `LongIdent::idents` yields `A` and `B`.\n\
         //! [`LongIdent::view`] also includes the dot between them.\n\
         //!\n\
         //! Match each variant explicitly so the compiler tells you when a new\n\
         //! kind of child needs handling. If you get an [`UnexpectedChild`],\n\
         //! you cannot safely draw conclusions that depend on seeing all the\n\
         //! children.\n\n\
         {imports}\
         use crate::syntax::{{AstNode, NodeOrToken, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, TextRange}};\n\n\
         /// The first child that the parent's `view()` method couldn't classify.\n\
         #[derive(Debug, Clone, PartialEq, Eq, Hash)]\n\
         pub struct UnexpectedChild {{\n\
         /// Kind of the parent node.\n\
         pub parent: SyntaxKind,\n\
         /// Kind of the unexpected child.\n\
         pub kind: SyntaxKind,\n\
         /// `true` for a token and `false` for a node.\n\
         pub is_token: bool,\n\
         /// The child's location in the source file.\n\
         pub range: TextRange,\n\
         }}\n\n",
        imports = imports(VIEWS),
    );
    for view in VIEWS {
        write_view(view, &mut out);
    }
    write_reference_table(&mut out);
    reformat(&out)
}

/// Finds the module that declares this node type, such as `union_pats`.
fn node_module(name: &str) -> &'static str {
    let category = CATEGORIES
        .iter()
        .find(|c| c.nodes.iter().any(|n| n.name == name))
        .unwrap_or_else(|| panic!("no category declares node type `{name}`"));
    let file = category.path.rsplit('/').next().expect("a path");
    file.strip_suffix(".rs").expect("a Rust file")
}

/// Generates a `use` statement for each module that supplies a node type.
fn imports(views: &[View]) -> String {
    let mut by_module: std::collections::BTreeMap<&str, BTreeSet<&str>> = Default::default();
    for view in views {
        for name in std::iter::once(view.node).chain(view.children.iter().copied()) {
            by_module.entry(node_module(name)).or_default().insert(name);
        }
    }
    by_module
        .into_iter()
        .map(|(module, names)| {
            let names: Vec<&str> = names.into_iter().collect();
            format!("use super::{module}::{{{}}};\n", names.join(", "))
        })
        .collect()
}

/// Returns the name of the token enum for this view.
fn token_enum_name(view: &View) -> String {
    format!("{}Token", view.node)
}

fn write_view(view: &View, out: &mut String) {
    let node = view.node;
    let child = format!("{node}Child");
    let tokens = token_enum_name(view);
    let has_tokens = !view.tokens.is_empty();
    out.push_str(&format!(
        "/// One child returned by [`{node}::view`].\n\
         /// {reader}\n\
         #[derive(Debug, Clone, PartialEq, Eq, Hash)]\n\
         pub enum {child} {{\n",
        reader = view.reader
    ));
    for ty in view.children {
        out.push_str(&format!("    {ty}({ty}),\n"));
    }
    if has_tokens {
        out.push_str(&format!("    Token({tokens}, SyntaxToken),\n"));
    }
    out.push_str("}\n\n");
    if has_tokens {
        out.push_str(&format!(
            "/// Token kinds that can appear directly inside a [`{node}`].\n\
             #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\n\
             pub enum {tokens} {{\n"
        ));
        for (variant, kind) in view.tokens {
            out.push_str(&format!(
                "    /// [`SyntaxKind::{kind}`].\n    {variant},\n"
            ));
        }
        out.push_str("}\n\n");
    }
    let node_arm = if view.children.is_empty() {
        "NodeOrToken::Node(_) => Err(unexpected),\n".to_string()
    } else {
        let mut casts = String::new();
        for ty in view.children {
            casts.push_str(&format!(
                "if let Some(c) = {ty}::cast(n.clone()) {{ return Ok({child}::{ty}(c)); }}\n"
            ));
        }
        format!("NodeOrToken::Node(n) => {{\n{casts}Err(unexpected)\n}}\n")
    };
    let token_arm = if has_tokens {
        let mut arms = String::new();
        for (variant, kind) in view.tokens {
            arms.push_str(&format!(
                "SyntaxKind::{kind} => Ok({child}::Token({tokens}::{variant}, t)),\n"
            ));
        }
        format!("NodeOrToken::Token(t) => match t.kind() {{\n{arms}_ => Err(unexpected),\n}},\n")
    } else {
        "NodeOrToken::Token(_) => Err(unexpected),\n".to_string()
    };
    let mut element_arms = String::new();
    let mut tag_arms = String::new();
    for ty in view.children {
        element_arms.push_str(&format!(
            "{child}::{ty}(c) => NodeOrToken::Node(c.syntax().clone()),\n"
        ));
        tag_arms.push_str(&format!("{child}::{ty}(_) => \"{}\",\n", tag(ty, None)));
    }
    if has_tokens {
        element_arms.push_str(&format!(
            "{child}::Token(_, t) => NodeOrToken::Token(t.clone()),\n"
        ));
        for (variant, _) in view.tokens {
            tag_arms.push_str(&format!(
                "{child}::Token({tokens}::{variant}, _) => \"{}\",\n",
                tag("Token", Some(variant))
            ));
        }
    }
    let tags: Vec<String> = declared_children(view)
        .into_iter()
        .map(|(_, _, tag)| format!("\"{tag}\""))
        .collect();
    let tags = tags.join(", ");
    out.push_str(&format!(
        "impl {child} {{\n\
         /// Returns the original syntax node or token.\n\
         pub fn element(&self) -> SyntaxElement {{\n\
         match self {{\n{element_arms}}}\n\
         }}\n\n\
         /// All possible results of [`Self::tag`] in declaration order.\n\
         pub const TAGS: &'static [&'static str] = &[{tags}];\n\n\
         /// Returns the variant name for a node or `Token(<variant>)` for a token.\n\
         pub fn tag(&self) -> &'static str {{\n\
         match self {{\n{tag_arms}}}\n\
         }}\n\n\
         /// Classifies one child of `{node}` after trivia has been filtered out.\n\
         fn classify(parent: SyntaxKind, el: SyntaxElement) -> Result<Self, UnexpectedChild> {{\n\
         let unexpected = UnexpectedChild {{\n\
         parent,\n\
         kind: el.kind(),\n\
         is_token: matches!(el, NodeOrToken::Token(_)),\n\
         range: el.text_range(),\n\
         }};\n\
         match el {{\n{node_arm}{token_arm}}}\n\
         }}\n\
         }}\n\n\
         impl {node} {{\n\
         /// Returns all direct child nodes and tokens in source order. Skips\n\
         /// trivia such as whitespace and comments. Includes zero-width tokens.\n\
         ///\n\
         /// To select a version-specific syntax tree API for the whole file,\n\
         /// use [`Parse::view`](crate::parser::Parse::view).\n\
         ///\n\
         /// # Errors\n\
         ///\n\
         /// Returns [`UnexpectedChild`] at the first child that doesn't match\n\
         /// any variant of [`{child}`].\n\
         pub fn view(&self) -> Result<Vec<{child}>, UnexpectedChild> {{\n\
         #[cfg(feature = \"accessor-trace\")]\n\
         let viewing = crate::syntax::accessor_trace::viewing();\n\
         let parent = self.0.kind();\n\
         let children: Result<Vec<{child}>, UnexpectedChild> = self.0\n\
         .children_with_tokens()\n\
         .filter(|el| !el.kind().is_trivia())\n\
         .map(|el| {child}::classify(parent, el))\n\
         .collect();\n\
         #[cfg(feature = \"accessor-trace\")]\n\
         {{\n\
         drop(viewing);\n\
         crate::syntax::accessor_trace::view_ran(&self.0, children.is_ok());\n\
         }}\n\
         children\n\
         }}\n\
         }}\n\n",
    ));
}

/// Generates the expected child kinds and a helper that runs the appropriate
/// `view()` method for the `view-reference` tests.
fn write_reference_table(out: &mut String) {
    let mut table = String::new();
    let mut arms = String::new();
    for view in VIEWS {
        let declared: Vec<String> = declared_children(view)
            .iter()
            .map(|(k, is_token, tag)| format!("(SyntaxKind::{k}, {is_token}, \"{tag}\")"))
            .collect();
        let viewed = find_node_type(view.node).expect("check verified the parent node type");
        for kind in node_kinds(viewed) {
            table.push_str(&format!(
                "(SyntaxKind::{kind}, &[{}]),\n",
                declared.join(", ")
            ));
            arms.push_str(&format!(
                "SyntaxKind::{kind} => Some({node}::cast(node.clone()).expect(\"a `{node}` casts from `{kind}`\").view().map(|children| children.iter().map(|c| (c.element(), c.tag())).collect())),\n",
                node = view.node
            ));
        }
    }
    out.push_str(&format!(
        "/// Each parent kind paired with the children its view recognises.\n\
         /// A child entry gives the kind, whether it's a token and the tag\n\
         /// the view should return.\n\
         #[cfg_attr(not(any(test, feature = \"view-reference\")), allow(dead_code))]\n\
         #[allow(clippy::type_complexity)]\n\
         pub(crate) const VIEWED: &[(SyntaxKind, &[(SyntaxKind, bool, &str)])] = &[\n{table}];\n\n\
         /// Runs `view()` and pairs each child with its variant tag. Returns\n\
         /// `None` if this node type has no view.\n\
         #[cfg_attr(not(any(test, feature = \"view-reference\")), allow(dead_code))]\n\
         #[allow(clippy::type_complexity)]\n\
         pub(crate) fn view_of(node: &SyntaxNode) -> Option<Result<Vec<(SyntaxElement, &'static str)>, UnexpectedChild>> {{\n\
         match node.kind() {{\n{arms}_ => None,\n}}\n\
         }}\n"
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_declared_views_pass_validation() {
        check(VIEWS).unwrap_or_else(|e| panic!("{}", e.join("\n")));
    }

    #[test]
    fn each_node_type_is_imported_from_its_own_module() {
        let view = View {
            node: "IdentExpr",
            reader: "",
            children: &["NamedPat", "LongIdentType", "LongIdent"],
            never: &[],
            tokens: &[],
        };
        assert_eq!(
            imports(std::slice::from_ref(&view)),
            "use super::union_exprs::{IdentExpr};\n\
             use super::union_pats::{NamedPat};\n\
             use super::union_standalone::{LongIdent};\n\
             use super::union_types::{LongIdentType};\n"
        );
    }

    #[test]
    fn invalid_views_report_which_declaration_is_wrong() {
        let cases: &[(&str, View)] = &[
            (
                "unknown parent node type `NoSuchNode`",
                View {
                    node: "NoSuchNode",
                    reader: "",
                    children: &[],
                    never: &[],
                    tokens: &[],
                },
            ),
            (
                "unknown child node type `NoSuchChild`",
                View {
                    node: "LongIdent",
                    reader: "",
                    children: &["NoSuchChild"],
                    never: &[],
                    tokens: &[],
                },
            ),
            (
                "a dispatch enum",
                View {
                    node: "LongIdentPat",
                    reader: "",
                    children: &["Pat"],
                    never: &[],
                    tokens: &[],
                },
            ),
            (
                // `AppExpr` casts from `APP_EXPR` and `INFIX_APP_EXPR`.
                "requires one syntax kind per child node type",
                View {
                    node: "ParenExpr",
                    reader: "",
                    children: &["AppExpr"],
                    never: &[],
                    tokens: &[],
                },
            ),
            (
                "in two variants",
                View {
                    node: "LongIdent",
                    reader: "",
                    children: &[],
                    never: &[],
                    tokens: &[("Dot", "DOT_TOK"), ("Again", "DOT_TOK")],
                },
            ),
            (
                "two variants named `ActivePatName`",
                View {
                    node: "LongIdent",
                    reader: "",
                    children: &["ActivePatName", "ActivePatName"],
                    never: &[],
                    tokens: &[],
                },
            ),
            (
                "`Pat` has a variant `MeasureLitPat`",
                View {
                    node: "LongIdentPat",
                    reader: "",
                    children: &["ConstPat"],
                    never: &["OrPat"],
                    tokens: &[],
                },
            ),
            (
                "both lists `ConstPat` as a child and says it never is one",
                View {
                    node: "LongIdentPat",
                    reader: "",
                    children: &["ConstPat"],
                    never: &["ConstPat"],
                    tokens: &[],
                },
            ),
            (
                "says that `NoSuchChild` is never a child, but no dispatch enum",
                View {
                    node: "LongIdentPat",
                    reader: "",
                    children: &["ConstPat"],
                    never: &["NoSuchChild"],
                    tokens: &[],
                },
            ),
            (
                "two token variants",
                View {
                    node: "LongIdent",
                    reader: "",
                    children: &[],
                    never: &[],
                    tokens: &[("Dot", "DOT_TOK"), ("Dot", "IDENT_TOK")],
                },
            ),
        ];
        for (expected, view) in cases {
            let errors = check(std::slice::from_ref(view)).expect_err(expected);
            assert!(
                errors.iter().any(|e| e.contains(expected)),
                "expected an error naming {expected:?}, got {errors:?}"
            );
        }
        let twice = [
            View {
                node: "LongIdent",
                reader: "",
                children: &[],
                never: &[],
                tokens: &[],
            },
            View {
                node: "LongIdent",
                reader: "",
                children: &[],
                never: &[],
                tokens: &[],
            },
        ];
        let errors = check(&twice).expect_err("two views");
        assert!(errors.iter().any(|e| e.contains("two views")), "{errors:?}");
    }
}
