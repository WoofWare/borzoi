// Emit MemberRefAttr.dll: a type `Probe.Marked` whose custom attribute's
// constructor is a MemberRef whose parent is a *local* TypeDef
// (`Microsoft.FSharp.Core.AutoOpenAttribute`, declared in this assembly), and
// attributes whose types have some or all of the namespace in their names.
// Beside it, emit TwoFiles.dll, whose one type is in another file.
open System
open System.Reflection
open System.Reflection.Metadata
open System.Reflection.Metadata.Ecma335
open System.Reflection.PortableExecutable

let out = fsi.CommandLineArgs.[1]
let mb = MetadataBuilder()
let str (s: string) = mb.GetOrAddString s
mb.AddModule(0, str "MemberRefAttr.dll", mb.GetOrAddGuid(Guid("6f1c2e1a-0b5e-4c8e-9a51-2d7c1f0e4b33")), GuidHandle(), GuidHandle()) |> ignore
mb.AddAssembly(str "MemberRefAttr", Version(1, 0, 0, 0), StringHandle(), BlobHandle(), enum 0, AssemblyHashAlgorithm.Sha1) |> ignore
let corlib =
    mb.AddAssemblyReference(
        str "System.Runtime", Version(10, 0, 0, 0), StringHandle(),
        mb.GetOrAddBlob([| 0xb0uy; 0x3fuy; 0x5fuy; 0x7fuy; 0x11uy; 0xd5uy; 0x0auy; 0x3auy |]), enum 0, BlobHandle())
let objectRef = mb.AddTypeReference(corlib, str "System", str "Object")
let attributeRef = mb.AddTypeReference(corlib, str "System", str "Attribute")

let ctorSig =
    let b = BlobBuilder()
    BlobEncoder(b).MethodSignature(isInstanceMethod = true).Parameters(0, (fun r -> r.Void()), (fun _ -> ())) |> ignore
    mb.GetOrAddBlob b

// <Module>
mb.AddTypeDefinition(enum 0, StringHandle(), str "<Module>", EntityHandle(), MetadataTokens.FieldDefinitionHandle 1, MetadataTokens.MethodDefinitionHandle 1) |> ignore
// The local attribute type, with an abstract-free bodiless ctor (RVA 0, runtime-implemented).
let attrDef =
    mb.AddTypeDefinition(
        TypeAttributes.Public ||| TypeAttributes.Class, str "Microsoft.FSharp.Core", str "AutoOpenAttribute",
        attributeRef, MetadataTokens.FieldDefinitionHandle 1, MetadataTokens.MethodDefinitionHandle 1)
mb.AddMethodDefinition(
    MethodAttributes.Public ||| MethodAttributes.SpecialName ||| MethodAttributes.RTSpecialName ||| MethodAttributes.HideBySig,
    MethodImplAttributes.Runtime ||| MethodImplAttributes.Managed, str ".ctor", ctorSig, -1, MetadataTokens.ParameterHandle 1) |> ignore
let marked =
    mb.AddTypeDefinition(
        TypeAttributes.Public ||| TypeAttributes.Class ||| TypeAttributes.Abstract ||| TypeAttributes.Sealed,
        str "Probe", str "Marked", objectRef, MetadataTokens.FieldDefinitionHandle 1, MetadataTokens.MethodDefinitionHandle 2)
// The constructor spelled as a MemberRef on the local TypeDef.
let ctorRef = mb.AddMemberReference(attrDef, str ".ctor", ctorSig)
let attrBlob = mb.GetOrAddBlob([| 0x01uy; 0x00uy; 0x00uy; 0x00uy |])
mb.AddCustomAttribute(marked, ctorRef, attrBlob) |> ignore

// `Probe.Marked`'s methods (rows 2 and 3, after the attribute's constructor):
// `get_P`, the getter of a static property `P` that carries
// `ExtensionAttribute` on the property alone, and `Unread`, whose attribute's
// constructor is a MemberRef on a ModuleRef, an owner no reader can name.
let staticIntSig =
    let b = BlobBuilder()
    BlobEncoder(b).MethodSignature(isInstanceMethod = false).Parameters(0, (fun r -> r.Type().Int32()), (fun _ -> ())) |> ignore
    mb.GetOrAddBlob b
let getP =
    mb.AddMethodDefinition(
        MethodAttributes.Public ||| MethodAttributes.Static ||| MethodAttributes.SpecialName ||| MethodAttributes.HideBySig,
        MethodImplAttributes.Runtime ||| MethodImplAttributes.Managed, str "get_P", staticIntSig, -1, MetadataTokens.ParameterHandle 1)
let unread =
    mb.AddMethodDefinition(
        MethodAttributes.Public ||| MethodAttributes.Static ||| MethodAttributes.HideBySig,
        MethodImplAttributes.Runtime ||| MethodImplAttributes.Managed, str "Unread", staticIntSig, -1, MetadataTokens.ParameterHandle 1)
