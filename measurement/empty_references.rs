//! A measurement, not a gate: what find-references answers, asked without
//! the declaration, from the declaration of every project symbol FCS
//! records a declaration of, split by whether FCS reports a use of it.
//!
//! Run by setting `BORZOI_MEASURE_EMPTY_REFERENCES` to a file, to which one
//! tab-separated line per declaration asked is appended:
//! `project, file, start, name, FCS kind, used|unused, outcome, detail`.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi::handlers::references::{UNIDENTIFIED, UsesUnknown};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_sema::FcsRange as _;
use serde_json::{Value, json};

use super::{Probe, contested, probe_byte};
use crate::lsp_client::{LspClient, file_uri};
use crate::utf16::{line_starts, position_of};
use crate::{FileUses, UseDecl};

/// The refusals of find-references with a fixed sentence, by name.
fn fixed_reasons() -> Vec<(&'static str, String)> {
    [
        ("no name", UsesUnknown::NoName),
        ("no text", UsesUnknown::NoText),
        ("undecided defines", UsesUnknown::UndecidedDefines),
        ("not analysed", UsesUnknown::NotAnalysed),
        ("possible label", UsesUnknown::PossibleLabel),
        ("one file searched", UsesUnknown::OneFileSearched),
        ("unsearchable name", UsesUnknown::UnsearchableName),
    ]
    .into_iter()
    .map(|(name, why)| (name, why.refusal()))
    .collect()
}

const UNDECIDED_PREFIX: &str = "Find-references found no use, but it couldn't tell whether the name at ";

/// Measure one project. `fcs` is every file FCS reported on, errors or not;
/// a declaration is asked only in a source the server answers as this
/// project's (`owned`) and that FCS checked without an error.
pub fn measure(
    out: &Path,
    project: &Path,
    paths: &[PathBuf],
    texts: &[Arc<str>],
    owned: &[bool],
    fcs: &[FileUses],
    start_server: &dyn Fn() -> LspClient,
) {
    let key = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let index_of = |p: &Path| paths.iter().position(|q| key(q) == key(p));
    // Every symbol FCS reports a use of, by its declaration site.
    let used: HashSet<(PathBuf, usize, usize)> = fcs
        .iter()
        .flat_map(|f| &f.uses)
        .filter(|u| !u.is_from_definition && !u.is_compiler_generated && u.start < u.end)
        .filter_map(|u| match &u.decl {
            UseDecl::InProject(d) => Some((key(&d.file), d.start, d.end)),
            _ => None,
        })
        .collect();
    // A symbol a signature file declares has a second declaration, its
    // implementation's, and FCS keys a use by one or the other (a later
    // file's use by the signature's). The two are linked here by the
    // implementation file's stem, the name and FCS's kind: an approximation,
    // which two same-named, same-kind declarations in one pair of files
    // would confuse.
    let mut signature_of: std::collections::HashMap<(PathBuf, String, String), (PathBuf, usize, usize)> =
        std::collections::HashMap::new();
    for f in fcs.iter().filter(|f| f.path.extension().is_some_and(|e| e == "fsi")) {
        for u in f.uses.iter().filter(|u| u.is_from_definition) {
            if let UseDecl::InProject(d) = &u.decl
                && key(&d.file) == key(&f.path)
                && (d.start, d.end) == (u.start, u.end)
            {
                signature_of.insert(
                    (
                        key(&f.path).with_extension("fs"),
                        u.name.clone(),
                        u.symbol_kind.clone().unwrap_or_default(),
                    ),
                    (key(&d.file), d.start, d.end),
                );
            }
        }
    }
    let mut client = start_server();
    for (path, text) in paths.iter().zip(texts) {
        client.open(path, text);
    }
    let reasons = fixed_reasons();
    let mut lines = Vec::new();
    let mut asked: HashSet<(PathBuf, usize, usize)> = HashSet::new();
    // Each symbol is asked from a definition in an implementation file where
    // it has one (FCS puts the declaration of a symbol a signature file
    // declares in the signature file), and from its signature otherwise: the
    // implementation files go first.
    let mut order: Vec<&FileUses> = fcs.iter().collect();
    order.sort_by_key(|f| f.path.extension().is_some_and(|e| e == "fsi"));
    for file in order {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        if !owned[fi] || file.has_error_diagnostics() {
            continue;
        }
        let text = &texts[fi];
        let starts = line_starts(text);
        for u in &file.uses {
            if !u.is_from_definition || u.is_compiler_generated || u.start >= u.end {
                continue;
            }
            let UseDecl::InProject(d) = &u.decl else {
                continue;
            };
            // A definition of the symbol, once per symbol: its declaration,
            // or an implementation of what a signature declares.
            let is_declaration =
                key(&d.file) == key(&file.path) && (d.start, d.end) == (u.start, u.end);
            let implements_signature = d.file.extension().is_some_and(|e| e == "fsi")
                && file.path.extension().is_some_and(|e| e == "fs")
                && text.get(u.start..u.end) == Some(u.name.as_str());
            if !is_declaration && !implements_signature {
                continue;
            }
            let site = (key(&d.file), d.start, d.end);
            let signature = signature_of
                .get(&(
                    key(&file.path),
                    u.name.clone(),
                    u.symbol_kind.clone().unwrap_or_default(),
                ))
                .cloned();
            if !asked.insert(site.clone()) {
                continue;
            }
            if let Some(signature) = &signature {
                asked.insert(signature.clone());
            }
            let is_used = used.contains(&site)
                || signature.as_ref().is_some_and(|s| used.contains(s));
            let Some(byte) = probe_byte(text, u, Probe::Last) else {
                continue;
            };
            if contested(file, u, byte) {
                continue;
            }
            let (line, character) = position_of(text, &starts, byte).expect("a position");
            let answer = client.request(
                "textDocument/references",
                json!({
                    "textDocument": { "uri": file_uri(&paths[fi]) },
                    "position": { "line": line, "character": character },
                    "context": { "includeDeclaration": false },
                }),
            );
            let (outcome, detail) = match answer {
                Ok(Value::Array(locations)) if locations.is_empty() => ("[]".to_string(), String::new()),
                Ok(Value::Array(locations)) => ("list".to_string(), locations.len().to_string()),
                Ok(other) => ("other".to_string(), other.to_string()),
                Err(error) => {
                    let message = error.message;
                    if message.starts_with(UNIDENTIFIED) {
                        ("unidentified".to_string(), String::new())
                    } else if let Some((name, _)) = reasons.iter().find(|(_, m)| *m == message) {
                        (name.to_string(), String::new())
                    } else if let Some(rest) = message.strip_prefix(UNDECIDED_PREFIX) {
                        let place = rest.trim_end_matches(" is one.");
                        (
                            "undecided use".to_string(),
                            undecided_detail(place, &text[u.start..u.end], paths, texts, fcs),
                        )
                    } else {
                        ("refused otherwise".to_string(), message)
                    }
                }
            };
            lines.push(format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                project.display(),
                paths[fi].display(),
                u.start,
                u.name,
                u.symbol_kind.as_deref().unwrap_or("?"),
                if is_used { "used" } else { "unused" },
                outcome,
                detail.replace(['\t', '\n'], " "),
                if signature.is_some() {
                    "has a signature"
                } else if is_declaration {
                    "declaration"
                } else {
                    "implements a signature"
                },
            ));
        }
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .expect("open the measurement file");
    for line in lines {
        writeln!(f, "{line}").expect("write the measurement");
    }
}

