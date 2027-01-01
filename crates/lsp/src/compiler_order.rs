//! The order in which the F# compiler reads a project's references.
//!
//! It decides what a name means where two DLLs each open a module of their own
//! (`[<assembly: AutoOpen("…")>]`): the later one hides the earlier. Two rules
//! make it, one after the other:
//!
//! 1. A build sorts the references by file name and then by path, as the project
//!    files spell it, ignoring case (MSBuild's `ResolveAssemblyReference`, whose
//!    comparer is `TaskItemSpecFilenameComparer`). It doesn't matter which of
//!    them are packages or projects, or how the project lists them.
//! 2. The compiler reads FSharp.Core first, then the framework's, whose files it
//!    knows by their folder or their name (`TcConfig.IsSystemAssembly`), and
//!    then the rest. (`TcImports.BuildFrameworkTcImports` reads the assembly
//!    that has `System.Object` before any of them, but it opens nothing.)
//!
//! `reference_order_msbuild_diff` holds this to real builds. Where the order
//! turns on something that these rules don't settle for us, [`sort`] says so.
//! That matters only for DLLs that can open a module, which an assembly can't
//! without a reference to FSharp.Core.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_assembly::{Ecma335Assembly, EcmaView};
use borzoi_msbuild::observed::{self, Observer};

/// Put `dlls`, the references of one project, in the compiler's order, each
/// file once, and say why that may not be the order if we can't be sure of it. `projects` are the
/// ones that a project builds.
pub(crate) fn sort(
    dlls: &mut Vec<PathBuf>,
    projects: &HashSet<PathBuf>,
    observer: &Observer,
) -> Option<&'static str> {
    // The compiler takes the folder that holds the primary assembly for the
    // framework's. .NET's is known by its name, and .NET Standard's is where
    // `netstandard.dll` is.
    let is_net = dlls.iter().any(|dll| is_net_pack(dll));
    let standard: Option<PathBuf> = dlls
        .iter()
        .filter(|_| !is_net)
        .find(|dll| {
            dll.file_name()
                .is_some_and(|name| name == "netstandard.dll")
        })
        .and_then(|dll| Some(dll.parent()?.to_owned()));
    let place = |dll: &Path| {
        let stem = dll.file_stem().unwrap_or_default().to_string_lossy();
        if stem.eq_ignore_ascii_case("FSharp.Core") {
            Place::Core
        } else if is_net_pack(dll)
            || standard
                .as_deref()
                .is_some_and(|folder| dll.parent() == Some(folder))
            || SYSTEM_ASSEMBLIES.binary_search(&&*stem).is_ok()
        {
            Place::Framework
        } else {
            Place::Other
        }
    };
    dlls.sort_by_cached_key(|dll| (place(dll), folded(name(dll)), folded(dll)));
    dlls.dedup();
    // Files of one name are neighbours. A build can drop one of them. (Which of
    // two assemblies of one name the compiler reads is another question.)
    for pair in dlls.windows(2) {
        let [a, b] = pair else { unreachable!() };
        if folded(name(a)) != folded(name(b)) {
            continue;
        }
        if projects.contains(a) && projects.contains(b) {
            return Some("two projects that it references build DLLs of one name");
        }
        let [a, b] = [a, b].map(|dll| Opener::read(dll, observer));
        if a.may_open && b.may_open && (a.name != b.name || a.name.is_none()) {
            return Some("two libraries have DLLs of one name");
        }
    }
    // Two that first differ in a letter that we aren't sure of can be the wrong
    // way round. If so, then so can two neighbours at or between them, but only
    // among the ones that count: another may stand between those.
    if dlls.iter().any(|dll| !folded(name(dll)).is_ascii()) {
        let openers: Vec<&PathBuf> = dlls
            .iter()
            .filter(|dll| Opener::read(dll, observer).may_open)
            .collect();
        for pair in openers.windows(2) {
            let [a, b] = pair else { unreachable!() };
            if place(a) == place(b) && compare(name(a), name(b)).is_none() {
                return Some(
                    "the order of two references turns on a letter that isn't an ASCII one",
                );
            }
        }
    }
    None
}

/// What decides whether the place of a DLL in the order matters.
struct Opener {
    /// The assembly's name, in lower case, if we could read it.
    name: Option<String>,
    /// Whether it may open a module for whoever references it, or for whoever
    /// opens one of its namespaces.
    may_open: bool,
}

