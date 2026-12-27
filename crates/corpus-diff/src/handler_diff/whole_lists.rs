//! Find-references held to F# for **whole lists**: asked without the
//! declaration from each project symbol's declaration, every list the server
//! gives must hold every use FCS reports of the symbol, and nothing else.
//!
//! A symbol a signature file declares has two declarations, the signature's
//! and its implementation's, and FCS keys each use by one of them: a later
//! file's by the signature's, the implementation file's own by the
//! implementation's. Both are one symbol to a user, so a list is held to the
//! uses keyed by either.
//!
//! What must hold, as a [`HandlerDivergence`] otherwise: a list for a
//! symbol a signature file declares leaves out no use, an empty list
//! included.
//!
//! Every other list that leaves uses out, an empty one included, or names a
//! place where FCS reports no record of the symbol (a definition, such as a
//! type's augmentation, is one), is recorded item by item in the exact
//! manifest ([`PartialList`]), so that those lists (WoofWare/borzoi#2225,
//! #2209, and the empty lists of #1474) can only be fixed, never added to,
//! without the manifest moving. A refusal makes no claim and is not graded
//! here.
//!
//! Each symbol is asked once, from a declaration in an implementation file
//! where it has one and from its signature file's otherwise, at its last
//! character, and only in a source the server answers as this project's and
//! FCS checked without an error.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use super::{HandlerDivergence, Probe, Variant, contested, probe_byte};
use crate::lsp_client::{LspClient, file_uri};
use crate::utf16::{line_starts, offset_of, position_of};
use crate::{FileUses, ProjectUse, UseDecl};

/// A list that leaves out uses FCS reports, of a symbol no signature file
/// declares (`left_out` of FCS's `uses` of it), or that names `extra` places
/// FCS reports no record of the symbol at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialList {
    /// The declaration it was asked from.
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    pub left_out: usize,
    pub uses: usize,
    /// The places it lists where FCS reports no record of the symbol.
    pub extra: usize,
}

/// A declaration site: a source's index and the declaration's byte range.
type Site = (usize, usize, usize);

/// The project's symbols as FCS declares them: each declaration site, joined
/// with every other site of the same symbol.
struct Symbols {
    /// The representative of each site's symbol (union–find parents).
    parent: HashMap<Site, Site>,
}

impl Symbols {
    fn find(&mut self, site: Site) -> Site {
        let parent = *self.parent.entry(site).or_insert(site);
        if parent == site {
            return site;
        }
        let root = self.find(parent);
        self.parent.insert(site, root);
        root
    }

    fn join(&mut self, a: Site, b: Site) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.parent.insert(a, b);
        }
    }
}

fn is_signature(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "fsi")
}

/// Whether `u` is a use a list should hold: not a definition, not
/// compiler-generated, and not empty.
fn is_a_use(u: &ProjectUse) -> bool {
    !u.is_from_definition && !u.is_compiler_generated && u.start < u.end
}