/// What stands at `place` (`path:line`, as the refusal names it): the first
/// token on that line the search would stop at, for the declaration spelled
/// `spelled`, and what FCS recorded there.
fn undecided_detail(
    place: &str,
    spelled: &str,
    paths: &[PathBuf],
    texts: &[Arc<str>],
    fcs: &[FileUses],
) -> String {
    let name = spelled.trim_start_matches("``").trim_end_matches("``");
    let Some((path, line)) = place.rsplit_once(':') else {
        return format!("unparsed place {place}");
    };
    let Ok(line) = line.parse::<usize>() else {
        return format!("unparsed line {place}");
    };
    let Some(fi) = paths.iter().position(|p| p.display().to_string() == path) else {
        return format!("unknown file {path}");
    };
    let text = &texts[fi];
    let starts = line_starts(text);
    let Some(&from) = starts.get(line - 1) else {
        return "line out of range".to_string();
    };
    let to = starts.get(line).copied().unwrap_or(text.len());
    let parse = if path.ends_with(".fsi") {
        borzoi_cst::parser::parse_sig(text)
    } else {
        borzoi_cst::parser::parse(text)
    };
    let file_name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tokens: Vec<_> = parse
        .root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .collect();
    for (i, token) in tokens.iter().enumerate() {
        let range = token.fcs_range();
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        if end <= from || start >= to {
            continue;
        }
        let t = token.text();
        let kind = token.kind();
        let is_name = kind == SyntaxKind::IDENT_TOK
            && t.trim_start_matches("``").trim_end_matches("``") == name;
        if !is_name && (!t.contains(name) || kind.is_trivia() || matches!(kind, SyntaxKind::STRING_LIT | SyntaxKind::CHAR_LIT | SyntaxKind::VERBATIM_STRING_LIT | SyntaxKind::TRIPLE_STRING_LIT)) {
            continue;
        }
        if !is_name {
            return format!(
                "{file_name}: token {kind:?} {:?}",
                t.chars().take(40).collect::<String>()
            );
        }
        let prev = tokens[..i]
            .iter()
            .rev()
            .find(|t| !t.kind().is_trivia())
            .map(|t| t.text().to_string())
            .unwrap_or_default();
        let next = tokens[i + 1..]
            .iter()
            .find(|t| !t.kind().is_trivia())
            .map(|t| t.text().to_string())
            .unwrap_or_default();
        let fcs_here: Vec<String> = fcs
            .iter()
            .filter(|f| f.path == paths[fi] || f.path.canonicalize().ok() == paths[fi].canonicalize().ok())
            .flat_map(|f| &f.uses)
            .filter(|u| u.end == end)
            .map(|u| {
                format!(
                    "{}{}",
                    u.symbol_kind.as_deref().unwrap_or("?"),
                    if u.is_from_definition { " (definition)" } else { "" }
                )
            })
            .collect();
        return format!("{file_name}: ident prev={prev:?} next={next:?} fcs={fcs_here:?}");
    }
    format!("{file_name}: nothing found on the line")
}
