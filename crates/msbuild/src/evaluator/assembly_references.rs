//! The `Reference` items an evaluation ends with, and who wrote each.

use super::item_pass::{REFERENCE_METADATA_NAMES, item_list_view};
use super::{EvaluatedItem, State};
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReference, AssemblyReferencesUnknown};
use borzoi_verdict::Verdict;

const REFERENCE: &str = "Reference";

impl State<'_> {
    pub(super) fn assembly_references(
        &self,
    ) -> Verdict<Vec<AssemblyReference>, AssemblyReferencesUnknown> {
        if self.rejection.is_some() {
            return Verdict::Unknown(AssemblyReferencesUnknown::Items);
        }
        if self.foreign_definitions.defines_item_defaults(REFERENCE) {
            return Verdict::Unknown(AssemblyReferencesUnknown::Defaults);
        }
        match item_list_view(REFERENCE, self) {
            Some(items) => Verdict::Certain(
                items
                    .iter()
                    .map(|item| AssemblyReference {
                        name: fix_file_path(&item.identity),
                        hint_path: hint_path(item),
                        defined_in: item.defined_in.to_path_buf(),
                    })
                    .collect(),
            ),
            None => Verdict::Unknown(AssemblyReferencesUnknown::Items),
        }
    }
}

/// The `HintPath` of `item`, if it has nothing else that could matter to a build.
fn hint_path(item: &EvaluatedItem) -> Option<String> {
    let [hint_path, ..] = REFERENCE_METADATA_NAMES.map(str::to_ascii_lowercase);
    let is_known = |name: &String| {
        let mut names = REFERENCE_METADATA_NAMES.iter();
        names.any(|known| known.eq_ignore_ascii_case(name))
    };
    let knows_all = !item.has_other_metadata
        && item.metadata_uncertainties.is_empty()
        && item.metadata.keys().all(is_known);
    knows_all.then(|| item.metadata.get(&hint_path)?.clone())?
}
