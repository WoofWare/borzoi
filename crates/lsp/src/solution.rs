//! Which projects belong together, by the solutions that list them.
//!
//! The host can name a solution. Otherwise it's the nearest: go up from the folder of a
//! project as far as the folder that the client opened, and stop at the first that has a
//! solution with the project in it. If that has several, they count together.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::observed::Unobserved;
use crate::paths::{PathKey, lexically_normalize, path_dedup_key};
use crate::uri::UriExt as _;
use crate::vfs::Vfs;

/// What the solutions in question list.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) projects: Vec<PathBuf>,
    /// The solutions that we can't read, and the folders that we can't look for one in.
    /// They may list more.
    pub(crate) unread: Vec<PathBuf>,
}

/// What the solution `named` lists, or the nearest for `project` up to one of `folders`.
/// `None` if there's no such solution.
pub(crate) fn listed(
    texts: &Texts<'_>,
    named: Option<&Path>,
    project: Option<&Path>,
    folders: &[PathBuf],
) -> Option<Listed> {
    if let Some(named) = named {
        let mut listed = Listed::default();
        match read(texts, named) {
            Some(projects) => listed.projects = projects,
            None => listed.unread.push(named.to_owned()),
        }
        return Some(listed);
    }
    let project = lexically_normalize(project?);
    let key = real_key(&project);
    let opened: Vec<PathKey> = folders.iter().map(|folder| real_key(folder)).collect();
    let above: Vec<&Path> = project.ancestors().skip(1).collect();
    let is_opened = |folder: &&Path| opened.contains(&real_key(folder));
    let last = above.iter().rposition(is_opened)?;
    above[..=last].iter().find_map(|folder| {
        let mut listed = Listed::default();
        let Some(solutions) = solutions_in(folder) else {
            listed.unread.push(folder.to_path_buf());
            return Some(listed);
        };
        for solution in solutions {
            match read(texts, &solution) {
                None => listed.unread.push(solution),
                Some(projects) if projects.iter().any(|project| real_key(project) == key) => {
                    listed.projects.extend(projects);
                }
                Some(_) => {}
            }
        }
        (listed != Listed::default()).then_some(listed)
    })
}

/// The solutions in `folder`, in order, or `None` if we can't read it.
fn solutions_in(folder: &Path) -> Option<Vec<PathBuf>> {
    let mut solutions = Vec::new();
    for entry in Unobserved::WorkspaceSweep.read_dir(folder).ok()? {
        let path = entry.ok()?.path();
        if ["sln", "slnx"]
            .iter()
            .any(|name| has_extension(&path, name))
        {
            solutions.push(path);
        }
    }
    solutions.sort();
    Some(solutions)
}

pub(crate) fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|own| own.eq_ignore_ascii_case(extension))
}

/// The projects that `solution` lists, or `None` if we can't tell.
fn read(texts: &Texts<'_>, solution: &Path) -> Option<Vec<PathBuf>> {
    let text = texts.of(solution)?;
    let listed = match has_extension(solution, "slnx") {
        true => in_slnx(&text)?,
        false => in_sln(&text)?,
    };
    let folder = solution.parent()?;
    let path = |path: String| lexically_normalize(&folder.join(path.replace('\\', "/")));
    Some(listed.into_iter().map(path).collect())
}

/// The texts of files. An open document's comes before what's on disk, under whatever
/// name it's open.
pub(crate) struct Texts<'a> {
    docs: &'a Vfs,
    /// By where the file really is. `None` if it's open twice, with two texts.
    open: HashMap<PathKey, Option<Arc<str>>>,
}

impl<'a> Texts<'a> {
    pub(crate) fn new(docs: &'a Vfs) -> Texts<'a> {
        let mut open = HashMap::new();
        for (uri, text) in docs.iter() {
            let Ok(path) = uri.to_file_path() else {
                continue;
            };
            let same = open
                .entry(real_key(&path))
                .or_insert_with(|| Some(Arc::clone(text)));
            if same.as_ref().is_some_and(|same| **same != **text) {
                *same = None;
            }
        }
        Texts { docs, open }
    }

    /// The text of `path`, if it can be read and is text.
    pub(crate) fn of(&self, path: &Path) -> Option<Arc<str>> {
        let text = match self.open.get(&real_key(path)) {
            Some(text) => text.clone()?,
            None => self.docs.disk_text(path)?,
        };
        // UTF-16 can look like text with a NUL after each letter.
        (!text.contains('\0')).then_some(text)
    }
}

/// The paths in the text of a `.slnx`. One spelled `project` isn't one to .NET, which
/// rejects some such files, and so do we.
fn in_slnx(text: &str) -> Option<Vec<String>> {
    let document = roxmltree::Document::parse(text).ok()?;
    let is_project =
        |node: &roxmltree::Node<'_, '_>| node.tag_name().name().eq_ignore_ascii_case("Project");
    if document.root_element().tag_name().name() != "Solution" {
        return None;
    }
    (document.descendants().filter(is_project))
        .map(|node| match node.tag_name().name() {
            "Project" => Some(node.attribute("Path")?.trim().to_owned()),
            _ => None,
        })
        .collect()
}

/// The paths in the text of a `.sln`. .NET passes over a line that isn't just like
/// `Project("{type}") = "name", "path", "{id}"`. We don't read such a file, as it may be
/// a project to others.
fn in_sln(text: &str) -> Option<Vec<String>> {
    /// The type of a folder that only the solution has.
    const FOLDER: &str = "{2150E333-8FDC-42A3-9474-1A3956D46DE8}";
    if !text.contains("Microsoft Visual Studio Solution File") {
        return None;
    }
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim_end) {
        let word = line.trim_start().get(.."Project".len());
        let word = word.unwrap_or_default();
        let rest = line.trim_start().get("Project".len()..).unwrap_or_default();
        if !word.eq_ignore_ascii_case("Project") || !rest.trim_start().starts_with('(') {
            continue;
        }
        let parts: Vec<&str> = line.split('"').collect();
        let ["Project(", kind, ") = ", _, ", ", path, ", ", _, ""] = parts[..] else {
            return None;
        };
        if !kind.eq_ignore_ascii_case(FOLDER) {
            paths.push(path.to_owned());
        }
    }
    Some(paths)
}

/// Where `path` really is, or would be if it's not there.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    let path = lexically_normalize(path);
    if let Ok(real) = Unobserved::WorkspaceSweep.canonicalize(&path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => real_path(folder).join(name),
        _ => path,
    }
}

pub(crate) fn real_key(path: &Path) -> PathKey {
    path_dedup_key(&real_path(path))
}
