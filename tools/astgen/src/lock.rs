//! Read and write the lock files in `crates/cst/facades`. Each file lists
//! the types and methods available through one syntax tree API.
//!
//! Suppose you want to read the expression inside parentheses in an F# 11
//! file. You can call `ParenExpr::inner`. Here is the corresponding record
//! in `v11.lock`, with tabs expanded for readability.
//!
//! ```text
//! accessor    ParenExpr    inner    option enum Expr    union.inner
//! ```
//!
//! The method returns `Option<Expr>`. The last field, called the *delegate*,
//! tells astgen to call the union's `inner` method and convert its result to
//! the F# 11 types. If you rename the union method, update the delegate so
//! F# 11 callers can keep using `inner`. The union's own lock omits this field.
//!
//! ## File format
//!
//! Each record starts with a tag. Separate fields with tabs, and put each
//! record on its own line. Lines starting with `#` are comments.
//!
//! | Tag | Fields after the tag | What the record declares |
//! |-----|----------------------|--------------------------|
//! | `alias-of` | module | Reuse the API of an earlier version |
//! | `node` | node type, `SyntaxKind` | One syntax kind the node accepts |
//! | `enum` | enum, variant, node type | A dispatch enum variant that wraps a node |
//! | `value` | enum, variant, payload | A value enum variant and its fields |
//! | `derive` | value enum, trait | A trait the enum derives |
//! | `accessor` | node type, method, shape, optional delegate | A public method on a node |
//!
//! A [`Shape`] describes a Rust type. A [`Payload`] describes
//! all the fields of one variant. Use `unit` for a variant with no fields,
//! `(token)` for one positional token, or names and shapes for named
//! fields, as in `{expr = enum Expr, qualifier = option token}`.
//!
//! Records follow the order of the tags above. Within each group, sort by
//! the fields of [`Line`] in declaration order. An alias has just one record.
//! For example, `v10.lock` contains `alias-of` followed by a tab and `v9`.
//!
//! Use [`parse`] to read the records, then [`Lock::check`] to check that
//! they agree. Call [`freeze_epoch`] separately to read the publication
//! information in the comments. See `docs/ast-versioning-plan.md` (D6)
//! for the changes allowed after publication.

use std::collections::{BTreeMap, BTreeSet};

use crate::shape::{Cursor, Names, Shape, Tok, parse_shape, parse_shape_at, tokenize};

/// The fields of a variant in a value enum.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Payload {
    /// A variant with no fields, as in `Variant`.
    Unit,
    /// Positional fields, as in `Variant(A, B)`.
    Tuple(Vec<Shape>),
    /// Named fields in declaration order, as in `Variant { a: A, b: B }`.
    Named(Vec<(String, Shape)>),
}

impl Payload {
    fn render(&self) -> String {
        match self {
            Payload::Unit => "unit".to_string(),
            Payload::Tuple(shapes) => {
                let parts: Vec<String> = shapes.iter().map(Shape::render).collect();
                format!("({})", parts.join(", "))
            }
            Payload::Named(fields) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(name, shape)| format!("{name} = {}", shape.render()))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
    }

    fn parse(text: &str) -> Result<Payload, String> {
        let mut cur = Cursor {
            toks: tokenize(text)?,
            pos: 0,
        };
        let payload = match cur.next()? {
            Tok::Word("unit") => Payload::Unit,
            Tok::Punct('(') => {
                let mut shapes = vec![parse_shape_at(&mut cur)?];
                while cur.peek() == Some(Tok::Punct(',')) {
                    cur.next()?;
                    shapes.push(parse_shape_at(&mut cur)?);
                }
                cur.punct(')')?;
                Payload::Tuple(shapes)
            }
            Tok::Punct('{') => {
                let mut fields = Vec::new();
                loop {
                    let name = field_name(cur.word()?)?;
                    cur.punct('=')?;
                    fields.push((name, parse_shape_at(&mut cur)?));
                    match cur.next()? {
                        Tok::Punct(',') => {}
                        Tok::Punct('}') => break,
                        other => return Err(format!("expected ',' or '}}', found {other:?}")),
                    }
                }
                Payload::Named(fields)
            }
            other => {
                return Err(format!(
                    "expected `unit`, `(` or `{{` at the start of a payload, found {other:?}"
                ));
            }
        };
        if !cur.at_end() {
            return Err(format!("trailing text after the payload in {text:?}"));
        }
        Ok(payload)
    }

