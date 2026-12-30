//! Check the process environment that NuGet would see during restore.
//!
//! A dependency graph alone doesn't tell us which user configuration
//! files NuGet will open. For example, a project with no package sources
//! can still fail to restore if NuGet can't read the user's `NuGet.Config`.
//! We use `DOTNET_CLI_HOME`, or `HOME` if that's unset, to find those files.
//!
//! Some NuGet switches also change which dependencies a restore selects.
//! We check the name of every variable in the supplied environment. See
//! [`environment_variable`] for which ones we recognise. We assume .NET
//! itself can run and write to its temporary directory.

use super::resolve::config_is_admitted;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

/// Environment variables that NuGet reads but that can't change the results
/// of an offline restore supported by [`super::resolve_dgspec`].
///
/// For example, `NUGET_PACKAGES` can affect how MSBuild creates the graph.
/// Once we have a graph, NuGet uses the `packagesPath` recorded in it.
pub const INERT_ENVIRONMENT_VARIABLES: &[&str] = &[
    // The CLI language and stack traces affect messages but leave codes
    // unchanged. Request concurrency doesn't matter for local sources.
    // Those sources also bypass the HTTP cache and credential plugins
    // (which use DOTNET_HOST_PATH). Installed packages need no extraction
    // or signature checks. MSBuild has recorded any fallback folders in
    // the graph along with the packages directory.
    "DOTNET_CLI_UI_LANGUAGE",
    "DOTNET_HOST_PATH",
    "DOTNET_NUGET_SIGNATURE_VERIFICATION",
    "NUGET_CERT_REVOCATION_MODE",
    "NUGET_CONCURRENCY_LIMIT",
    "NUGET_FALLBACK_PACKAGES",
    "NUGET_HTTP_CACHE_PATH",
    "NUGET_NETCORE_PLUGIN_PATHS",
    "NUGET_NETFX_PLUGIN_PATHS",
    "NUGET_PACKAGES",
    "NUGET_PLUGINS_CACHE_PATH",
    "NUGET_PLUGIN_PATHS",
    "NUGET_SHOW_STACK",
    "NUGET_XMLDOC_MODE",
];

/// The variables that locate the user config folder, most significant first.
const HOME_VARIABLES: &[&str] = &["DOTNET_CLI_HOME", "HOME"];

/// Names of .NET settings that could affect restore in unsupported ways.
const DECLINED_DOTNET_VARIABLES: &[&str] = &[];

/// How [`super::resolve_dgspec`] handles an environment variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentVariable {
    /// Borzoi uses the value to find the user configuration directory.
    Modelled,
    /// The value can't affect the restore result that Borzoi predicts.
    Inert,
    /// Borzoi declines to predict a restore whenever this variable is set.
    Declined,
    /// NuGet doesn't read this variable directly.
    Unread,
}

/// Classify a variable by name without reading its value or the environment.
///
/// `HOME` and `DOTNET_CLI_HOME` must have exactly that spelling. Borzoi
/// declines other capitalisations, and any variable with a `NUGET_` prefix
/// that isn't in [`INERT_ENVIRONMENT_VARIABLES`]. For those variables,
/// the prefix and the names in the list match regardless of ASCII case.
///
/// ```
/// use borzoi_nuget::dgspec::{EnvironmentVariable, environment_variable};
/// use std::ffi::OsStr;
///
/// assert_eq!(environment_variable(OsStr::new("HOME")), EnvironmentVariable::Modelled);
/// assert_eq!(environment_variable(OsStr::new("home")), EnvironmentVariable::Declined);
/// ```
pub fn environment_variable(name: &OsStr) -> EnvironmentVariable {
    let Some(name) = name.to_str() else {
        // NuGet's names are ASCII, so it cannot read this one, but a prefix
        // test on its bytes still declines one that looks like its own.
        return if starts_with_ignoring_case(name.as_encoded_bytes(), b"NUGET_") {
            EnvironmentVariable::Declined
        } else {
            EnvironmentVariable::Unread
        };
    };
    // NuGet constructs some names at run time, e.g. NUGET_RETRY_HTTP_*.
    // An exhaustive list of the strings in its assemblies would miss them.
    let is = |names: &[&str]| names.iter().any(|known| known.eq_ignore_ascii_case(name));
    if HOME_VARIABLES.contains(&name) {
        EnvironmentVariable::Modelled
    } else if is(HOME_VARIABLES) {
        EnvironmentVariable::Declined
    } else if is(INERT_ENVIRONMENT_VARIABLES) {
        EnvironmentVariable::Inert
    } else if starts_with_ignoring_case(name.as_bytes(), b"NUGET_") || is(DECLINED_DOTNET_VARIABLES)
    {
        EnvironmentVariable::Declined
    } else {
        EnvironmentVariable::Unread
    }
}