impl Opener {
    fn read(dll: &Path, observer: &Observer) -> Opener {
        let bytes = observed::read_stamped(observer, dll).ok();
        match bytes.and_then(|bytes| Ecma335Assembly::parse(&bytes).ok()) {
            Some(assembly) => Opener {
                name: Some(assembly.identity().name.to_lowercase()),
                may_open: assembly
                    .assembly_refs()
                    .iter()
                    .chain([assembly.identity()])
                    .any(|assembly| assembly.name.eq_ignore_ascii_case("FSharp.Core")),
            },
            None => Opener {
                name: None,
                may_open: true,
            },
        }
    }
}

/// When the compiler reads a DLL.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Core,
    Framework,
    Other,
}

fn name(dll: &Path) -> &Path {
    Path::new(dll.file_name().unwrap_or_default())
}

fn is_net_pack(dll: &Path) -> bool {
    dll.parent().is_some_and(|folder| {
        folder
            .to_string_lossy()
            .contains("Microsoft.NETCore.App.Ref")
    })
}

/// `path` in ASCII upper case.
fn folded(path: &Path) -> String {
    path.to_string_lossy().to_ascii_uppercase()
}

/// How .NET orders the names `a` and `b` where it ignores case
/// (`StringComparison.OrdinalIgnoreCase`), or `None` where that turns on a
/// letter outside ASCII: it has its own table of their cases.
fn compare(a: &Path, b: &Path) -> Option<Ordering> {
    let (a, b) = (folded(a), folded(b));
    let differ = a.chars().zip(b.chars()).find(|(a, b)| a != b);
    match differ {
        Some((a, b)) if !a.is_ascii() || !b.is_ascii() => None,
        Some((a, b)) => Some(a.cmp(&b)),
        None => Some(a.len().cmp(&b.len())),
    }
}