let elsewhere = mb.AddModuleReference(str "Elsewhere.dll")
let unreadableCtor = mb.AddMemberReference(elsewhere, str ".ctor", ctorSig)
mb.AddCustomAttribute(unread, unreadableCtor, attrBlob) |> ignore
let extensionRef = mb.AddTypeReference(corlib, str "System.Runtime.CompilerServices", str "ExtensionAttribute")
let extensionCtor = mb.AddMemberReference(extensionRef, str ".ctor", ctorSig)
let propertySig =
    let b = BlobBuilder()
    BlobEncoder(b).PropertySignature(isInstanceProperty = false).Parameters(0, (fun r -> r.Type().Int32()), (fun _ -> ())) |> ignore
    mb.GetOrAddBlob b
let property = mb.AddProperty(PropertyAttributes.None, str "P", propertySig)
mb.AddPropertyMap(marked, property) |> ignore
mb.AddMethodSemantics(property, MethodSemanticsAttributes.Getter, getP)
mb.AddCustomAttribute(property, extensionCtor, attrBlob) |> ignore

// F# goes by an attribute's whole name, whichever part of it is the namespace. So
// it opens what is in `Probe.OddlyMarked`, and takes this for a type provider's
// assembly. The design-time assembly that the attribute names doesn't exist. But it
// takes no nested type for such an attribute, so nothing opens `Probe.MarkedByNested`.
let fsharpCore =
    mb.AddAssemblyReference(
        str "FSharp.Core", Version(10, 0, 0, 0), StringHandle(),
        mb.GetOrAddBlob([| 0xb0uy; 0x3fuy; 0x5fuy; 0x7fuy; 0x11uy; 0xd5uy; 0x0auy; 0x3auy |]), enum 0, BlobHandle())
let mark (name: string) (attribute: TypeReferenceHandle) =
    let marked =
        mb.AddTypeDefinition(
            TypeAttributes.Public ||| TypeAttributes.Class ||| TypeAttributes.Abstract ||| TypeAttributes.Sealed,
            str "Probe", str name, objectRef, MetadataTokens.FieldDefinitionHandle 1, MetadataTokens.MethodDefinitionHandle 4)
    mb.AddCustomAttribute(marked, mb.AddMemberReference(attribute, str ".ctor", ctorSig), attrBlob) |> ignore
mark "OddlyMarked" (mb.AddTypeReference(fsharpCore, str "Microsoft.FSharp", str "Core.AutoOpenAttribute"))
let outer = mb.AddTypeReference(fsharpCore, str "Probe", str "Outer")
mark "MarkedByNested" (mb.AddTypeReference(outer, str "Microsoft.FSharp.Core", str "AutoOpenAttribute"))
let provider = mb.AddTypeReference(fsharpCore, StringHandle(), str "Microsoft.FSharp.Core.CompilerServices.TypeProviderAssemblyAttribute")
let stringCtorSig =
    let b = BlobBuilder()
    BlobEncoder(b).MethodSignature(isInstanceMethod = true)
        .Parameters(1, (fun r -> r.Void()), (fun p -> p.AddParameter().Type().String()))
    mb.GetOrAddBlob b
let designTime =
    let b = BlobBuilder()
    b.WriteUInt16 1us
    b.WriteSerializedString "No.Such.DesignTime"
    b.WriteUInt16 0us
    mb.GetOrAddBlob b
mb.AddCustomAttribute(EntityHandle.AssemblyDefinition, mb.AddMemberReference(provider, str ".ctor", stringCtorSig), designTime) |> ignore

let write (mb: MetadataBuilder) (out: string) =
    let pe = ManagedPEBuilder(PEHeaderBuilder(imageCharacteristics = Characteristics.Dll), MetadataRootBuilder(mb), BlobBuilder())
    let blob = BlobBuilder()
    pe.Serialize blob |> ignore
    IO.File.WriteAllBytes(out, blob.ToArray())
    printfn "wrote %s" out

write mb out

// `Elsewhere.Public`, and `Nested` in it, are in the file Other.netmodule.
let twoFiles = MetadataBuilder()
let name (s: string) = twoFiles.GetOrAddString s
twoFiles.AddModule(0, name "TwoFiles.dll", twoFiles.GetOrAddGuid(Guid("0b1c7f0e-93f1-4a53-8f0a-52b1de0c9a7d")), GuidHandle(), GuidHandle()) |> ignore
twoFiles.AddAssembly(name "TwoFiles", Version(1, 0, 0, 0), StringHandle(), BlobHandle(), enum 0, AssemblyHashAlgorithm.Sha1) |> ignore
twoFiles.AddTypeDefinition(enum 0, StringHandle(), name "<Module>", EntityHandle(), MetadataTokens.FieldDefinitionHandle 1, MetadataTokens.MethodDefinitionHandle 1) |> ignore
let otherFile = twoFiles.AddAssemblyFile(name "Other.netmodule", twoFiles.GetOrAddBlob [| 0uy |], true)
let exported = twoFiles.AddExportedType(TypeAttributes.Public, name "Elsewhere", name "Public", otherFile, 0)
twoFiles.AddExportedType(TypeAttributes.NestedPublic, StringHandle(), name "Nested", exported, 0) |> ignore
write twoFiles (IO.Path.Combine(nonNull (IO.Path.GetDirectoryName out), "TwoFiles.dll"))