    fn shapes(&self) -> Vec<&Shape> {
        match self {
            Payload::Unit => Vec::new(),
            Payload::Tuple(shapes) => shapes.iter().collect(),
            Payload::Named(fields) => fields.iter().map(|(_, s)| s).collect(),
        }
    }
}

/// One record in a lock file. The order of the variants determines the
/// order of the sections in the file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Line {
    /// This version re-exports the syntax tree API of `target`.
    AliasOf { target: String },
    /// The node type `node` accepts syntax nodes of kind `kind`.
    Node { node: String, kind: String },
    /// A variant of a dispatch enum, such as `Expr::Paren(ParenExpr)`.
    Enum {
        name: String,
        variant: String,
        node: String,
    },
    /// A variant of a value enum, such as `TupleSegment::Star(SyntaxToken)`.
    Value {
        name: String,
        variant: String,
        payload: Payload,
    },
    /// A trait derived by a value enum, such as `Clone` on `TupleSegment`.
    Derive { name: String, trait_: String },
    /// A public method on `owner` with return type `shape`. In a version's
    /// lock, `delegate` names the method to call on the union node.
    Accessor {
        owner: String,
        name: String,
        shape: Shape,
        delegate: Option<String>,
    },
}

impl Line {
    /// Formats one tab-separated record without a trailing newline.
    pub fn render(&self) -> String {
        match self {
            Line::AliasOf { target } => format!("alias-of\t{target}"),
            Line::Node { node, kind } => format!("node\t{node}\t{kind}"),
            Line::Enum {
                name,
                variant,
                node,
            } => format!("enum\t{name}\t{variant}\t{node}"),
            Line::Value {
                name,
                variant,
                payload,
            } => format!("value\t{name}\t{variant}\t{}", payload.render()),
            Line::Derive { name, trait_ } => format!("derive\t{name}\t{trait_}"),
            Line::Accessor {
                owner,
                name,
                shape,
                delegate,
            } => {
                let mut out = format!("accessor\t{owner}\t{name}\t{}", shape.render());
                if let Some(delegate) = delegate {
                    out.push_str(&format!("\tunion.{delegate}"));
                }
                out
            }
        }
    }

    fn parse(text: &str) -> Result<Line, String> {
        let fields: Vec<&str> = text.split('\t').collect();
        let ty = |s: &str| type_name(s);
        match fields[..] {
            ["alias-of", target] => Ok(Line::AliasOf {
                target: module_name(target)?,
            }),
            ["node", node, kind] => Ok(Line::Node {
                node: ty(node)?,
                kind: kind_name(kind)?,
            }),
            ["enum", name, variant, node] => Ok(Line::Enum {
                name: ty(name)?,
                variant: ty(variant)?,
                node: ty(node)?,
            }),
            ["value", name, variant, payload] => Ok(Line::Value {
                name: ty(name)?,
                variant: ty(variant)?,
                payload: Payload::parse(payload)?,
            }),
            ["derive", name, trait_] => Ok(Line::Derive {
                name: ty(name)?,
                trait_: ty(trait_)?,
            }),
            ["accessor", owner, name, shape] => Ok(Line::Accessor {
                owner: ty(owner)?,
                name: field_name(name)?,
                shape: parse_shape(shape)?,
                delegate: None,
            }),
            ["accessor", owner, name, shape, delegate] => Ok(Line::Accessor {
                owner: ty(owner)?,
                name: field_name(name)?,
                shape: parse_shape(shape)?,
                delegate: Some(field_name(delegate.strip_prefix("union.").ok_or_else(
                    || {
                        format!(
                            "expected a delegate of the form `union.<method>`, found {delegate:?}"
                        )
                    },
                )?)?),
            }),
            _ => Err("unknown tag or wrong number of tab-separated fields".to_string()),
        }
    }
}

fn check_word(
    text: &str,
    first: fn(char) -> bool,
    rest: fn(char) -> bool,
    what: &str,
) -> Result<String, String> {
    let mut chars = text.chars();
    if chars.next().is_some_and(first) && chars.all(rest) {
        Ok(text.to_string())
    } else {
        Err(format!("{text:?} is not {what}"))
    }
}

/// `CamelCase` Rust type or variant name.
fn type_name(text: &str) -> Result<String, String> {
    check_word(
        text,
        |c| c.is_ascii_uppercase(),
        |c| c.is_ascii_alphanumeric(),
        "a type name",
    )
}

/// `snake_case` method or field name.
fn field_name(text: &str) -> Result<String, String> {
    check_word(
        text,
        |c| c.is_ascii_lowercase() || c == '_',
        |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_',
        "a method or field name",
    )
}

