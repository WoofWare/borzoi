//! How F# reads the arguments of a referenced library's active pattern.
//!
//! In `Above limit x`, `limit` is a parameter of the pattern and `x` a pattern
//! for its result, or both are the result's, or F# rejects the use. The
//! library's signature decides: what the recogniser takes is known exactly,
//! unlike a project's own ([`ActivePatternShape`](crate::ActivePatternShape)),
//! whose definition can write fewer parameters than its type takes.

use borzoi_assembly::{AssemblyIdentity, MethodLike, Primitive, TypeRef};

use crate::infer::method_may_be_rejected;

/// What a library's active pattern does with the arguments of its case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryPattern {
    /// F# may reject the use before it reads the arguments, or the reader
    /// can't tell which function has the name or what it takes.
    Undecided,
    /// One of several cases, as in `(|Even|Odd|)`. It takes no parameters.
    OneOfSeveral,
    /// `(|Scale|)`, which always matches.
    Total { parameters: usize },
    /// `(|DivBy|_|)`, which may not match.
    Partial {
        parameters: usize,
        result: PartialResult,
    },
}

/// What a partial active pattern gives when it matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartialResult {
    /// It returns a `bool`, so it has no result to match on.
    Bool,
    /// It returns a `unit option`, and a use may leave the result out.
    Unit,
    /// Anything else. For a type parameter, F# may let a use leave the result
    /// out, if its constraints allow `unit`. This doesn't say so.
    Value,
}

/// Which of the written arguments are parameters: the first `parameters`. The
/// one after them, if `result`, is the pattern for the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ArgumentSplit {
    pub(crate) parameters: usize,
    pub(crate) result: bool,
}

impl LibraryPattern {
    /// The recogniser `method`, a function of the assembly `declaring`, whose
    /// name says whether it is `total` and has a `single_case`.
    pub(crate) fn of(
        method: &MethodLike,
        declaring: &AssemblyIdentity,
        total: bool,
        single_case: bool,
    ) -> Self {
        let Some((taken, returned)) = method.curried(declaring) else {
            return LibraryPattern::Undecided;
        };
        // The last argument is the value that the pattern matches.
        let Some(parameters) = taken.checked_sub(1) else {
            return LibraryPattern::Undecided;
        };
        if method_may_be_rejected(method) {
            return LibraryPattern::Undecided;
        }
        match (single_case, total) {
            // F# rejects parameters of a pattern with several cases (FS0722).
            (false, _) if parameters > 0 => LibraryPattern::Undecided,
            (false, _) => LibraryPattern::OneOfSeveral,
            (true, true) => LibraryPattern::Total { parameters },
            (true, false) => LibraryPattern::Partial {
                parameters,
                result: PartialResult::of(returned, declaring),
            },
        }
    }

    /// How F# reads `written` arguments of the case, or `None` where it rejects
    /// that many (FS3868) or this can't tell.
    ///
    /// This is `TcPatLongIdentActivePatternCase`
    /// (`src/Compiler/Checking/Expressions/CheckExpressions.fs`).
    pub(crate) fn split(self, written: usize) -> Option<ArgumentSplit> {
        let with_result = written.checked_sub(1).map(|parameters| ArgumentSplit {
            parameters,
            result: true,
        });
        let all_parameters = ArgumentSplit {
            parameters: written,
            result: false,
        };
        match self {
            LibraryPattern::Undecided => None,
            LibraryPattern::OneOfSeveral => with_result.filter(|_| written == 1),
            // Given fewer, its result is a function of the rest.
            LibraryPattern::Total { parameters } => {
                with_result.filter(|_| written <= parameters + 1)
            }
            LibraryPattern::Partial { parameters, result } => match result {
                PartialResult::Bool => (written == parameters).then_some(all_parameters),
                PartialResult::Unit if written == parameters => Some(all_parameters),
                PartialResult::Unit | PartialResult::Value => {
                    with_result.filter(|_| written == parameters + 1)
                }
            },
        }
    }

    /// Whether every name in `written` arguments is a new one, as it is under a
    /// head that names no pattern.
    pub(crate) fn binds_all(self, written: usize) -> bool {
        self.split(written)
            .is_some_and(|split| split.parameters == 0)
    }
}

impl PartialResult {
    fn of(returned: &TypeRef, declaring: &AssemblyIdentity) -> Self {
        if matches!(returned, TypeRef::Primitive(Primitive::Bool)) {
            return PartialResult::Bool;
        }
        let inside = ["FSharpOption", "FSharpValueOption"]
            .into_iter()
            .find_map(
                |option| match fsharp_core_type(returned, declaring, option) {
                    Some([inside]) => Some(&inside.ty),
                    _ => None,
                },
            );
        match inside.and_then(|ty| fsharp_core_type(ty, declaring, "Unit")) {
            Some([]) => PartialResult::Unit,
            _ => PartialResult::Value,
        }
    }
}

/// The type arguments of `ty`, if it is FSharp.Core's `Microsoft.FSharp.Core`
/// type of this name, in a signature of the assembly `declaring`.
fn fsharp_core_type<'a>(
    ty: &'a TypeRef,
    declaring: &AssemblyIdentity,
    wanted: &str,
) -> Option<&'a [borzoi_assembly::NullableType]> {
    match ty {
        TypeRef::Named {
            assembly,
            namespace,
            name,
            type_args,
            ..
        } if name == wanted
            && namespace.iter().eq(["Microsoft", "FSharp", "Core"])
            && assembly.as_ref().unwrap_or(declaring).is_fsharp_core() =>
        {
            Some(type_args)
        }
        _ => None,
    }
}