/// The files that the compiler takes for the framework's wherever they are:
/// `FxResolver`'s `systemAssemblies`, sorted.
const SYSTEM_ASSEMBLIES: [&str; 169] = [
    "FSharp.Compiler.Interactive.Settings",
    "Microsoft.CSharp",
    "Microsoft.VisualBasic",
    "Microsoft.VisualBasic.Core",
    "Microsoft.Win32.Primitives",
    "Microsoft.Win32.Registry",
    "System",
    "System.AppContext",
    "System.Buffers",
    "System.Collections",
    "System.Collections.Concurrent",
    "System.Collections.Immutable",
    "System.Collections.NonGeneric",
    "System.Collections.Specialized",
    "System.ComponentModel",
    "System.ComponentModel.Annotations",
    "System.ComponentModel.DataAnnotations",
    "System.ComponentModel.EventBasedAsync",
    "System.ComponentModel.Primitives",
    "System.ComponentModel.TypeConverter",
    "System.Configuration",
    "System.Console",
    "System.Core",
    "System.Data",
    "System.Data.Common",
    "System.Data.DataSetExtensions",
    "System.Deployment",
    "System.Design",
    "System.Diagnostics.Contracts",
    "System.Diagnostics.Debug",
    "System.Diagnostics.DiagnosticSource",
    "System.Diagnostics.FileVersionInfo",
    "System.Diagnostics.Process",
    "System.Diagnostics.StackTrace",
    "System.Diagnostics.TextWriterTraceListener",
    "System.Diagnostics.Tools",
    "System.Diagnostics.TraceSource",
    "System.Diagnostics.Tracing",
    "System.Drawing",
    "System.Drawing.Primitives",
    "System.Dynamic.Runtime",
    "System.Formats.Asn1",
    "System.Globalization",
    "System.Globalization.Calendars",
    "System.Globalization.Extensions",
    "System.IO",
    "System.IO.Compression",
    "System.IO.Compression.Brotli",
    "System.IO.Compression.FileSystem",
    "System.IO.Compression.ZipFile",
    "System.IO.FileSystem",
    "System.IO.FileSystem.DriveInfo",
    "System.IO.FileSystem.Primitives",
    "System.IO.FileSystem.Watcher",
    "System.IO.IsolatedStorage",
    "System.IO.MemoryMappedFiles",
    "System.IO.Pipes",
    "System.IO.UnmanagedMemoryStream",
    "System.Linq",
    "System.Linq.Expressions",
    "System.Linq.Parallel",
    "System.Linq.Queryable",
    "System.Memory",
    "System.Messaging",
    "System.Net",
    "System.Net.Http",
    "System.Net.Http.Json",
    "System.Net.HttpListener",
    "System.Net.Mail",
    "System.Net.NameResolution",
    "System.Net.NetworkInformation",
    "System.Net.Ping",
    "System.Net.Primitives",
    "System.Net.Requests",
    "System.Net.Security",
    "System.Net.ServicePoint",
    "System.Net.Sockets",
    "System.Net.WebClient",
    "System.Net.WebHeaderCollection",
    "System.Net.WebProxy",
    "System.Net.WebSockets",
    "System.Net.WebSockets.Client",
    "System.Numerics",
    "System.Numerics.Vectors",
    "System.ObjectModel",
    "System.Observable",
    "System.Private.Uri",
    "System.Reflection",
    "System.Reflection.DispatchProxy",
    "System.Reflection.Emit",
    "System.Reflection.Emit.ILGeneration",
    "System.Reflection.Emit.Lightweight",
    "System.Reflection.Extensions",
    "System.Reflection.Metadata",
    "System.Reflection.Primitives",
    "System.Reflection.TypeExtensions",
    "System.Resources.Reader",
    "System.Resources.ResourceManager",
    "System.Resources.Writer",
    "System.Runtime",
    "System.Runtime.CompilerServices.Unsafe",
    "System.Runtime.CompilerServices.VisualC",
    "System.Runtime.Extensions",
    "System.Runtime.Handles",
    "System.Runtime.InteropServices",
    "System.Runtime.InteropServices.PInvoke",
    "System.Runtime.InteropServices.RuntimeInformation",
    "System.Runtime.InteropServices.WindowsRuntime",
    "System.Runtime.Intrinsics",
    "System.Runtime.Loader",
    "System.Runtime.Numerics",
    "System.Runtime.Remoting",
    "System.Runtime.Serialization",
    "System.Runtime.Serialization.Formatters",
    "System.Runtime.Serialization.Formatters.Soap",
    "System.Runtime.Serialization.Json",
    "System.Runtime.Serialization.Primitives",
    "System.Runtime.Serialization.Xml",
    "System.Security",
    "System.Security.Claims",
    "System.Security.Cryptography",
    "System.Security.Cryptography.Algorithms",
    "System.Security.Cryptography.Cng",
    "System.Security.Cryptography.Csp",
    "System.Security.Cryptography.Encoding",
    "System.Security.Cryptography.OpenSsl",
    "System.Security.Cryptography.Primitives",
    "System.Security.Cryptography.X509Certificates",
    "System.Security.Principal",
    "System.Security.Principal.Windows",
    "System.Security.SecureString",
    "System.ServiceModel.Web",
    "System.ServiceProcess",
    "System.Text.Encoding",
    "System.Text.Encoding.CodePages",
    "System.Text.Encoding.Extensions",
    "System.Text.Encodings.Web",
    "System.Text.Json",
    "System.Text.RegularExpressions",
    "System.Threading",
    "System.Threading.Channels",
    "System.Threading.Overlapped",
    "System.Threading.Tasks",
    "System.Threading.Tasks.Dataflow",
    "System.Threading.Tasks.Extensions",
    "System.Threading.Tasks.Parallel",
    "System.Threading.Thread",
    "System.Threading.ThreadPool",
    "System.Threading.Timer",
    "System.Transactions",
    "System.Transactions.Local",
    "System.ValueTuple",
    "System.Web",
    "System.Web.HttpUtility",
    "System.Web.Services",
    "System.Windows",
    "System.Windows.Forms",
    "System.Xml",
    "System.Xml.Linq",
    "System.Xml.ReaderWriter",
    "System.Xml.Serialization",
    "System.Xml.XDocument",
    "System.Xml.XPath",
    "System.Xml.XPath.XDocument",
    "System.Xml.XmlDocument",
    "System.Xml.XmlSerializer",
    "WindowsBase",
    "mscorlib",
    "netstandard",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::{Unobserved, host_fs};

    /// The list is the compiler's own, as its source has it.
    #[test]
    fn system_assemblies_are_the_compilers() {
        let source = std::env::var_os("BORZOI_CORPUS").expect("run under `nix develop`");
        let source = Path::new(&source).join("src/Compiler/Driver/FxResolver.fs");
        let source = host_fs::read_to_string(source).expect("read the compiler's source");
        let (_, list) = source
            .split_once("static let systemAssemblies =")
            .expect("the compiler's list");
        let (list, _) = list.split_once(']').expect("the end of the list");
        let mut theirs: Vec<&str> = list
            .lines()
            .filter_map(|line| line.trim().strip_prefix('"')?.split_once('"'))
            .map(|(name, _)| name)
            .collect();
        theirs.sort_unstable();
        theirs.dedup();
        assert_eq!(SYSTEM_ASSEMBLIES.as_slice(), theirs);
    }

    /// Sort `dlls`, of which the ones under `/pj` are a project's. None is there
    /// to be read, so each may open a module.
    fn sorted(dlls: &[&str]) -> (Vec<String>, Option<&'static str>) {
        let mut dlls: Vec<PathBuf> = dlls.iter().map(PathBuf::from).collect();
        let projects = dlls
            .iter()
            .filter(|dll| dll.starts_with("/pj"))
            .cloned()
            .collect();
        let observer = Unobserved::Harness.msbuild_observer();
        let doubt = sort(&mut dlls, &projects, &observer);
        let dlls = dlls.iter().map(|dll| dll.display().to_string());
        (dlls.collect(), doubt)
    }

    #[test]
    fn the_order_is_core_then_the_framework_then_the_rest() {
        let net = "/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0";
        let expected = [
            // Wherever it is.
            &*format!("{net}/FSharp.Core.dll"),
            // By folder, though the name isn't on the list.
            &*format!("{net}/A.dll"),
            &*format!("{net}/Odd.dll"),
            &*format!("{net}/System.Runtime.dll"),
            // By name, wherever it is.
            "/z/System.Text.Json.dll",
            "/z/alpha.dll",
            "/a/Beta.dll",
            // A name is compared with its extension.
            "/z/Same.A.dll",
            "/a/Same.dll",
            // `_` comes after the letters.
            "/a/xb.dll",
            "/a/x_a.dll",
        ];
        let mut mixed = expected;
        mixed.reverse();
        let as_expected = |list: &[&str]| (list.iter().map(|d| (*d).to_owned()).collect(), None);
        assert_eq!(sorted(&mixed), as_expected(&expected));
        // .NET Standard's folder is the one with `netstandard.dll`.
        assert_eq!(
            sorted(&["/pk/A.dll", "/std/Odd.dll", "/std/netstandard.dll"]),
            as_expected(&["/std/netstandard.dll", "/std/Odd.dll", "/pk/A.dll"])
        );
    }

    #[test]
    fn a_file_that_is_listed_twice_is_there_once() {
        let twice = sorted(&["/b/B.dll", "/a/A.dll", "/b/B.dll"]);
        assert_eq!(twice, (vec!["/a/A.dll".into(), "/b/B.dll".into()], None));
    }

    #[test]
    fn an_order_that_turns_on_something_else_is_doubted() {
        let doubted = |dlls: &[&str]| sorted(dlls).1.is_some();
        // Letters outside ASCII matter only where the first difference is one.
        assert!(!doubted(&["/a/éa.dll", "/a/éb.dll"]));
        assert!(doubted(&["/a/é.dll", "/a/z.dll"]));
        assert!(!doubted(&["/é/a.dll", "/z/b.dll"]));
        // Nor do they where the compiler reads one before the other anyway.
        assert!(!doubted(&["/a/System.Xml.dll", "/a/é.dll"]));
        assert!(!doubted(&["/pj/1/a.dll", "/pj/2/b.dll"]));
        assert!(doubted(&["/pj/1/a.dll", "/pj/2/A.dll"]));
    }

    /// The order of two DLLs decides nothing if one of them opens no module.
    #[test]
    fn only_two_that_may_open_a_module_are_doubted() {
        let sdk = std::env::var_os("DOTNET_ROOT").expect("run under `nix develop`");
        let sdk = host_fs::read_dir(Path::new(&sdk).join("sdk"))
            .expect("list the SDKs")
            .map(|entry| entry.expect("list the SDKs").path())
            .find(|sdk| host_fs::metadata(sdk.join("FSharp/FSharp.Core.dll")).is_ok())
            .expect("an SDK with F#");
        let read = |file: &str| host_fs::read(sdk.join(file)).expect("read a file of the SDK");
        let core = read("FSharp/FSharp.Core.dll");
        let library = read("FSharp/FSharp.Build.dll");
        let no_fsharp = read("Microsoft.Build.dll");
        let doubted = |dlls: &[(&str, &[u8])]| {
            let root = tempfile::tempdir().unwrap();
            let mut paths = Vec::new();
            for (name, bytes) in dlls {
                let path = root.path().join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, bytes).unwrap();
                paths.push(path);
            }
            let observer = Unobserved::Harness.msbuild_observer();
            sort(&mut paths, &HashSet::new(), &observer).is_some()
        };
        for [a, b] in [["é.dll", "z.dll"], ["1/a.dll", "2/A.dll"]] {
            assert!(doubted(&[(a, &core), (b, &library)]));
            assert!(!doubted(&[(a, &core), (b, &no_fsharp)]));
            assert!(!doubted(&[(a, &no_fsharp), (b, &library)]));
            // One that we can't read may open something.
            assert!(doubted(&[(a, &core), (b, b"not an assembly")]));
        }
        // Two files of one assembly are next to each other in any order.
        assert!(!doubted(&[("1/a.dll", &core), ("2/a.dll", &core)]));
        // One that opens nothing may stand between two that do.
        assert!(doubted(&[
            ("Öl.dll", &core),
            ("ça.dll", &no_fsharp),
            ("école.dll", &library),
        ]));
    }
}