/// A facade module name such as `v4_6`, `v10` or `preview`.
fn module_name(text: &str) -> Result<String, String> {
    check_word(
        text,
        |c| c.is_ascii_lowercase(),
        |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_',
        "a facade module name",
    )
}

/// A `SyntaxKind` name such as `PAREN_EXPR`.
fn kind_name(text: &str) -> Result<String, String> {
    check_word(
        text,
        |c| c.is_ascii_uppercase(),
        |c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_',
        "a SyntaxKind name",
    )
}

/// The declarations in a lock file. Comments, including the freeze epoch,
/// do not affect equality.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lock {
    pub lines: BTreeSet<Line>,
}

/// Formats a generated lock file with a header naming the facade.
pub fn render(facade: &str, lock: &Lock) -> String {
    let mut out = format!(
        "# The `{facade}` typed facade's surface, one fact per line; the format is \
         documented in\n\
         # `tools/astgen/src/lock.rs`. GENERATED by `tools/astgen`: regenerate with\n\
         # `cargo run -p borzoi-astgen --example generate`.\n"
    );
    for line in &lock.lines {
        out.push_str(&line.render());
        out.push('\n');
    }
    out
}

/// The prefix for the freeze epoch in a lock file (`# freeze-epoch: 1`)
/// or a consumer fixture (`//! freeze-epoch: 1`). The CI check in
/// `tools/ci/facade-lock-check.sh` also reads these comments.
pub const EPOCH_MARK: &str = "freeze-epoch: ";

