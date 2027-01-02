//! The comments in a schema of the syntax wire, which say what each node and field is.
//!
//! A node's is the doc comment of its syntax kind in `kinds.rs`, and a field's is that of its
//! accessor in `union.rs`, with Rust's links as plain names. An author of a generator who doesn't
//! read Rust has only the schema to learn them from.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use crate::accessors::{UNION_SOURCE, read_docs, read_variant_docs};

const KINDS_SOURCE: &str = include_str!("../../../crates/cst/src/syntax/kinds.rs");

/// The optional fields that no file lacks, as `Node.field`, of the corpus and the fixtures of
/// `syntax_wire::written`, which holds the list to them.
const ALWAYS_SEEN: &str = include_str!("../../../crates/syntax-wire/always-seen.txt");

/// A paragraph that starts like this is for the users of `borzoi-cst`. A file with an error has no
/// wire.
const OF_ERRORS: &str = "If the file has an error,";

static KIND_DOCS: LazyLock<BTreeMap<String, String>> =
    LazyLock::new(|| read_variant_docs(KINDS_SOURCE).unwrap_or_else(|e| panic!("{e}")));

static ACCESSOR_DOCS: LazyLock<BTreeMap<(String, String), String>> =
    LazyLock::new(|| read_docs(UNION_SOURCE).unwrap_or_else(|e| panic!("{e}")));

/// The syntax kind's doc comment. A paragraph is one line.
pub fn of_kind(kind: &str) -> Result<&'static str, String> {
    let doc = KIND_DOCS.get(kind).filter(|doc| !doc.is_empty());
    let missing = || format!("`SyntaxKind::{kind}` has no doc comment");
    Ok(doc.ok_or_else(missing)?)
}

/// The accessor's doc comment. A paragraph is one line.
pub fn of_accessor(owner: &str, method: &str) -> Result<&'static str, String> {
    let doc = ACCESSOR_DOCS.get(&(owner.to_string(), method.to_string()));
    let missing = || format!("`{owner}::{method}` has no doc comment");
    Ok(doc.filter(|doc| !doc.is_empty()).ok_or_else(missing)?)
}

/// What the schema says of the node `name`. `known` has the names that the schema has: `Node`,
/// `Node.field`, `Enum` and `Enum.Variant`.
pub fn of_node(known: &BTreeSet<String>, name: &str, doc: &str) -> Result<String, String> {
    Ok(wrapped("  -- ", "  -- ", &plain(known, name, doc)?))
}

/// What the schema says of `owner`'s field `name`. `known` is as in [`of_node`].
pub fn of_field(
    known: &BTreeSet<String>,
    owner: &str,
    name: &str,
    doc: &str,
) -> Result<String, String> {
    let path = format!("{owner}.{name}");
    let is_seen = ALWAYS_SEEN.lines().any(|line| line == path);
    let seen = if is_seen { " (always seen)" } else { "" };
    let text = plain(known, owner, doc)?;
    let text = format!("{name}{seen}: {text}");
    Ok(wrapped("  --   ", "  --     ", &text))
}

/// `doc`, a comment on `owner` or a part of it, for somebody who doesn't read Rust. A sentence with
/// a link to what the schema doesn't have, such as a field that only a later version has, is left
/// out.
fn plain(known: &BTreeSet<String>, owner: &str, doc: &str) -> Result<String, String> {
    let paragraphs = doc.lines().filter(|line| !line.starts_with(OF_ERRORS));
    let sentences = paragraphs.flat_map(|paragraph| paragraph.split_inclusive(". "));
    let sentences = sentences.filter_map(|sentence| {
        let sentence = without_links(known, owner, sentence.trim())?;
        // A field doesn't return anything.
        Some(match sentence.strip_prefix("Returns ") {
            Some(rest) => format!("It is {rest}"),
            None => sentence,
        })
    });
    let text = sentences.collect::<Vec<_>>().join(" ");
    match text.is_empty() {
        true => Err(format!("nothing is left of a comment on `{owner}`: {doc}")),
        false => Ok(text),
    }
}

/// `text` with `` `ty` `` for ``[`Self::ty`]`` and `` `Binding.doc` `` for ``[`Binding::doc`]``, or
/// `None` if one of its links is to something that the schema doesn't have.
fn without_links(known: &BTreeSet<String>, owner: &str, text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("[`") {
        // In `` `[` ``, the bracket is code.
        if before.ends_with('`') {
            out.push_str(&format!("{before}[`"));
            rest = after;
            continue;
        }
        let (link, after) = after.split_once("`]").expect("a link ends");
        let path = link
            .replace("Self::", &format!("{owner}::"))
            .replace("::", ".");
        if !known.contains(&path) {
            return None;
        }
        let own = path.strip_prefix(owner).and_then(|p| p.strip_prefix('.'));
        out.push_str(&format!("{before}`{}`", own.unwrap_or(&path)));
        rest = after;
    }
    Some(out + rest)
}

/// `text` as lines, of which the first starts with `first` and the others with `rest`.
fn wrapped(first: &str, rest: &str, text: &str) -> String {
    const WIDTH: usize = 100;
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= WIDTH => {
                line.push_str(&format!(" {word}"));
            }
            Some(_) => lines.push(format!("{rest}{word}")),
            None => lines.push(format!("{first}{word}")),
        }
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}
