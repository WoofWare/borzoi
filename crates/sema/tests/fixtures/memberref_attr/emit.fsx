// Emit MemberRefAttr.dll: a type `Probe.Marked` whose custom attribute's
// constructor is a MemberRef whose parent is a *local* TypeDef
// (`Microsoft.FSharp.Core.AutoOpenAttribute`, declared in this assembly), and
// an assembly-level attribute whose type is `TypeProviderAssemblyAttribute`
// with its whole namespace moved into its name. Beside it, emit two more:
// TwoFiles.dll, whose one type is in another file; and OpenedType.dll, which has
// `Holder.Inside`, and two `AutoOpen` attributes. One names the class `Holder`, and the
// other a module that the assembly forwards to SemaExistenceFixture.dll.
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

// F# goes by the attribute's whole name, whichever part of it is the namespace, so
// it takes this for a type provider's assembly. No compiler writes a name like that,
// and the index only says that it could be any attribute. The design-time assembly
// that the attribute names doesn't exist.
let fsharpCore =
    mb.AddAssemblyReference(
        str "FSharp.Core", Version(10, 0, 0, 0), StringHandle(),
        mb.GetOrAddBlob([| 0xb0uy; 0x3fuy; 0x5fuy; 0x7fuy; 0x11uy; 0xd5uy; 0x0auy; 0x3auy |]), enum 0, BlobHandle())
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
let beside (name: string) = IO.Path.Combine(nonNull (IO.Path.GetDirectoryName out), name)
write twoFiles (beside "TwoFiles.dll")

let openedType = MetadataBuilder()
let own (s: string) = openedType.GetOrAddString s
let reference (name: string) =
    let token = openedType.GetOrAddBlob [| 0xb0uy; 0x3fuy; 0x5fuy; 0x7fuy; 0x11uy; 0xd5uy; 0x0auy; 0x3auy |]
    openedType.AddAssemblyReference(own name, Version(10, 0, 0, 0), StringHandle(), token, enum 0, BlobHandle())
openedType.AddModule(0, own "OpenedType.dll", openedType.GetOrAddGuid(Guid("7a1c2e1a-0b5e-4c8e-9a51-2d7c1f0e4b34")), GuidHandle(), GuidHandle()) |> ignore
openedType.AddAssembly(own "OpenedType", Version(1, 0, 0, 0), StringHandle(), BlobHandle(), enum 0, AssemblyHashAlgorithm.Sha1) |> ignore
let baseClass = openedType.AddTypeReference(reference "System.Runtime", own "System", own "Object")
let define (attributes: TypeAttributes) (ns: StringHandle) (name: string) (baseType: EntityHandle) =
    openedType.AddTypeDefinition(attributes, ns, own name, baseType, MetadataTokens.FieldDefinitionHandle 1, MetadataTokens.MethodDefinitionHandle 1)
define (enum 0) (StringHandle()) "<Module>" (EntityHandle()) |> ignore
let holder = define TypeAttributes.Public (own "OpenedByAttribute") "Holder" baseClass
let inside = define TypeAttributes.NestedPublic (StringHandle()) "Inside" baseClass
openedType.AddNestedType(inside, holder)
let autoOpen = openedType.AddTypeReference(reference "FSharp.Core", own "Microsoft.FSharp.Core", own "AutoOpenAttribute")
let takesAString =
    let b = BlobBuilder()
    BlobEncoder(b).MethodSignature(isInstanceMethod = true)
        .Parameters(1, (fun r -> r.Void()), (fun p -> p.AddParameter().Type().String()))
    openedType.GetOrAddBlob b
let forwarder: TypeAttributes = TypeAttributes.Public ||| enum 0x00200000
openedType.AddExportedType(forwarder, own "Existence.Kinds", own "Forwarded", reference "SemaExistenceFixture", 0) |> ignore
let opensByAttribute = openedType.AddMemberReference(autoOpen, own ".ctor", takesAString)
for path in [ "OpenedByAttribute.Holder"; "Existence.Kinds.Forwarded" ] do
    let b = BlobBuilder()
    b.WriteUInt16 1us
    b.WriteSerializedString path
    b.WriteUInt16 0us
    openedType.AddCustomAttribute(EntityHandle.AssemblyDefinition, opensByAttribute, openedType.GetOrAddBlob b) |> ignore
write openedType (beside "OpenedType.dll")