fn starts_with_ignoring_case(name: &[u8], prefix: &[u8]) -> bool {
    name.len() >= prefix.len() && name[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Why the restore environment prevents Borzoi from predicting a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentDecline {
    /// An unsupported variable is set. Invalid characters in its name
    /// appear as `�`.
    Variable { name: String },
    /// Neither home variable is set, or the first one set is empty or
    /// relative. In particular, setting `DOTNET_CLI_HOME` to an empty
    /// string makes NuGet use the working directory even if `HOME` is set.
    HomeUnknown,
    /// Borzoi couldn't list the directory or read the file at `path`, or
    /// the file contains settings Borzoi doesn't support.
    UserConfig { path: PathBuf },
    /// Borzoi doesn't support the way NuGet finds user configuration
    /// files on Windows through `APPDATA`.
    WindowsHost,
}

impl fmt::Display for EnvironmentDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvironmentDecline::Variable { name } => {
                write!(f, "setting {name} may change the restore result")
            }
            EnvironmentDecline::HomeUnknown => {
                write!(
                    f,
                    "Borzoi needs an absolute home directory to find the user config files"
                )
            }
            EnvironmentDecline::UserConfig { path } => write!(
                f,
                "Borzoi couldn't verify the user configuration at {}",
                path.display()
            ),
            EnvironmentDecline::WindowsHost => {
                write!(f, "Borzoi cannot check user configuration files on Windows")
            }
        }
    }
}

/// Check the restore settings in the environment and the user's config files.
pub(super) fn check_environment(
    environment: &BTreeMap<OsString, OsString>,
) -> Result<(), EnvironmentDecline> {
    if cfg!(windows) {
        return Err(EnvironmentDecline::WindowsHost);
    }
    if let Some(name) = environment
        .keys()
        .find(|name| environment_variable(name) == EnvironmentVariable::Declined)
    {
        return Err(EnvironmentDecline::Variable {
            name: name.to_string_lossy().into_owned(),
        });
    }
    user_configs_are_admitted(&user_config_folder(environment)?)
}

/// Find the user's `.nuget/NuGet` directory.
fn user_config_folder(
    environment: &BTreeMap<OsString, OsString>,
) -> Result<PathBuf, EnvironmentDecline> {
    let home = crate::settings::nuget_home(environment).ok_or(EnvironmentDecline::HomeUnknown)?;
    Ok(home.join(".nuget").join("NuGet"))
}

/// Check `NuGet.Config` and any additional `config/*.config` files.
fn user_configs_are_admitted(folder: &Path) -> Result<(), EnvironmentDecline> {
    // If the folder is missing, NuGet writes a default file listing only
    // nuget.org. The sources in the graph override that list. On a
    // case-sensitive file system we may check extra files, but we won't
    // skip a file NuGet would read.
    let refuse = |path: &Path| EnvironmentDecline::UserConfig {
        path: path.to_owned(),
    };
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(refuse(folder)),
    };
    for entry in entries {
        let path = entry.map_err(|_| refuse(folder))?.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if name.eq_ignore_ascii_case("NuGet.Config") {
            if !config_is_admitted(&path) {
                return Err(refuse(&path));
            }
        } else if name.eq_ignore_ascii_case("config") {
            let extra = std::fs::read_dir(&path).map_err(|_| refuse(&path))?;
            for file in extra {
                let file = file.map_err(|_| refuse(&path))?.path();
                let loaded = file
                    .extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("config"));
                if loaded && !config_is_admitted(&file) {
                    return Err(refuse(&file));
                }
            }
        }
    }
    Ok(())
}
