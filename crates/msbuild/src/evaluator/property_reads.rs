//! Check which property values a build can rely on after project evaluation.
//!
//! A project can omit a property, or it can set the property with an expression
//! that Borzoi can't evaluate. A plain map would look the same in both cases.
//! [`PropertyRead`] distinguishes them so callers can decide when to use a default.

use std::collections::HashMap;

use super::{State, is_build_process_environment_name, is_toolset_initial_property_name};
use crate::UntrustedCause;

/// What [`crate::ParsedProject::property`] knows about one MSBuild property.
///
/// For example, suppose a project uses the project name as its assembly
/// name when `AssemblyName` is undefined. You can apply that rule for
/// [`Self::Unset`]. With [`Self::UnsetInexact`], an import you couldn't read
/// might have set a different assembly name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyRead {
    /// The value MSBuild would read, with escapes decoded. An empty string
    /// is a value in its own right.
    Value(String),
    /// MSBuild leaves the property undefined.
    Unset,
    /// Borzoi has no value for this property and can't establish that
    /// MSBuild leaves it undefined.
    UnsetInexact(InexactUnset),
    /// Borzoi has a value, but the build could see a different one.
    /// For example, an unreadable import could have overwritten it.
    Untrusted(UntrustedCause),
}

impl PropertyRead {
    /// Return the value only if it's known. Match on [`PropertyRead`] itself
    /// if you need to distinguish an unset property from an uncertain result.
    pub fn value(&self) -> Option<&str> {
        match self {
            PropertyRead::Value(value) => Some(value),
            _ => None,
        }
    }

    /// Explain why a value Borzoi found might be wrong. This returns `None`
    /// for [`Self::UnsetInexact`] too. To explain that case, pass the property
    /// name to [`InexactUnset::cause`].
    pub fn untrusted_cause(&self) -> Option<&UntrustedCause> {
        match self {
            PropertyRead::Untrusted(cause) => Some(cause),
            _ => None,
        }
    }

    /// Is the property known to have this value or known to be unset?
    pub fn is_exact(&self) -> bool {
        matches!(self, PropertyRead::Value(_) | PropertyRead::Unset)
    }
}

/// Why a missing value doesn't establish that a property is unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InexactUnset {
    /// Borzoi couldn't evaluate an assignment to this property.
    Refused,
    /// The caller's environment or the build process may supply the value.
    Environment,
    /// MSBuild supplies an initial value that Borzoi doesn't model.
    Toolset,
    /// Part of the project couldn't be evaluated and might set this property.
    Opaque(UntrustedCause),
    /// Borzoi treats a missing `DefineConstants` as uncertain because the
    /// SDK may supply symbols such as `DEBUG` or `TRACE`.
    ConsumerCarveOut,
    /// MSBuild rejects the project, so there is no completed evaluation to
    /// consult. See [`crate::ParsedProject::rejection`].
    Rejected(Box<crate::Rejection>),
    /// An `MSBuildThisFile*` property depends on the file that uses it.
    /// For example, a target reads the directory of the file that defines
    /// it. There is no single value for the whole project.
    ThisFile,
}

impl InexactUnset {
    /// Describe this result as an [`UntrustedCause`] for a diagnostic about
    /// `name`. Pass the same name you used to query the property.
    pub fn cause(&self, name: &str) -> UntrustedCause {
        let undefined = |hidden_by: Option<&UntrustedCause>| UntrustedCause::UndefinedProperty {
            name: name.into(),
            hidden_by: hidden_by.map(|cause| Box::new(cause.clone())),
        };
        match self {
            InexactUnset::Refused => UntrustedCause::Refused { name: name.into() },
            InexactUnset::Opaque(cause) => undefined(Some(cause)),
            InexactUnset::Rejected(rejection) => UntrustedCause::Rejected(rejection.clone()),
            InexactUnset::Environment
            | InexactUnset::Toolset
            | InexactUnset::ConsumerCarveOut
            | InexactUnset::ThisFile => undefined(None),
        }
    }
}

/// The properties available at the end of evaluation, including global
/// and reserved names. Use [`Self::read`] to look up a name. A missing
/// entry in [`Self::named`] can still have a value in MSBuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyReads {
    /// Results for individual names, keyed by their lowercase spelling.
    pub named: HashMap<String, PropertyRead>,
    /// The default result for other names. [`Self::read`] also checks for
    /// properties supplied by the toolset or build process.
    pub otherwise: PropertyRead,
}

