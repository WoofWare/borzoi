//! What inference says of a member whose name an internal one of its type shares (#999).
//!
//! F# finds a library's internal members if the library names the project as its friend. We
//! don't know whether it does, so such a use gets no answer. Each program here is checked
//! against a library in C# and one in F#, as their friend and as a stranger to them.

use crate::common::ext_scope::{Probe, check_files};
use crate::common::{ensure_assembly_fixture_built, ensure_existence_fixture_built};
use crate::common::{ensure_fsharp_core_dll, ensure_system_runtime_dll};
use crate::unmodelled_contributor_grid::env_of;

const INT: Option<&str> = Some("System.Int32");
const STRING: Option<&str> = Some("System.String");

/// An expression about `x : Heir`; the type that F# gives it in a project that is the
/// library's friend, and in another; and whether we give it one. `$` stands for the namespace.
const USES: &[(&str, Option<&str>, Option<&str>, bool)] = &[
    // The internal member is the nearer one.
    ("x.Renewed", STRING, INT, false),
    ("x.Renew ()", STRING, INT, false),
    // It is another overload.
    ("x.Overloaded 1", INT, INT, false),
    ("x.Overloaded \"\"", STRING, INT, false),
    ("$.Heir.Shared \"\"", STRING, INT, false),
    // There is none of the name. The C# class has a protected overload of the second.
    ("x.Plain", INT, INT, true),
    ("x.Alone ()", INT, INT, true),
];

/// Uses that only the C# library has.
const CSHARP_USES: &[(&str, Option<&str>, Option<&str>, bool)] =
    &[("$.Extensions.Tag \"\"", STRING, INT, false)];

#[test]
fn an_internal_member_withholds_a_public_one_of_its_name() {
    let (csharp, fsharp) = (
        ensure_assembly_fixture_built(),
        ensure_existence_fixture_built(),
    );
    for (library, namespace) in [(csharp, "Internals"), (fsharp, "Existence.Internals")] {
        let env = env_of(&[
            &ensure_fsharp_core_dll(),
            &ensure_system_runtime_dll(),
            library,
        ]);
        let more = if library == csharp { CSHARP_USES } else { &[] };
        let uses: Vec<_> = USES.iter().chain(more).collect();
        // The oracle names the assembly after the file.
        for (is_a_friend, file) in [
            (true, "InternalMembersFriend.fs"),
            (false, "InternalMembersStranger.fs"),
        ] {
            let mut source = String::from("module Uses\n\n");
            let mut probes = Vec::new();
            for (i, (used, ..)) in uses.iter().enumerate() {
                let (binder, text) = (format!("use{i}"), used.replace('$', namespace));
                source.push_str(&format!("let {binder} (x : {namespace}.Heir) = {text}\n"));
                probes.push(Probe {
                    file: 0,
                    binder,
                    text,
                });
            }
            let checked = check_files(&env, &[library], &[(file, source)], &probes);
            assert_eq!(
                checked.unsound,
                Vec::<String>::new(),
                "{namespace} in {file}"
            );
            for ((used, friends, strangers, is_answered), outcome) in
                uses.iter().zip(&checked.calls)
            {
                let theirs = if is_a_friend { friends } else { strangers };
                let ours = theirs.filter(|_| *is_answered);
                let found = (outcome.fcs.as_deref(), outcome.ours.as_deref());
                assert_eq!(found, (*theirs, ours), "{used} on {namespace} in {file}");
            }
        }
    }
}
