//! The `Reference` items an evaluation ends with, and who wrote each.

use super::item_pass::item_list_view;
use super::{EvaluatedItem, State};
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReference, AssemblyReferencesUnknown};
use borzoi_verdict::Verdict;
use std::collections::BTreeMap;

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
                        metadata: metadata(item),
                        defined_in: item.defined_in.to_path_buf(),
                    })
                    .collect(),
            ),
            None => Verdict::Unknown(AssemblyReferencesUnknown::Items),
        }
    }
}

/// Every metadatum of `item`, by its name in lower case, if we know them all.
fn metadata(item: &EvaluatedItem) -> Option<BTreeMap<String, String>> {
    if item.has_other_metadata || !item.metadata_uncertainties.is_empty() {
        return None;
    }
    (item.metadata.iter())
        .map(|(name, value)| Some((name.clone(), value.clone()?)))
        .collect()
}