impl Default for PropertyReads {
    fn default() -> Self {
        Self {
            named: HashMap::new(),
            otherwise: PropertyRead::Unset,
        }
    }
}

impl PropertyReads {
    /// Look up a property by name without the surrounding `$(...)`.
    /// ASCII case doesn't matter.
    pub fn read(&self, name: &str) -> PropertyRead {
        let lower = name.to_ascii_lowercase();
        if let Some(read) = self.named.get(&lower) {
            return read.clone();
        }
        // No name has a value in a project MSBuild rejects, a toolset
        // name included.
        if let PropertyRead::UnsetInexact(InexactUnset::Rejected(_)) = &self.otherwise {
            return self.otherwise.clone();
        }
        if is_toolset_initial_property_name(&lower) {
            return PropertyRead::UnsetInexact(InexactUnset::Toolset);
        }
        if is_build_process_environment_name(&lower) {
            return PropertyRead::UnsetInexact(InexactUnset::Environment);
        }
        self.otherwise.clone()
    }
}

impl State<'_> {
    /// Determine the value and certainty of one property after evaluation.
    pub(super) fn read_property(&self, name: &str) -> PropertyRead {
        // Bound to the entry project at the end of the walk, but each file's
        // own while it is walked.
        if crate::properties::is_this_file_name(name) {
            return PropertyRead::UnsetInexact(InexactUnset::ThisFile);
        }
        // MSBuild may hold no value for anything (`ParsedProject::rejection`).
        if let Some(rejection) = &self.rejection {
            let rejection = Box::new(rejection.clone());
            return if self.lookup.is_bound(name) {
                PropertyRead::Untrusted(UntrustedCause::Rejected(rejection))
            } else {
                PropertyRead::UnsetInexact(InexactUnset::Rejected(rejection))
            };
        }
        let trust = self.trust_of(name);
        if trust.reference_is_untrusted() {
            let cause = trust
                .untrusted_cause()
                .expect("an untrusted reference has a cause");
            return PropertyRead::Untrusted(cause);
        }
        // A value bound before content the walk could not see, or computed
        // from one, may have been rewritten there.
        if let Some(stale) = trust.stale() {
            return PropertyRead::Untrusted(UntrustedCause::of_opacity(stale));
        }
        // The entry's trust is the two questions answered just above.
        if let Some(value) = self.lookup.get_unescaped_ignoring_trust(name) {
            return PropertyRead::Value(value);
        }
        if self.undefined_read_is_exact(name) {
            return PropertyRead::Unset;
        }
        let lower = name.to_ascii_lowercase();
        let why = if trust.refused() {
            InexactUnset::Refused
        } else if self.env_property_names.contains(&lower) {
            InexactUnset::Environment
        } else if is_toolset_initial_property_name(&lower) {
            InexactUnset::Toolset
        } else if is_build_process_environment_name(&lower) {
            InexactUnset::Environment
        } else if let Some(cause) = &self.walk_opaque {
            InexactUnset::Opaque(UntrustedCause::of_opacity(cause))
        } else {
            InexactUnset::ConsumerCarveOut
        };
        PropertyRead::UnsetInexact(why)
    }

    /// Collect the results that depend on individual names and the fallback
    /// for names we didn't encounter.
    pub(super) fn property_reads(&self) -> PropertyReads {
        let named = self
            .lookup
            .names()
            .map(str::to_string)
            .chain(self.env_property_names.iter().cloned())
            .chain(["defineconstants".to_string(), "targetframework".to_string()])
            .map(|lower| {
                let read = self.read_property(&lower);
                (lower, read)
            })
            .collect();
        let otherwise = match (&self.rejection, &self.walk_opaque) {
            (Some(rejection), _) => {
                PropertyRead::UnsetInexact(InexactUnset::Rejected(Box::new(rejection.clone())))
            }
            (None, Some(cause)) => {
                PropertyRead::UnsetInexact(InexactUnset::Opaque(UntrustedCause::of_opacity(cause)))
            }
            (None, None) => PropertyRead::Unset,
        };
        PropertyReads { named, otherwise }
    }
}