/// Formats a lock file for publication. The header records the freeze
/// epoch and explains which changes are allowed after publication.
pub fn render_published(facade: &str, lock: &Lock, epoch: u32) -> String {
    let records = render(facade, lock);
    let body = records
        .lines()
        .skip_while(|l| l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect::<String>();
    format!(
        "# The `{facade}` typed facade's surface, one fact per line; the format is \
         documented in\n\
         # `tools/astgen/src/lock.rs`. PUBLISHED: `tools/astgen` generates the facade from \
         this\n\
         # lock and never writes it. It may change only by added `accessor`, `node` and\n\
         # `derive` lines (`tools/ci/facade-lock-check.sh`); see \"Publishing a facade\" in\n\
         # `docs/ast-versioning-plan.md`.\n\
         # {EPOCH_MARK}{epoch}\n\
         {body}"
    )
}

/// Reads the number in a `# freeze-epoch: N` comment. Returns `None` if
/// the file has no comment with the [`EPOCH_MARK`] prefix.
///
/// # Errors
///
/// Returns an error if the prefix appears in more than one comment or
/// the number after it cannot be parsed as a `u32`.
pub fn freeze_epoch(text: &str) -> Result<Option<u32>, String> {
    let mut epoch = None;
    for line in text.lines() {
        let Some(rest) = line
            .strip_prefix('#')
            .map(str::trim_start)
            .and_then(|l| l.strip_prefix(EPOCH_MARK))
        else {
            continue;
        };
        let n: u32 = rest
            .parse()
            .map_err(|_| format!("expected an unsigned 32-bit freeze epoch in {line:?}"))?;
        if epoch.replace(n).is_some() {
            return Err("the lock has more than one freeze-epoch comment".to_string());
        }
    }
    Ok(epoch)
}

/// Reads the records in a lock file, skipping comments. To check the
/// declarations against each other, call [`Lock::check`] on the result.
///
/// # Errors
///
/// Reports the first malformed, duplicate or out-of-order record and
/// its line number. Even the spacing within a field must match the
/// format produced by [`Line::render`].
pub fn parse(text: &str) -> Result<Lock, String> {
    let mut lines = BTreeSet::new();
    let mut previous: Option<Line> = None;
    for (number, raw) in text.lines().enumerate() {
        let number = number + 1;
        if raw.starts_with('#') {
            continue;
        }
        let line = Line::parse(raw).map_err(|e| format!("line {number}: {e}: {raw:?}"))?;
        if line.render() != raw {
            return Err(format!(
                "line {number} has the wrong format. Expected {:?}, found {raw:?}",
                line.render()
            ));
        }
        if previous.as_ref().is_some_and(|p| *p >= line) {
            return Err(format!(
                "line {number} is out of order or repeated: {raw:?}"
            ));
        }
        previous = Some(line.clone());
        lines.insert(line);
    }
    Ok(Lock { lines })
}

impl Lock {
    /// Lists the node types, dispatch enums and value enums declared here.
    /// An alias declares no types of its own.
    pub fn names(&self) -> Names {
        let mut names = Names::default();
        for line in &self.lines {
            match line {
                Line::Node { node, .. } => {
                    names.nodes.insert(node.clone());
                }
                Line::Enum { name, .. } => {
                    names.enums.insert(name.clone());
                }
                Line::Value { name, .. } => {
                    names.values.insert(name.clone());
                }
                Line::AliasOf { .. } | Line::Derive { .. } | Line::Accessor { .. } => {}
            }
        }
        names
    }

    /// Returns the module named by an `alias-of` record, if present.
    pub fn alias_of(&self) -> Option<&str> {
        self.lines.iter().find_map(|line| match line {
            Line::AliasOf { target } => Some(target.as_str()),
            _ => None,
        })
    }

    /// Reports conflicts and missing declarations in this lock. An empty
    /// list means the records satisfy all the following rules.
    ///
    /// - An alias has exactly one record.
    /// - Node types, dispatch enums and value enums have distinct names.
    ///   Each syntax kind belongs to at most one node type.
    /// - Each enum declares each variant once. Dispatch variants must
    ///   refer to declared node types. Only value enums can list derives.
    /// - Each accessor belongs to a declared node type and has a unique
    ///   name on that type. Either every accessor has a delegate or none do.
    /// - The lock must declare each node type and enum used in an
    ///   accessor's return type or a variant's fields.
    pub fn check(&self) -> Vec<String> {
        let names = self.names();
        let mut errors = Vec::new();
        if self.alias_of().is_some() && self.lines.len() > 1 {
            errors.push("`alias-of` must be the only record in the lock".to_string());
        }
        let delegated: BTreeSet<bool> = self
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Accessor { delegate, .. } => Some(delegate.is_some()),
                _ => None,
            })
            .collect();
        if delegated.len() > 1 {
            errors.push(
                "either all accessors must specify a delegate or none of them can".to_string(),
            );
        }
        for (a, b, set_a, set_b) in [
            ("node", "dispatch enum", &names.nodes, &names.enums),
            ("node", "value enum", &names.nodes, &names.values),
            ("dispatch enum", "value enum", &names.enums, &names.values),
        ] {
            for name in set_a.intersection(set_b) {
                errors.push(format!("`{name}` is both a {a} and a {b}"));
            }
        }
        let mut kind_owner: BTreeMap<&str, &str> = BTreeMap::new();
        let mut enum_variants: BTreeMap<(&str, &str), &str> = BTreeMap::new();
        let mut value_variants: BTreeSet<(&str, &str)> = BTreeSet::new();
        let mut accessors: BTreeSet<(&str, &str)> = BTreeSet::new();
        let resolve = |shape: &Shape, what: String, errors: &mut Vec<String>| {
            if !names.resolves(shape) {
                errors.push(format!(
                    "{what} names an undeclared type: {}",
                    shape.render()
                ));
            }
        };
        for line in &self.lines {
            match line {
                Line::AliasOf { .. } => {}
                Line::Node { node, kind } => {
                    if let Some(other) = kind_owner.insert(kind, node) {
                        errors.push(format!(
                            "both `{other}` and `{node}` accept syntax kind `{kind}`"
                        ));
                    }
                }
                Line::Enum {
                    name,
                    variant,
                    node,
                } => {
                    if enum_variants.insert((name, variant), node).is_some() {
                        errors.push(format!("`{name}::{variant}` is declared twice"));
                    }
                    if !names.nodes.contains(node) {
                        errors.push(format!(
                            "`{name}::{variant}` refers to undeclared node type `{node}`"
                        ));
                    }
                }
                Line::Value {
                    name,
                    variant,
                    payload,
                } => {
                    if !value_variants.insert((name, variant)) {
                        errors.push(format!("`{name}::{variant}` is declared twice"));
                    }
                    for shape in payload.shapes() {
                        resolve(shape, format!("`{name}::{variant}`"), &mut errors);
                    }
                }
                Line::Derive { name, trait_ } => {
                    if !names.values.contains(name) {
                        errors.push(format!("`{name}` derives `{trait_}`, but only value enums may have `derive` records"));
                    }
                }
                Line::Accessor {
                    owner, name, shape, ..
                } => {
                    if !accessors.insert((owner, name)) {
                        errors.push(format!("accessor `{owner}::{name}` is declared twice"));
                    }
                    if !names.nodes.contains(owner) {
                        errors.push(format!(
                            "accessor `{owner}::{name}` requires a node type named `{owner}`"
                        ));
                    }
                    resolve(shape, format!("accessor `{owner}::{name}`"), &mut errors);
                }
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::Elem;

    fn sample() -> Lock {
        let s = String::from;
        Lock {
            lines: [
                Line::Node {
                    node: s("AppExpr"),
                    kind: s("APP_EXPR"),
                },
                Line::Node {
                    node: s("AppExpr"),
                    kind: s("INFIX_APP_EXPR"),
                },
                Line::Enum {
                    name: s("Expr"),
                    variant: s("App"),
                    node: s("AppExpr"),
                },
                Line::Value {
                    name: s("Part"),
                    variant: s("Fill"),
                    payload: Payload::Named(vec![
                        (s("expr"), Shape::One(Elem::Enum(s("Expr")))),
                        (s("qualifier"), Shape::Option(Elem::Token)),
                    ]),
                },
                Line::Value {
                    name: s("Part"),
                    variant: s("Text"),
                    payload: Payload::Tuple(vec![Shape::One(Elem::Token)]),
                },
                Line::Value {
                    name: s("Part"),
                    variant: s("Empty"),
                    payload: Payload::Unit,
                },
                Line::Derive {
                    name: s("Part"),
                    trait_: s("Clone"),
                },
                Line::Accessor {
                    owner: s("AppExpr"),
                    name: s("func"),
                    shape: Shape::Option(Elem::Enum(s("Expr"))),
                    delegate: None,
                },
                Line::Accessor {
                    owner: s("AppExpr"),
                    name: s("parts"),
                    shape: Shape::Vec(Elem::Value(s("Part"))),
                    delegate: None,
                },
                Line::Accessor {
                    owner: s("AppExpr"),
                    name: s("op_name"),
                    shape: Shape::Option(Elem::Tuple(vec![Elem::StaticStr, Elem::TextRange])),
                    delegate: None,
                },
            ]
            .into(),
        }
    }

    #[test]
    fn parsing_and_rendering_preserve_the_lock_and_its_text() {
        let lock = sample();
        assert!(lock.check().is_empty(), "{:#?}", lock.check());
        let text = render("test", &lock);
        assert_eq!(parse(&text).unwrap(), lock);
        assert_eq!(render("test", &parse(&text).unwrap()), text);
    }

    #[test]
    fn parse_rejects_duplicate_and_out_of_order_records() {
        let text = render("test", &sample());
        let records: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        let mut swapped = records.clone();
        swapped.swap(0, 1);
        assert!(parse(&swapped.join("\n")).is_err());
        let mut repeated = records.clone();
        repeated.insert(1, records[0]);
        assert!(parse(&repeated.join("\n")).is_err());
    }

    #[test]
    fn parse_rejects_malformed_records() {
        for text in [
            "node\tAppExpr",
            "node\tAppExpr\tapp_expr",
            "nodes\tAppExpr\tAPP_EXPR",
            "enum\tExpr\tApp",
            "value\tPart\tFill\t{expr = enum Expr",
            "value\tPart\tFill\t()",
            "accessor\tAppExpr\tFunc\tbool",
            "accessor\tAppExpr\tfunc\tstring",
            "accessor\tAppExpr\tfunc\toption  token",
            "accessor AppExpr func bool",
        ] {
            assert!(parse(text).is_err(), "{text:?} parsed");
        }
    }

    #[test]
    fn check_reports_multiple_conflicts_and_missing_types_together() {
        let s = String::from;
        let mut lock = sample();
        lock.lines.insert(Line::Node {
            node: s("OtherExpr"),
            kind: s("APP_EXPR"),
        });
        lock.lines.insert(Line::Enum {
            name: s("Expr"),
            variant: s("App"),
            node: s("OtherExpr"),
        });
        lock.lines.insert(Line::Accessor {
            owner: s("Expr"),
            name: s("x"),
            shape: Shape::One(Elem::Node(s("Missing"))),
            delegate: None,
        });
        lock.lines.insert(Line::Derive {
            name: s("Expr"),
            trait_: s("Copy"),
        });
        let errors = lock.check().join("\n");
        for needle in [
            "both `AppExpr` and `OtherExpr` accept syntax kind `APP_EXPR`",
            "`Expr::App` is declared twice",
            "accessor `Expr::x` requires a node type named `Expr`",
            "names an undeclared type",
            "`Expr` derives `Copy`",
        ] {
            assert!(errors.contains(needle), "missing {needle:?} in:\n{errors}");
        }
    }
}