/// Hold every list the server gives from a declaration to FCS's uses of its
/// symbol, adding to `divergences` and `partial`. `paths` and `texts` are the
/// project's sources in Compile order, `owned` whether the server answers
/// each as this project's, and `fcs` FCS's records.
pub fn check(
    paths: &[PathBuf],
    texts: &[Arc<str>],
    owned: &[bool],
    fcs: &[FileUses],
    start_server: &dyn Fn() -> LspClient,
    divergences: &mut Vec<HandlerDivergence>,
    partial: &mut Vec<PartialList>,
) {
    let key = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let keys: Vec<PathBuf> = paths.iter().map(|p| key(p)).collect();
    let index_of = |p: &Path| keys.iter().position(|q| *q == key(p));
    let site_of = |u: &ProjectUse| -> Option<Site> {
        match &u.decl {
            UseDecl::InProject(d) => Some((index_of(&d.file)?, d.start, d.end)),
            _ => None,
        }
    };

    // Every declaration, with the record that declares it.
    let mut symbols = Symbols {
        parent: HashMap::new(),
    };
    let mut declarations: BTreeMap<Site, &ProjectUse> = BTreeMap::new();
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in file.uses.iter().filter(|u| u.is_from_definition) {
            if let Some(site) = site_of(u)
                && site == (fi, u.start, u.end)
            {
                declarations.insert(site, u);
                symbols.find(site);
            }
        }
    }
    // The two declarations of a symbol a signature file declares are joined
    // where FCS reports the implementation's definition keyed by the
    // signature's declaration, and wherever the implementation file the
    // signature pairs with by name declares a symbol of the same full name
    // and kind. A local's full name is its own name alone, so a local is
    // never joined with a module's value of its name.
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in file.uses.iter().filter(|u| u.is_from_definition) {
            if let Some(site) = site_of(u)
                && is_signature(&keys[site.0])
                && !is_signature(&keys[fi])
                && declarations.contains_key(&(fi, u.start, u.end))
            {
                symbols.join(site, (fi, u.start, u.end));
            }
        }
    }
    let by_name: Vec<(Site, PathBuf, &str, Option<String>)> = declarations
        .iter()
        .filter_map(|(site, u)| {
            Some((
                *site,
                keys[site.0].with_extension(""),
                u.full_name.as_deref()?,
                u.symbol_kind.clone(),
            ))
        })
        .collect();
    for (site, stem, name, kind) in &by_name {
        if !is_signature(&keys[site.0]) {
            continue;
        }
        for (other, other_stem, other_name, other_kind) in &by_name {
            if !is_signature(&keys[other.0])
                && other_stem == stem
                && other_name == name
                && other_kind == kind
            {
                symbols.join(*site, *other);
            }
        }
    }

    // Each symbol's sites, whether a signature file declares it, and FCS's
    // uses of it, by source and end.
    let mut sites: BTreeMap<Site, Vec<Site>> = BTreeMap::new();
    for site in declarations.keys() {
        let root = symbols.find(*site);
        sites.entry(root).or_default().push(*site);
    }
    // A list may name any record FCS keys by the symbol, a definition among
    // them (a type's augmentation, `type T with`), as the sampled grading
    // does; what it must hold is every use.
    let mut uses: HashMap<Site, BTreeSet<(usize, usize, usize)>> = HashMap::new();
    let mut records: HashMap<Site, BTreeSet<(usize, usize)>> = HashMap::new();
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        for u in &file.uses {
            if let Some(site) = site_of(u)
                && declarations.contains_key(&site)
            {
                let root = symbols.find(site);
                records.entry(root).or_default().insert((fi, u.end));
                if is_a_use(u) {
                    uses.entry(root).or_default().insert((fi, u.start, u.end));
                }
            }
        }
    }

    let fcs_of: Vec<Option<&FileUses>> = keys
        .iter()
        .map(|k| fcs.iter().find(|f| key(&f.path) == *k))
        .collect();
    let mut client = start_server();
    for (path, text) in paths.iter().zip(texts) {
        client.open(path, text);
    }
    let starts: Vec<Vec<usize>> = texts.iter().map(|t| line_starts(t)).collect();
    for (root, mut members) in sites {
        // An implementation's declaration first.
        members.sort_by_key(|site| (is_signature(&keys[site.0]), *site));
        let Some(&asked) = members.iter().find(|site| {
            owned[site.0] && fcs_of[site.0].is_some_and(|f| !f.has_error_diagnostics())
        }) else {
            continue;
        };
        let file = fcs_of[asked.0].expect("checked above");
        let u = declarations[&asked];
        let text = &texts[asked.0];
        let Some(byte) = probe_byte(text, u, Probe::Last) else {
            continue;
        };
        if contested(file, u, byte) {
            continue;
        }
        let (line, character) = position_of(text, &starts[asked.0], byte).expect("a position");
        let answer = client.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": file_uri(&paths[asked.0]) },
                "position": { "line": line, "character": character },
                "context": { "includeDeclaration": false },
            }),
        );
        let has_signature = members.iter().any(|site| is_signature(&keys[site.0]));
        let expected = uses.remove(&root).unwrap_or_default();
        let diverge = |detail: String| HandlerDivergence {
            variant: Variant::Plain,
            file: paths[asked.0].clone(),
            range: (u.start, u.end),
            name: u.name.clone(),
            asked: None,
            detail: format!("references, whole list: {detail}"),
        };
        let locations = match answer {
            Ok(Value::Array(locations)) => locations,
            Ok(other) => {
                divergences.push(diverge(format!("answered {other}")));
                continue;
            }
            // A refusal makes no claim.
            Err(_) => continue,
        };
        // Each location, as its source and end.
        let mut listed: BTreeSet<(usize, usize)> = BTreeSet::new();
        for location in &locations {
            let at = location["uri"].as_str().and_then(|uri| {
                let li = paths.iter().position(|p| file_uri(p) == uri)?;
                let end = &location["range"]["end"];
                let at = offset_of(
                    &texts[li],
                    &starts[li],
                    u32::try_from(end["line"].as_u64()?).ok()?,
                    u32::try_from(end["character"].as_u64()?).ok()?,
                )?;
                Some((li, at))
            });
            match at {
                Some(at) => {
                    listed.insert(at);
                }
                None => divergences.push(diverge(format!("a location outside it: {location}"))),
            }
        }
        let known = records.remove(&root).unwrap_or_default();
        let extra = listed.difference(&known).count();
        let left_out: Vec<String> = expected
            .iter()
            .filter(|&&(f, _, e)| !listed.contains(&(f, e)))
            .map(|&(f, s, e)| {
                format!(
                    "{}:{s} {:?}",
                    paths[f].display(),
                    texts[f].get(s..e).unwrap_or("?")
                )
            })
            .collect();
        if left_out.is_empty() && extra == 0 {
            continue;
        }
        if has_signature && !left_out.is_empty() {
            divergences.push(diverge(format!(
                "a list for a symbol a signature file declares leaves out {} of its {} uses, \
                 among them {:?}",
                left_out.len(),
                expected.len(),
                &left_out[..left_out.len().min(3)]
            )));
        } else {
            partial.push(PartialList {
                file: paths[asked.0].clone(),
                range: (u.start, u.end),
                name: u.name.clone(),
                left_out: left_out.len(),
                uses: expected.len(),
                extra,
            });
        }
    }
}
