//! The `Reference` items an evaluation ends with, and who wrote each.

use super::item_pass::{REFERENCE_METADATA_NAMES, item_list_view};
use super::{EvaluatedItem, State};
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReference, AssemblyReferencesUnknown, HintPath};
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

fn hint_path(item: &EvaluatedItem) -> HintPath {
    let [hint_path, conditions @ ..] = REFERENCE_METADATA_NAMES;
    let is_doubtful = |name: &str| {
        let mut uncertain = item.metadata_uncertainties.iter();
        uncertain.any(|uncertainty| uncertainty.name.eq_ignore_ascii_case(name))
    };
    let value = |name: &str| item.metadata.get(&name.to_ascii_lowercase());
    let has_condition = (conditions.iter()).any(|name| is_doubtful(name) || value(name).is_some());
    if is_doubtful(hint_path) || has_condition {
        return HintPath::Unknown;
    }
    match value(hint_path) {
        None => HintPath::Absent,
        Some(Some(path)) => HintPath::Path(path.clone()),
        Some(None) => HintPath::Unknown,
    }
}
