//! Read declarations, references and F# compiler data from an assembly.

use crate::ImportError;
use crate::doc_id::DocIdDialect;
use crate::model::{AssemblyIdentity, AssemblyProjectionSkips, Entity, TypeForwarder};

/// Queries you can make about one assembly. Import this trait to call its
/// methods on [`crate::Ecma335Assembly`].
pub trait EcmaView {
    /// The assembly's name, version and public key token.
    fn identity(&self) -> &AssemblyIdentity;

    /// The assemblies this one references. A type used in a signature can be
    /// declared in any of these assemblies.
    fn assembly_refs(&self) -> Vec<AssemblyIdentity>;

    /// List declarations at every level of accessibility, including those
    /// omitted from [`Self::enumerate_type_defs`]. Check [`crate::PickleLayer`]
    /// before ruling out a name that may exist only in the F# signature.
    fn existence_index(&self) -> Result<crate::ExistenceIndex, ImportError>;

    /// List the top-level types and report what the reader could not decode.
    /// Look for nested types in [`Entity::nested_types`] on the enclosing type.
    ///
    /// A successful call can still leave gaps. If a type seems to be missing,
    /// check [`AssemblyProjectionSkips::dropped_types`]. If a member seems to be
    /// missing, check [`Entity::skipped_members`] on its declaring type.
    /// [`AssemblyProjectionSkips::skipped_fsharp_overlays`] records F# information
    /// that the reader couldn't add to the .NET declarations.
    fn enumerate_type_defs_with_skips(
        &self,
    ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError>;

    /// List the top-level types as a friend of the assembly sees them: one
    /// that an `InternalsVisibleTo` of the assembly names. Everything a
    /// friend may use is [`crate::Access::Public`], and what it may not keeps
    /// its access, so this equals what
    /// [`Self::enumerate_type_defs_with_skips`] gives for the assembly built
    /// with its `internal` declarations public. It goes by what F# reads, so
    /// where F# lets a friend see a `private` declaration, so does the view:
    /// one at the assembly's root (in `namespace global`, or a file's
    /// top-level `module private`), which the F# signature records as it does
    /// an `internal` one, and any of an F# assembly built without its
    /// signature, which F# reads from the metadata.
    ///
    /// In an F# assembly, a member is a friend's only where the signature
    /// matches it one for one. Where the reader can't tell which of a
    /// type's or module's members a friend sees, it hides them and records
    /// their name in [`Entity::skipped_members`], as it does a member it
    /// couldn't decode, so that a lookup of that name gives no answer. It
    /// gives [`ImportError::FriendViewUnread`] for an F# assembly whose
    /// signature doesn't describe all of it, or a declaration a friend sees
    /// that it can't place on any row. Implementations that don't read
    /// friends' views give that error for every assembly, by default.
    fn enumerate_type_defs_as_friend_with_skips(
        &self,
    ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError> {
        Err(ImportError::FriendViewUnread {
            detail: "this reader doesn't read friends' views".to_string(),
        })
    }

    /// List the same types as [`Self::enumerate_type_defs_with_skips`] and
    /// discard the assembly-wide list of omissions. Each [`Entity`] still
    /// reports its own skipped members.
    fn enumerate_type_defs(&self) -> Result<Vec<Entity>, ImportError> {
        Ok(self.enumerate_type_defs_with_skips()?.0)
    }

    /// Return the namespaces and modules that F# opens implicitly in each
    /// file that references this assembly. For example, FSharp.Core uses
    /// these opens to make `printfn` available without an explicit `open`.
    ///
    /// Apply the paths in the order returned. A later open can hide a name
    /// introduced by an earlier one. Each path is the string supplied to an
    /// assembly-level `AutoOpen` attribute. You need to resolve it to find out
    /// whether it names a namespace or a module. An attribute without a string
    /// argument contributes no path. It's an error if we can't decode one of the
    /// attributes, because F# may still open what it names.
    fn assembly_auto_opens(&self) -> Result<Vec<String>, ImportError>;

    /// Find the destination assembly for each top-level type this assembly
    /// forwards. For example, a reference can name `netstandard` even when
    /// another assembly defines the type. Implementations that don't read
    /// forwarders return an empty list by default.
    fn type_forwarders(&self) -> Result<Vec<TypeForwarder>, ImportError> {
        Ok(Vec::new())
    }

    /// List assembly names for which binding may also depend on culture or
    /// manifest flags. The list covers this assembly and its references.
    ///
    /// For example, a reference can specify a particular culture or require
    /// Windows Runtime content. A matching name, version and public key token
    /// alone won't establish a match in those cases.
    ///
    /// `None` means the implementation didn't check. Treat every name as
    /// potentially qualified. `Some(vec![])` means it found none.
    fn qualified_names(&self) -> Option<Vec<String>> {
        None
    }

    /// Read the F# signature and optimisation resources, decompressing them
    /// when necessary. A DLL with no F# compiler data returns an empty list.
    ///
    /// An unknown resource format in either family gives
    /// [`ImportError::UnknownFSharpResource`]. A resource with a missing or
    /// unsupported interface data version gives [`ImportError::UnsupportedPickleVersion`].
    fn fsharp_resources(&self) -> Result<Vec<FSharpResource>, ImportError>;

    /// Choose the rules for looking up members in the assembly's XML
    /// documentation. F# uses [`DocIdDialect::FSharp`] even when the assembly
    /// was built with `--standalone` or has no readable F# signature.
    fn doc_id_dialect(&self) -> Result<DocIdDialect, ImportError>;
}

/// One F# compiler resource from [`EcmaView::fsharp_resources`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FSharpResource {
    /// The full resource name as stored in the manifest, e.g.
    /// `FSharpSignatureCompressedData.MyLib`.
    pub name: String,
    /// What the compiler stored and whether it compressed the original bytes.
    pub kind: ResourceKind,
    /// The uncompressed bytes, even when the resource name says `Compressed`.
    pub payload: Vec<u8>,
}

/// The kind of compiler data identified by a resource's manifest name.
///
/// When the compiler splits data across two streams, a name ending in `DataB`
/// before the dot identifies the second stream. FSharp.Core uses its own
/// `Info` prefixes. All variants expose uncompressed [`FSharpResource::payload`]
/// bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    /// `FSharpSignatureData.<name>` — uncompressed signature pickle.
    SignatureData,
    /// `FSharpSignatureDataB.<name>` — secondary uncompressed signature
    /// stream alongside the primary `SignatureData`.
    SignatureDataB,
    /// `FSharpSignatureCompressedData.<name>` — deflate-compressed pickle
    /// (F# ≥ 4.7).
    SignatureCompressedData,
    /// `FSharpSignatureCompressedDataB.<name>` — deflate-compressed
    /// secondary signature stream.
    SignatureCompressedDataB,
    /// `FSharpSignatureInfo.<name>`, the signature of FSharp.Core.
    SignatureDataFSharpCore,
    /// `FSharpOptimizationData.<name>` — uncompressed optimisation pickle
    /// (inline bodies, specialisation hints).
    OptimizationData,
    /// `FSharpOptimizationDataB.<name>` — secondary uncompressed
    /// optimisation stream.
    OptimizationDataB,
    /// `FSharpOptimizationCompressedData.<name>` — deflate-compressed
    /// optimisation pickle.
    OptimizationCompressedData,
    /// `FSharpOptimizationCompressedDataB.<name>` — deflate-compressed
    /// secondary optimisation stream.
    OptimizationCompressedDataB,
    /// `FSharpOptimizationInfo.<name>` — FSharp.Core-only uncompressed
    /// optimisation pickle.
    OptimizationDataFSharpCore,
}
