/// The F# Compiler Service oracles the differential tests grade borzoi
/// against.
///
/// **Freshness of the resident project oracles** (`uses-project-batch`,
/// `xmldoc-batch`). One child answers many requests, and FCS and the CLR keep
/// what they read from a referenced assembly in process-wide state (caches
/// keyed by path and modification time or by path alone, files read beside
/// the assembly, a type provider's design-time assembly), not all of which
/// anything can clear. So a request is one of two kinds:
///
/// - A request whose inputs may change (`inputsMayChange`, sent by the paths
///   that read real projects: the corpus differential and the pinned
///   projects' source-doc differential) is served only as a child's first
///   request, and the child refuses every request after it
///   ([`admitProjectCheck`]); those callers start a fresh child per project.
///   Its answer is therefore the one a fresh process gives, and a file changed
///   *during* the request affects that request alone: the same exposure a
///   fresh fsc process has. The one-shot `uses-project` is such a request.
/// - Every other request reads fixtures the test suites generate, under the
///   precondition that a run never puts other bytes under a path an oracle
///   child has already read. A reference that holds other bytes than when the
///   child last read it refuses the request, naming the path
///   ([`assertFixtureReferencesUnchanged`]), rather than letting a cached
///   import of the old bytes answer. A type provider is refused
///   ([`refuseTypeProvider`]): the CLR never unloads its design-time assembly.
///   A file read beside a reference (a companion of a BCL or NuGet assembly)
///   changing during a run is outside the precondition, and not checked.
module FcsDump.Program

// The FCS public tokenizer API (`FSharpLexer`, `FSharpLexerFlags`,
// `FSharpTokenKind`) is annotated `[<Experimental>]`. Combined with the
// fsproj's TreatWarningsAsErrors that turns every reference into a build
// error; suppress just FS0057 for this file.
#nowarn "57"

open System
open System.IO
open System.Reflection
open System.Text.Json
open System.Text.Json.Serialization

open Microsoft.FSharp.Reflection

open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Syntax
open FSharp.Compiler.Symbols
open FSharp.Compiler.Symbols.FSharpExprPatterns
open FSharp.Compiler.Text
open FSharp.Compiler.Tokenization
open FSharp.Compiler.Xml

/// Compact JSON shape for `FSharp.Compiler.Text.pos`: `{Line, Col}`.
type PosConverter() =
    inherit JsonConverter<pos>()
    override _.Read(_, _, _) = failwith "fcs-dump: pos read not supported"
    override _.Write(writer, value, _options) =
        writer.WriteStartObject()
        writer.WriteNumber("Line", value.Line)
        writer.WriteNumber("Col", value.Column)
        writer.WriteEndObject()

/// Compact JSON shape for `FSharp.Compiler.Text.range`. Bypasses the
/// `StartRange`/`EndRange` self-properties on `range` which would otherwise
/// cycle the serializer.
type RangeConverter() =
    inherit JsonConverter<range>()
    override _.Read(_, _, _) = failwith "fcs-dump: range read not supported"
    override _.Write(writer, value, _options) =
        writer.WriteStartObject()
        writer.WriteString("File", value.FileName)
        writer.WritePropertyName("Start")
        writer.WriteStartObject()
        writer.WriteNumber("Line", value.StartLine)
        writer.WriteNumber("Col", value.StartColumn)
        writer.WriteEndObject()
        writer.WritePropertyName("End")
        writer.WriteStartObject()
        writer.WriteNumber("Line", value.EndLine)
        writer.WriteNumber("Col", value.EndColumn)
        writer.WriteEndObject()
        writer.WriteEndObject()

/// JSON shape for `System.Decimal`. The default System.Text.Json encoding
/// writes a decimal as a JSON number (e.g. `1.0` -> `1.0`), but downstream
/// JSON readers that round-trip through `f64` lose the trailing-zero scale
/// (`1.0m` and `1.00m` parse to different decimals and FCS preserves that
/// distinction). Emit the decimal as a JSON string using
/// `decimal.ToString(InvariantCulture)`, which preserves scale.
type DecimalConverter() =
    inherit JsonConverter<decimal>()
    override _.Read(_, _, _) = failwith "fcs-dump: decimal read not supported"
    override _.Write(writer, value, _options) =
        writer.WriteStringValue(value.ToString(System.Globalization.CultureInfo.InvariantCulture))

/// JSON shape for `System.Double` (FCS's `SynConst.Double`). The default
/// System.Text.Json encoding writes the shortest round-trippable *text*
/// (e.g. `1.5430806348152437`), but the downstream Rust harness reads that
/// number through `serde_json`, whose float parser is not always correctly
/// rounded — `1.5430806348152437` decodes one ULP low there, so a bit-exact
/// comparison against our own (correctly-rounded) parse spuriously diverges.
/// Emit the IEEE-754 bit pattern as an integer instead: `serde_json` reads
/// integers exactly, so no float text round-trip is involved and the compared
/// bits are precisely the ones FCS held. `DoubleToInt64Bits` is the natural
/// inverse of the Rust side's `f64::to_bits` (mod the `i64`/`u64` reinterpret).
type DoubleConverter() =
    inherit JsonConverter<double>()
    override _.Read(_, _, _) = failwith "fcs-dump: double read not supported"
    override _.Write(writer, value, _options) =
        writer.WriteNumberValue(System.BitConverter.DoubleToInt64Bits value)

/// JSON shape for `System.Single` (FCS's `SynConst.Single`). Same rationale as
/// [`DoubleConverter`] — emit the 32-bit IEEE-754 pattern as an integer so the
/// Rust harness reconstructs the exact `f32` bits without a float text parse.
type SingleConverter() =
    inherit JsonConverter<single>()
    override _.Read(_, _, _) = failwith "fcs-dump: single read not supported"
    override _.Write(writer, value, _options) =
        writer.WriteNumberValue(System.BitConverter.SingleToInt32Bits value)

/// JSON shape for `System.Char` (FCS's `SynConst.Char`). A .NET `char` is a
/// UTF-16 code unit, not necessarily a Unicode scalar value: recovery paths can
/// carry a lone surrogate such as U+D800. The default System.Text.Json string
/// encoding would replace that with U+FFFD, collapsing distinct code units.
/// Emit the raw 16-bit unit as a JSON number instead.
type CharConverter() =
    inherit JsonConverter<char>()
    override _.Read(_, _, _) = failwith "fcs-dump: char read not supported"
    override _.Write(writer, value, _options) =
        writer.WriteNumberValue(int value)

let private writeUtf16Units (writer: Utf8JsonWriter) (value: string) =
    writer.WriteStartArray()
    for ch in value do
        writer.WriteNumberValue(int ch)
    writer.WriteEndArray()

let private writeAdjacentTagWithStringUnits
    (writer: Utf8JsonWriter)
    (value: obj)
    (unionType: Type)
    (options: JsonSerializerOptions)
    (isStringPayload: string -> int -> bool)
    =
    let unionCase, fields = FSharpValue.GetUnionFields(value, unionType)
    writer.WriteStartObject()
    writer.WriteString("Case", unionCase.Name)
    if fields.Length > 0 then
        writer.WritePropertyName("Fields")
        writer.WriteStartArray()
        fields
        |> Array.iteri (fun i field ->
            if isStringPayload unionCase.Name i then
                match field with
                | :? string as s -> writeUtf16Units writer s
                | null -> writer.WriteNullValue()
                | other ->
                    failwithf
                        "fcs-dump: expected string payload for %s field %d, got %s"
                        unionCase.Name
                        i
                        (other.GetType().FullName)
            else
                match field with
                | null -> writer.WriteNullValue()
                | nonNull -> JsonSerializer.Serialize(writer, nonNull, nonNull.GetType(), options))
        writer.WriteEndArray()
    writer.WriteEndObject()

/// JSON shape for `SynConst.String`, preserving the raw UTF-16 code units of
/// FCS's .NET string payload. Other `SynConst` cases keep the same AdjacentTag
/// shape as `JsonFSharpConverter`.
type SynConstConverter() =
    inherit JsonConverter<SynConst>()
    override _.Read(_, _, _) = failwith "fcs-dump: SynConst read not supported"
    override _.Write(writer, value, options) =
        writeAdjacentTagWithStringUnits
            writer
            value
            typeof<SynConst>
            options
            (fun caseName fieldIndex -> caseName = "String" && fieldIndex = 0)

/// JSON shape for `SynInterpolatedStringPart.String`, preserving raw UTF-16
/// units for literal interpolation fragments.
type SynInterpolatedStringPartConverter() =
    inherit JsonConverter<SynInterpolatedStringPart>()
    override _.Read(_, _, _) =
        failwith "fcs-dump: SynInterpolatedStringPart read not supported"
    override _.Write(writer, value, options) =
        writeAdjacentTagWithStringUnits
            writer
            value
            typeof<SynInterpolatedStringPart>
            options
            (fun caseName fieldIndex -> caseName = "String" && fieldIndex = 0)

/// JSON shape for `SynInterpolationFormatting.Printf`, preserving the raw UTF-16
/// units of the specifier FCS peels off the literal before a hole (`%d{x}`).
type SynInterpolationFormattingConverter() =
    inherit JsonConverter<SynInterpolationFormatting>()
    override _.Read(_, _, _) =
        failwith "fcs-dump: SynInterpolationFormatting read not supported"
    override _.Write(writer, value, options) =
        writeAdjacentTagWithStringUnits
            writer
            value
            typeof<SynInterpolationFormatting>
            options
            (fun caseName fieldIndex -> caseName = "Printf" && fieldIndex = 0)

/// JSON shape for hash-directive string arguments (`#I`, `#load`, ...),
/// preserving their raw UTF-16 payload.
type ParsedHashDirectiveArgumentConverter() =
    inherit JsonConverter<ParsedHashDirectiveArgument>()
    override _.Read(_, _, _) =
        failwith "fcs-dump: ParsedHashDirectiveArgument read not supported"
    override _.Write(writer, value, options) =
        writeAdjacentTagWithStringUnits
            writer
            value
            typeof<ParsedHashDirectiveArgument>
            options
            (fun caseName fieldIndex -> caseName = "String" && fieldIndex = 0)

/// Normalised JSON shape for `PreXmlDoc`. The DU's `PreXmlDoc(pos, collector)`
/// case wraps an opaque `XmlDocCollector` whose state is private, so the
/// generic union converter would dump an empty record and silently drop the
/// XML doc content. `.ToXmlDoc(check=false, paramNamesOpt=None)` collapses
/// every case (Direct/Merge/Empty/Collector) into a flat `XmlDoc` with
/// `UnprocessedLines` and `Range`; emit that.
type PreXmlDocConverter() =
    inherit JsonConverter<PreXmlDoc>()
    override _.Read(_, _, _) = failwith "fcs-dump: PreXmlDoc read not supported"
    override _.Write(writer, value, options) =
        let xml = value.ToXmlDoc(false, None)
        writer.WriteStartObject()
        writer.WriteBoolean("IsEmpty", value.IsEmpty)
        writer.WritePropertyName("Lines")
        writer.WriteStartArray()
        for line in xml.UnprocessedLines do
            writer.WriteStringValue(line)
        writer.WriteEndArray()
        writer.WritePropertyName("Range")
        JsonSerializer.Serialize(writer, xml.Range, options)
        writer.WriteEndObject()

let private buildOptionsCore (indented: bool) =
    let o = JsonSerializerOptions(WriteIndented = indented)
    // System.Text.Json's default `MaxDepth = 64` is well below the
    // nesting depth of real F# ASTs (Program.fs itself blows past it),
    // so the dump aborts mid-serialise with `JsonException: object cycle
    // detected`. The AST is a tree, not a graph; bump the cap.
    o.MaxDepth <- 4096
    o.Converters.Add(RangeConverter())
    o.Converters.Add(PosConverter())
    o.Converters.Add(PreXmlDocConverter())
    o.Converters.Add(DecimalConverter())
    o.Converters.Add(DoubleConverter())
    o.Converters.Add(SingleConverter())
    o.Converters.Add(CharConverter())
    o.Converters.Add(SynConstConverter())
    o.Converters.Add(SynInterpolatedStringPartConverter())
    o.Converters.Add(SynInterpolationFormattingConverter())
    o.Converters.Add(ParsedHashDirectiveArgumentConverter())
    o.Converters.Add(JsonFSharpConverter(JsonUnionEncoding.AdjacentTag))
    o

let private buildOptions () = buildOptionsCore true
let private buildOptionsCompact () = buildOptionsCore false

let private isScriptPath (absolute: string) =
    let ext =
        match Path.GetExtension(absolute) with
        | null -> ""
        | e -> e.ToLowerInvariant()
    ext = ".fsx" || ext = ".fsscript"

// ============================================================================
// Script resolution.
// ============================================================================

/// FCS's diagnostic that it could not determine a script's .NET SDK
/// (`scriptSdkNotDetermined` and its siblings share the number).
let private sdkUndetermined = 3384

/// The line hostfxr prints when no installed SDK satisfies a `global.json`'s
/// pin, before it exits 155 (`SdkResolveFailure`).
let private hostfxrSdkCommandMarker = "  * You intended to execute a .NET SDK command:"

/// Whether `output` has [`hostfxrSdkCommandMarker`] as a whole line. A path
/// that `dotnet` prints in another message may hold the text, but it does not
/// make up the line.
let private reportsUnsatisfiedPin (output: string) : bool =
    output.Split('\n')
    |> Array.exists (fun line -> line.TrimEnd('\r') = hostfxrSdkCommandMarker)

/// How long the probe of [`sdkPinVerdict`] waits for `dotnet --version`: the
/// bound FCS's own run has (`FxResolver`).
let private sdkProbeTimeout = TimeSpan.FromSeconds 30.0

/// The `dotnet` FCS runs to find a script's SDK, found as FCS finds it
/// (`CompilerLocation.getDotnetHostPath`): `DOTNET_HOST_PATH` if it names a
/// file, else the `dotnet` three levels above the runtime's own assembly
/// directory. FCS goes on to search `PATH`; where neither of the first two
/// exists this answers `None`, which refuses.
let private dotnetHostAsFcsFindsIt () : string option =
    let exists (path: string) =
        try
            File.Exists path
        with _ ->
            false
    let name = if OperatingSystem.IsWindows() then "dotnet.exe" else "dotnet"
    match Option.ofObj (Environment.GetEnvironmentVariable "DOTNET_HOST_PATH") with
    | Some value when value <> "" && exists value -> Some value
    | _ ->
        match Option.ofObj (Path.GetDirectoryName(typeof<Int32>.Assembly.Location)) with
        | Some runtimeDir ->
            let candidate = Path.GetFullPath(Path.Combine(runtimeDir, "..", "..", "..", name))
            if exists candidate then Some candidate else None
        | None -> None

/// What `dotnet` says of the SDK a directory selects, when FCS could not
/// learn it.
type private SdkPinVerdict =
    /// `dotnet --version` exited 155 with hostfxr's own report
    /// ([`hostfxrSdkCommandMarker`]): no installed SDK satisfies the
    /// directory's pin, so FCS's fallback SDK is what any run in the
    /// directory checks against on this toolchain.
    | NoInstalledSdkSatisfiesThePin
    /// Anything else: the fallback SDK may not be the one the directory
    /// selects.
    | Undetermined of why: string

/// The directories [`probeSdkPin`] found [`NoInstalledSdkSatisfiesThePin`].
/// Only that verdict is kept: it is a function of the directory's
/// `global.json` and the installed SDKs, while an [`Undetermined`] one may be
/// a probe that met a loaded machine, and is asked again next time.
let private sdkPinVerdicts =
    System.Collections.Concurrent.ConcurrentDictionary<string, SdkPinVerdict>()

/// Run `dotnet --version` as FCS runs it for the directory `dir`: the same
/// host ([`dotnetHostAsFcsFindsIt`]), in `dir` if it exists and otherwise in
/// the current directory, without `MSBuildSDKsPath`, under the same bound.
/// FCS's message is never read: only this run's exit code and output decide.
let private probeSdkPin (dir: string) : SdkPinVerdict =
    match dotnetHostAsFcsFindsIt () with
    | None -> Undetermined "no dotnet host was found as FCS finds one"
    | Some host ->
        try
            let psi = System.Diagnostics.ProcessStartInfo(host, "--version")
            if Directory.Exists dir then
                psi.WorkingDirectory <- dir
            psi.RedirectStandardInput <- true
            psi.RedirectStandardOutput <- true
            psi.RedirectStandardError <- true
            psi.UseShellExecute <- false
            psi.Environment.Remove "MSBuildSDKsPath" |> ignore
            use p = new System.Diagnostics.Process(StartInfo = psi)
            if not (p.Start()) then
                Undetermined(sprintf "%s did not start" host)
            else
                p.StandardInput.Close()
                let stdout = p.StandardOutput.ReadToEndAsync()
                let stderr = p.StandardError.ReadToEndAsync()
                if not (p.WaitForExit sdkProbeTimeout) then
                    (try p.Kill true with _ -> ())
                    Undetermined(sprintf "%s --version did not exit within %O" host sdkProbeTimeout)
                elif not (System.Threading.Tasks.Task.WaitAll([| stdout :> System.Threading.Tasks.Task; stderr |], sdkProbeTimeout)) then
                    Undetermined(sprintf "%s --version's output did not end within %O" host sdkProbeTimeout)
                else
                    p.WaitForExit()
                    let reported =
                        reportsUnsatisfiedPin stdout.Result || reportsUnsatisfiedPin stderr.Result
                    if p.ExitCode = 155 && reported then
                        NoInstalledSdkSatisfiesThePin
                    else
                        Undetermined(
                            sprintf
                                "%s --version exited %d%s"
                                host
                                p.ExitCode
                                (if reported then "" else " without hostfxr's report of an unsatisfied pin")
                        )
        with ex ->
            Undetermined(sprintf "%s --version could not be run: %s" host ex.Message)

/// [`probeSdkPin`] of `dir`, asked again until it is
/// [`NoInstalledSdkSatisfiesThePin`] ([`sdkPinVerdicts`]).
let private sdkPinVerdict (dir: string) : SdkPinVerdict =
    match sdkPinVerdicts.TryGetValue dir with
    | true, verdict -> verdict
    | false, _ ->
        match probeSdkPin dir with
        | NoInstalledSdkSatisfiesThePin as verdict -> sdkPinVerdicts.GetOrAdd(dir, verdict)
        | undetermined -> undetermined

/// Why a script resolution of the file `path` whose diagnostics are `diags`
/// may not be answered from, or `None` when it may.
///
/// FCS finds a script's SDK by running `dotnet --version` in the script's
/// directory (`FxResolver`). When that fails it warns FS3384 and falls back to
/// the installed SDK whose directory name sorts last. That fallback stands
/// only where `dotnet` itself says no installed SDK satisfies the directory's
/// pin ([`sdkPinVerdict`]), a function of the `global.json` and the installed
/// SDKs. Any other failure (a `dotnet` killed, timed out or crashing, a
/// `global.json` it cannot read, no host) might have selected another SDK had
/// it run. The fallback does not depend on how FCS's own run failed, so a
/// probe that hears `dotnet` say so stands for that run however it failed.
/// FCS holds its run's failure for the directory until its caches are
/// cleared, so a directory whose `dotnet` failed for a passing reason, and
/// whose pin is satisfiable, is refused until then.
/// FS3384 also names FCS failing to read the chosen SDK's
/// `dotnet.runtimeconfig.json`, which this does not tell apart: a read of an
/// installed SDK's own file, failing only on a broken or changing install.
let private sdkRefusal (path: string) (diags: FSharp.Compiler.Diagnostics.FSharpDiagnostic list) : string option =
    if diags |> List.exists (fun d -> d.ErrorNumber = sdkUndetermined) then
        let dir = Option.ofObj (Path.GetDirectoryName path) |> Option.defaultValue ""
        match sdkPinVerdict dir with
        | NoInstalledSdkSatisfiesThePin -> None
        | Undetermined why ->
            Some(
                sprintf
                    "FS%04d: FCS could not learn which .NET SDK the script %s selects, and dotnet does not say that no installed SDK satisfies its directory's pin, so FCS's fallback SDK may not be it (%s)"
                    sdkUndetermined
                    path
                    why
            )
    else
        None

/// Script resolution of `sourceText` as though it were the file `path`, with
/// the SDK's references, as FCS reports it: the options and every diagnostic,
/// FS3384 included. The one place this oracle asks FCS to resolve a script,
/// and so to pick the .NET SDK its directory selects;
/// `fcs_dump_script_resolution_site` in `borzoi-sema`'s tests holds the source
/// to that. Read through [`scriptResolution`], which says whether it may be
/// answered from.
let private scriptResolutionAsReported
    (checker: FSharpChecker)
    (path: string)
    (sourceText: ISourceText)
    (otherFlags: string[])
    =
    checker.GetProjectOptionsFromScript(
        path,
        sourceText,
        assumeDotNetFramework = false,
        useSdkRefs = true,
        otherFlags = otherFlags)
    |> Async.RunSynchronously

/// A script resolution, and why it may not be answered from, or `None` when it
/// may ([`sdkRefusal`]).
type private ScriptResolution =
    { Options: FSharpProjectOptions
      Diagnostics: FSharp.Compiler.Diagnostics.FSharpDiagnostic list
      Refusal: string option }

/// [`scriptResolutionAsReported`] with its verdict. Only
/// `script-options-batch`, whose answer is the resolution itself, reads a
/// refused one; every other mode takes it through [`accepted`].
let private scriptResolution
    (checker: FSharpChecker)
    (path: string)
    (sourceText: ISourceText)
    (otherFlags: string[])
    : ScriptResolution
    =
    let opts, diags = scriptResolutionAsReported checker path sourceText otherFlags
    { Options = opts
      Diagnostics = diags
      Refusal = sdkRefusal path diags }

/// What a mode answers from: the resolution, refused where FCS's fallback SDK
/// may not be the one the script's directory selects. The refusal is an
/// exception, which each mode reports as it reports any: a `BatchError` line, a
/// file's `Ok: false`, a failed exit.
let private accepted (resolution: ScriptResolution) =
    match resolution.Refusal with
    | Some why -> failwith why
    | None -> resolution.Options, resolution.Diagnostics

/// The [`accepted`] [`scriptResolution`].
let private scriptOptions
    (checker: FSharpChecker)
    (path: string)
    (sourceText: ISourceText)
    (otherFlags: string[])
    =
    scriptResolution checker path sourceText otherFlags |> accepted

// ============================================================================
// Files that are not regular.
//
// Nothing fcs-dump reads, and nothing it lets FCS read (`RegularFilesOnly`),
// may be a file that is not regular: an open of a FIFO for reading waits for
// a writer for ever, and a device may be read without end. Two limits, stated
// here once:
//
// - The guard is Unix's. On Windows (which no CI lane runs) it takes a file
//   that exists and is neither a directory nor a device for regular, and a
//   named pipe is not caught; fcs-dump is not supported there.
// - The check and the open are two steps on a pathname, so a file replaced
//   between them is still opened: a race during one request, recorded as
//   https://github.com/WoofWare/borzoi/issues/1087, which the hostile-value
//   library's level-4 harness (replacing files during a request) exercises.
// ============================================================================

/// Refuse `path` unless it is a regular, non-empty file, links followed,
/// before anything opens it: opening a FIFO or a device blocks or reads
/// forever, and an assembly is never empty.
[<System.Runtime.InteropServices.DllImport("libSystem.Native", EntryPoint = "SystemNative_Stat")>]
extern int private systemNativeStat(
    [<System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.LPUTF8Str)>] string path,
    byte[] output)

/// Whether `path` is a regular file, links followed, on Unix: by the
/// runtime's own `stat` (`SystemNative_Stat`, whose `FileStatus` starts
/// `Flags`, `Mode`, with the file type normalised to `S_IFREG = 0x8000`), so
/// nothing has to open it to find out. Opening a FIFO or a device blocks or
/// reads forever.
let private isRegularFileOnUnix (path: string) =
    let status = Array.zeroCreate<byte> 512
    systemNativeStat (path, status) = 0 && (BitConverter.ToInt32(status, 4) &&& 0xF000) = 0x8000

/// [`isRegularFile`] on Windows, where `libSystem.Native` does not exist and
/// there are no FIFOs: a file that exists and is neither a directory nor a
/// device. Not exercised by any CI lane (none runs Windows).
let private isRegularFileOnWindows (path: string) =
    File.Exists path
    && (let attributes = File.GetAttributes path
        not (attributes.HasFlag FileAttributes.Directory || attributes.HasFlag FileAttributes.Device))

/// Whether `path` is a regular file, links followed, found out without
/// opening it ([`isRegularFileOnUnix`], [`isRegularFileOnWindows`]).
let private isRegularFile (path: string) =
    if OperatingSystem.IsWindows() then isRegularFileOnWindows path else isRegularFileOnUnix path

/// Refuse `path`, a file a request names as a `what` (a source, a
/// reference), if something exists there that is not a regular file once
/// links are followed ([`isRegularFile`]), before anything opens it: an open
/// of a FIFO for reading waits for a writer for ever, and a character device
/// may be read without end. The path is asked about as an open reads it,
/// normalised lexically, so that `missing/../x` is the `x` an open would
/// read. A path where nothing exists is left to the reader, which reports it
/// missing.
let private refuseUnlessRegular (what: string) (path: string) =
    let full = Path.GetFullPath path
    if (File.Exists full || Directory.Exists full) && not (isRegularFile full) then
        failwithf "%s %s is not a regular file" what path

/// The text of the file `path` names, refused unread unless it is a regular
/// file ([`refuseUnlessRegular`]): every file an op reads itself is read here.
let private readRegularText (path: string) : string =
    refuseUnlessRegular "file" path
    File.ReadAllText path

/// The bytes of the file `path` names, refused unread unless it is a regular
/// file ([`refuseUnlessRegular`]).
let private readRegularBytes (path: string) : byte[] =
    refuseUnlessRegular "file" path
    File.ReadAllBytes path

/// What [`RegularFilesOnly`] refused FCS since the answer in progress began.
/// FCS may turn a failed open into a diagnostic and go on (a script's `#r`),
/// so an answer computed while this is not empty describes a check FCS did not
/// carry out as asked, and is refused: in a batch mode by [`writeAnswer`], in
/// a one-shot mode by [`answerOnce`]. Those two are the only places an answer
/// leaves the process.
let private fcsRefusals = ResizeArray<string>()

/// Every checker this process made ([`liveChecker`]).
let private liveCheckers = ResizeArray<FSharpChecker>()

/// `checker`, recorded so that [`forgetEveryCheck`] can clear it. Every
/// checker is made through this.
let private liveChecker (checker: FSharpChecker) : FSharpChecker =
    liveCheckers.Add checker
    checker

/// Drop everything every live checker has kept. FCS keeps the check it made
/// around a refused open and would serve it to a later request without
/// opening the file again, so after a refusal nothing a checker holds may be
/// reused.
let private forgetEveryCheck () =
    for checker in liveCheckers do
        checker.InvalidateAll()
        checker.ClearLanguageServiceRootCachesAndCollectAndFinalizeAllTransients()

/// The refusal FCS met while the answer in progress was computed, if any.
let private fcsRefusal () : string option =
    if fcsRefusals.Count = 0 then
        None
    else
        Some(sprintf "FCS was refused a file it would have read: %s" fcsRefusals[0])

/// Write one batch request's answer line: `answer`, or `refuse message` if FCS
/// was refused a file while it was computed, after clearing every live
/// checker ([`forgetEveryCheck`]). Every batch mode writes its answers here,
/// and here the refusals are cleared for the next request.
let private writeAnswer (refuse: string -> string) (answer: string) =
    let line =
        match fcsRefusal () with
        | None -> answer
        | Some message ->
            forgetEveryCheck ()
            refuse message
    fcsRefusals.Clear()
    Console.Out.WriteLine(line)
    Console.Out.Flush()

/// Run `run`, a one-shot mode, holding back what it writes: written as it is
/// if FCS was refused no file meanwhile, and otherwise withheld, the refusal
/// said on standard error and the exit code 3.
let private answerOnce (run: unit -> int) : int =
    let stdout = Console.Out
    let held = new StringWriter()
    Console.SetOut held
    fcsRefusals.Clear()
    let code =
        try
            run ()
        finally
            Console.SetOut stdout
    match fcsRefusal () with
    | Some message ->
        eprintfn "fcs-dump: %s" message
        3
    | None ->
        stdout.Write(held.ToString())
        stdout.Flush()
        code

/// The caller's `<LangVersion>` pin (`BORZOI_FCS_LANGVERSION`, a single
/// canonical token such as `preview` / `7.0`), or `None` when unset. Applied to
/// `FSharpParsingOptions.LangVersionText` by [`withLangVersion`] so the *parse*
/// (hence the lex-filter's `StrictIndentation` feature gate, which governs both
/// the FS0058 severity and whether an offside push is kept) takes the requested
/// version. Unset means FCS's own default.
let private langVersionEnv () : string option =
    match Option.ofObj (Environment.GetEnvironmentVariable "BORZOI_FCS_LANGVERSION") with
    | None -> None
    | Some s when s.Trim() = "" -> None
    | Some s -> Some(s.Trim())

/// The `--langversion` switch a check pinned to `requested` takes, empty when
/// nothing is pinned. Every oracle that type-checks at a caller's version builds
/// its switch here and nowhere else.
///
/// FCS refuses a version below 8.0 as out of support (FS3880,
/// `LanguageVersion.IsVersionSupported`) unless `SKIP_VERSION_SUPPORTED_CHECK`
/// is `1`: a single-file check reports FS3880 and checks at FCS's default, and
/// a project check's script resolution fails outright. An oracle must check at
/// the version it was asked for, so a pin sets the variable. FCS reads it on
/// every options parse, and an oracle process only ever checks at versions it
/// was asked for, so leaving it set for the rest of the process is harmless.
let private pinnedLangVersionArgs (requested: string option) : string[] =
    match requested |> Option.map (fun s -> s.Trim()) with
    | Some s when s <> "" ->
        Environment.SetEnvironmentVariable("SKIP_VERSION_SUPPORTED_CHECK", "1")
        [| "--langversion:" + s |]
    | _ -> [||]

// ============================================================================
// Requests of the resident JSON ops (`file-batch`, `uses-project-batch`,
// `xmldoc-batch`), read strictly.
//
// A resident op answers each line it reads with one line, matched by
// position, so a line must be read as exactly one request or refused on its
// own line. And a field read leniently (a mistyped one taken as absent, an
// unknown one ignored, a duplicate resolved by whichever reader's rule) is a
// request the oracle answers otherwise than its caller asked. So each line is
// parsed into one typed request record, and anything else is refused: a line
// that is not UTF-8, a blank line, text around the JSON other than JSON
// whitespace, a value that is not an object, a key that occurs twice, a field
// the op does not take, a field of the wrong type, a reference that is not an
// absolute path, a symbol or version with blanks around it.
// ============================================================================

/// The fields of the request object on `line`, by name, read by `read` while
/// the document is alive. Fails, naming the reason, unless `line` is one JSON
/// object with nothing around it but JSON whitespace, each key once, and each
/// key one of `known`.
let private readRequest (known: string list) (line: string) (read: Map<string, JsonElement> -> 'R) : 'R =
    if String.IsNullOrWhiteSpace line then
        failwith "the line is blank: a request is one JSON object on one line"
    use doc = JsonDocument.Parse(line: string)
    let root = doc.RootElement
    if root.ValueKind <> JsonValueKind.Object then
        failwithf "the request is a JSON %O, not an object" root.ValueKind
    let mutable fields = Map.empty
    for property in root.EnumerateObject() do
        if fields.ContainsKey property.Name then
            failwithf "request: field %s given twice" property.Name
        if not (List.contains property.Name known) then
            failwithf
                "request: unknown field %s, which this op does not take (it takes %s)"
                property.Name
                (String.concat ", " known)
        fields <- Map.add property.Name property.Value fields
    read fields

/// The string field `name`, failing on another type.
let private stringField (fields: Map<string, JsonElement>) (name: string) : string option =
    match Map.tryFind name fields with
    | None -> None
    | Some v when v.ValueKind = JsonValueKind.String -> Some(nonNull (v.GetString()))
    | Some v -> failwithf "%s: expected a string, not a JSON %O" name v.ValueKind

/// The required string field `name`.
let private requiredString (fields: Map<string, JsonElement>) (name: string) : string =
    match stringField fields name with
    | Some s -> s
    | None -> failwithf "the request has no field %s" name

/// The array-of-strings field `name`, empty when absent, failing on another
/// type or on an element that is not a string.
let private stringsField (fields: Map<string, JsonElement>) (name: string) : string[] =
    match Map.tryFind name fields with
    | None -> [||]
    | Some v when v.ValueKind = JsonValueKind.Array ->
        v.EnumerateArray()
        |> Seq.map (fun e ->
            if e.ValueKind = JsonValueKind.String then
                nonNull (e.GetString())
            else
                failwithf "%s: expected a string, not a JSON %O" name e.ValueKind)
        |> Seq.toArray
    | Some v -> failwithf "%s: expected an array of strings, not a JSON %O" name v.ValueKind

/// The boolean field `name`, `false` when absent.
let private boolField (fields: Map<string, JsonElement>) (name: string) : bool =
    match Map.tryFind name fields with
    | None -> false
    | Some v when v.ValueKind = JsonValueKind.True -> true
    | Some v when v.ValueKind = JsonValueKind.False -> false
    | Some v -> failwithf "request: field %s must be true or false, not %s" name (v.GetRawText())

/// Whether the FCS this tool runs recognises `version` as a language version,
/// as its option parser (`setLanguageVersion`) does: `preview` in any case,
/// and otherwise FCS's own `LanguageVersion.ContainsVersion`, which is
/// internal and so read by reflection (and which answers `false` for
/// `preview`). A version FCS does not recognise is not one it checks at: it
/// reports an option error that no projection carries, and checks at its
/// default.
let private fcsRecognisesLanguageVersion : string -> bool =
    let languageVersion =
        nonNull (typeof<FSharpChecker>.Assembly.GetType("FSharp.Compiler.Features+LanguageVersion", true))
    let containsVersion =
        nonNull (
            languageVersion.GetMethod(
                "ContainsVersion",
                BindingFlags.Static ||| BindingFlags.Public ||| BindingFlags.NonPublic
            )
        )
    fun version ->
        String.Equals(version, "preview", StringComparison.OrdinalIgnoreCase)
        || (containsVersion.Invoke(null, [| box version |]) |> unbox<bool>)

/// The `langversion` field: a version, or `null` or absent for FCS's
/// default. A version is letters, digits and dots (`8.0`, `latest`,
/// `preview`): anything else is refused before it reaches FCS's switch, where
/// `?` would print the known versions to the answer stream and exit.
let private langVersionField (fields: Map<string, JsonElement>) : string option =
    match Map.tryFind "langversion" fields with
    | Some v when v.ValueKind = JsonValueKind.Null -> None
    | _ ->
        match stringField fields "langversion" with
        | Some s when s = "" || not (s |> Seq.forall (fun c -> Char.IsAsciiLetterOrDigit c || c = '.')) ->
            failwithf "the field langversion is %A, which is no language version" s
        | Some s when not (fcsRecognisesLanguageVersion s) ->
            failwithf "the field langversion is %A, which this FCS does not recognise" s
        | other -> other

/// The `-o:` switch that makes FCS name the checked assembly `name`, as fsc
/// names it after its output file (`TcConfigBuilder.DecideNames`): empty for
/// no name, when FCS names it after the last source file. The path is never
/// written, as a check writes no output. A referenced library's
/// `InternalsVisibleTo` is matched against this name (`AddNonLocalCcu` in
/// CheckDeclarations.fs), so a check of a real project needs its real name.
/// A name that does not come back from the file name it gives is refused.
let private assemblyNameArgs (dir: string) (name: string option) : string[] =
    match name with
    | None -> [||]
    | Some name ->
        let out = Path.Combine(dir, name + ".dll")
        if name = ""
           || name |> Seq.exists (fun c -> Char.IsControl c || c = '/' || c = '\\')
           || Path.GetFileNameWithoutExtension out <> name then
            failwithf "the assembly name %A has no output file that FCS names it by" name
        [| "-o:" + out |]

/// Whether `switch` names the output file (`-o:`, `--out:`, or the `/`
/// spellings), as script resolution never should: a check's assembly name
/// comes from [`assemblyNameArgs`] alone.
let private isOutputSwitch (switch: string) =
    [ "-o:"; "/o:"; "--out:"; "/out:" ] |> List.exists switch.StartsWith

/// The `assemblyName` field: the name the project's build gives its assembly
/// (MSBuild's `$(TargetName)`), or absent for FCS's default. Checked when its
/// switch is made ([`assemblyNameArgs`]).
let private assemblyNameField (fields: Map<string, JsonElement>) : string option =
    stringField fields "assemblyName"

/// `path`, which a request field `name` names, if it means one file whatever
/// the oracle's working directory.
let private absoluteField (name: string) (path: string) : string =
    // `IsPathFullyQualified`, not `IsPathRooted`: see [`refArg`].
    if not (Path.IsPathFullyQualified path) then
        failwithf "the field %s names %s, which is not an absolute path" name path
    path

/// The `refs` field: absolute paths, each passed to FCS exactly as written.
let private refsField (fields: Map<string, JsonElement>) : string list =
    stringsField fields "refs" |> Array.map (absoluteField "refs") |> Array.toList

/// The `paths` field: at least one path, each read against the oracle's
/// working directory, which is its caller's.
let private pathsField (fields: Map<string, JsonElement>) : string[] =
    match stringsField fields "paths" with
    | [||] -> failwith "the request names no paths"
    | paths -> paths

/// The `defines` field: symbols, each passed to FCS as written. A blank one,
/// or one with blanks around it, is refused: fsc given `--define: A ` does not
/// define `A`, and a reader that trimmed it would.
let private definesField (fields: Map<string, JsonElement>) : string[] =
    stringsField fields "defines"
    |> Array.map (fun d ->
        if String.IsNullOrWhiteSpace d || d.Trim() <> d then
            failwithf "the field defines holds %A, which is no symbol" d
        d)

/// A request of a project-check op (`uses-project-batch`, `xmldoc-batch`):
/// `{ "paths": [<abs>…], "refs": [<abs dll>…]?, "defines": [<sym>…]?,
/// "langversion": <text|null>?, "assemblyName": <name>?,
/// "exclusiveRefs": <bool>?, "inputsMayChange": <bool>? }`.
type private ProjectRequest =
    { Paths: string[]
      Refs: string list
      Defines: string[]
      LangVersion: string option
      /// The project's assembly name ([`assemblyNameField`]).
      AssemblyName: string option
      /// `refs` is the whole reference set (`--noframework`).
      ExclusiveRefs: bool
      /// The inputs may change during a run (see the module doc).
      InputsMayChange: bool
      /// Whether each record carries `SymbolNumbers` ([`numberedSymbolUse`]).
      SymbolNumbers: bool }

let private projectRequestFields =
    [ "paths"; "refs"; "defines"; "langversion"; "assemblyName"; "exclusiveRefs"; "inputsMayChange" ]

let private projectRequestIn (fields: Map<string, JsonElement>) : ProjectRequest =
    { Paths = pathsField fields
      Refs = refsField fields
      Defines = definesField fields
      LangVersion = langVersionField fields
      AssemblyName = assemblyNameField fields
      ExclusiveRefs = boolField fields "exclusiveRefs"
      InputsMayChange = boolField fields "inputsMayChange"
      SymbolNumbers = boolField fields "symbolNumbers" }

/// A project request. `symbolNumbers` is a field only where
/// `takesSymbolNumbers` (`uses-project-batch`): every other op refuses it
/// rather than ignore it.
let private projectRequestOf (takesSymbolNumbers: bool) (line: string) : ProjectRequest =
    let known = projectRequestFields @ (if takesSymbolNumbers then [ "symbolNumbers" ] else [])
    readRequest known line projectRequestIn

/// A `name-tables-batch` request: a project-check request, with what to print
/// of F#'s name tables. `names` keeps only the entries for these names, and
/// `usesPerFile` prints the tables at no more than that many uses of each
/// file, evenly spread over it. `"all"` is for all of them. That's a great deal,
/// so a request has to say it: neither field may be absent.
type private NameTablesRequest =
    { Project: ProjectRequest
      Names: Set<string> option
      UsesPerFile: int option }

let private nameTablesRequest (line: string) : NameTablesRequest =
    let isAll (v: JsonElement) =
        v.ValueKind = JsonValueKind.String && v.GetString() = "all"
    readRequest (projectRequestFields @ [ "names"; "usesPerFile" ]) line (fun fields ->
        { Project = projectRequestIn fields
          Names =
            match Map.tryFind "names" fields with
            | None -> failwith "names: missing"
            | Some v when isAll v -> None
            | Some _ -> Some(Set.ofArray (stringsField fields "names"))
          UsesPerFile =
            match Map.tryFind "usesPerFile" fields with
            | None -> failwith "usesPerFile: missing"
            | Some v when isAll v -> None
            | Some v ->
                match v.ValueKind = JsonValueKind.Number, v.TryGetInt32() with
                | true, (true, n) when n > 0 -> Some n
                | _ -> failwithf "usesPerFile: expected a positive number, not %s" (v.GetRawText()) })

/// What a `file-batch` request checks: one file, or (`types-project`) a
/// project of several.
type private FileTarget =
    | OneFile of path: string
    | Project of paths: string[]

/// A `file-batch` request: `{ "kind": <projection>, "path": <abs>, "refs":
/// [<abs dll>…]?, "langversion": <text|null>? }`, or for `types-project`
/// `paths` in place of `path`.
type private FileRequest =
    { Kind: string
      Target: FileTarget
      Refs: string list
      LangVersion: string option }

let private fileRequest (line: string) : FileRequest =
    readRequest [ "kind"; "path"; "paths"; "refs"; "langversion" ] line (fun fields ->
        let kind = requiredString fields "kind"
        let target =
            match kind, Map.containsKey "path" fields, Map.containsKey "paths" fields with
            | "types-project", false, true when langVersionField fields <> None ->
                failwith "a types-project request checks at FCS's default language version, and takes no langversion"
            | "types-project", false, true -> Project(pathsField fields)
            | "types-project", _, _ -> failwith "a types-project request names its files in paths, and no path"
            | _, true, false -> OneFile(requiredString fields "path")
            | _, _, _ -> failwithf "a %s request names its file in path, and no paths" kind
        { Kind = kind
          Target = target
          Refs = refsField fields
          LangVersion = langVersionField fields })

/// The `-r:` switches of a request's `refs`, each path as the request wrote
/// it ([`refsField`] has checked it is absolute).
let private requestRefArgs (refs: string list) : string[] =
    refs |> List.map (fun p -> "-r:" + p) |> List.toArray

/// Answer each line of standard input with `respond`'s one line, a blank line
/// included, until the input ends. A line ends at a line feed (a carriage
/// return before it is the line end's); a carriage return anywhere else is
/// JSON whitespace, as it is to every JSON writer. A line that is not UTF-8
/// is refused: decoded leniently, its bytes would become U+FFFD, and a path
/// holding them another path.
let private answerEachLine (respond: string -> string) =
    let utf8 = System.Text.UTF8Encoding(false, true)
    use input = new BufferedStream(Console.OpenStandardInput())
    let line = ResizeArray<byte>()
    let answer () =
        let bytes = line.ToArray()
        line.Clear()
        let bytes =
            if bytes.Length > 0 && bytes[bytes.Length - 1] = 13uy then
                Array.sub bytes 0 (bytes.Length - 1)
            else
                bytes
        let reply =
            match (try Ok(utf8.GetString bytes) with ex -> Error ex.Message) with
            | Ok text -> respond text
            | Error why ->
                JsonSerializer.Serialize(
                    {| BatchError = sprintf "the line is not UTF-8: %s" why |},
                    buildOptionsCompact ()
                )
        writeAnswer (fun message -> JsonSerializer.Serialize({| BatchError = message |}, buildOptionsCompact ())) reply
    let mutable next = input.ReadByte()
    while next >= 0 do
        if next = 10 then answer () else line.Add(byte next)
        next <- input.ReadByte()
    if line.Count > 0 then answer ()

/// The properties of JSON object `e`, refusing a value that is not an object,
/// a property not in `allowed` and a property given twice: an unknown or
/// repeated field is a request for something the parser does not do.
let private strictObject (where: string) (allowed: string list) (e: JsonElement) =
    if e.ValueKind <> JsonValueKind.Object then
        failwithf "%s: expected an object" where
    let seen = System.Collections.Generic.Dictionary<string, JsonElement>()
    for p in e.EnumerateObject() do
        if not (List.contains p.Name allowed) then
            failwithf "%s: unknown field %s" where p.Name
        if not (seen.TryAdd(p.Name, p.Value)) then
            failwithf "%s: field %s given twice" where p.Name
    seen

let private strictString (where: string) (e: JsonElement) : string =
    match e.ValueKind with
    | JsonValueKind.String -> Option.ofObj (e.GetString()) |> Option.defaultValue ""
    | _ -> failwithf "%s: expected a string" where

let private strictArray (where: string) (e: JsonElement) : JsonElement list =
    match e.ValueKind with
    | JsonValueKind.Array -> e.EnumerateArray() |> Seq.toList
    | _ -> failwithf "%s: expected an array" where

/// Apply the [`langVersionEnv`] pin to a parsing-options record's
/// `LangVersionText`, leaving it untouched when unset.
let private withLangVersion (opts: FSharpParsingOptions) : FSharpParsingOptions =
    match langVersionEnv () with
    | None -> opts
    | Some v -> { opts with LangVersionText = v }

let private dumpAst (absolute: string) (defines: string list) =
    let text = readRegularText absolute
    let sourceText = SourceText.ofString text
    let checker = liveChecker (FSharpChecker.Create())
    let isScript = isScriptPath absolute

    let parsingOptions0, _ =
        checker.GetParsingOptionsFromCommandLineArgs(
            [ absolute ],
            isInteractive = isScript)

    // Thread the requested conditional-compilation symbols so `#if FOO`
    // selects the active branch the caller intends. For a `.fs` file the
    // command-line options carry no defines, so this is the full set FCS
    // sees (plus its implicit editing defines, which our fixtures avoid).
    let parsingOptions =
        { parsingOptions0 with
            ConditionalDefines = defines }
        |> withLangVersion

    let parseResults =
        checker.ParseFile(absolute, sourceText, parsingOptions, userOpName = "fcs-dump")
        |> Async.RunSynchronously

    let payload =
        {| ParseTree = parseResults.ParseTree
           Diagnostics =
               parseResults.Diagnostics
               |> Array.map (fun d ->
                   {| Severity = d.Severity.ToString()
                      Message = d.Message
                      ErrorNumber = d.ErrorNumber
                      Range = d.Range |})
           ParseHadErrors = parseResults.ParseHadErrors
           IsScript = isScript |}

    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// Batch AST dump. Reads file paths from stdin, one per line, and emits one
/// JSON object per file to stdout (JSONL) carrying the same payload as the
/// single-file [`dumpAst`] plus a `Path` field for correlation. On per-file
/// failure emits `{Path, Error}` so the consumer can correlate without
/// aborting the batch. Amortises the ~150 ms .NET startup *and* the
/// `FSharpChecker` construction over a whole corpus run.
///
/// Equivalent to running single-file `ast` on each path: `ConditionalDefines`
/// stays empty and FCS's service parser supplies the implicit per-file-kind
/// symbols (`COMPILED`/`EDITING` for `.fs`/`.fsi`, `INTERACTIVE`/`EDITING` for
/// `.fsx`). The Rust differential sweep
/// (`crates/cst/tests/parser_corpus_diff.rs`) defines the matching `.fs`/`.fsi`
/// set so the two compare like-for-like.
///
/// A line may be `<path><TAB><langversion>`, which parses that file at that
/// `<LangVersion>`, overriding `BORZOI_FCS_LANGVERSION`.
let private dumpAstBatchCore () =
    let options = buildOptionsCompact ()
    let checker = liveChecker (FSharpChecker.Create())

    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let request = (Option.ofObj line |> Option.defaultValue "").Trim()
        let path, requestLangVersion =
            match request.LastIndexOf '\t' with
            | -1 -> request, None
            | i -> request.Substring(0, i), Some(request.Substring(i + 1))
        if path <> "" then
            // Serialise *inside* the guard: a deeply-nested AST can make
            // System.Text.Json throw (or, beyond the stack, overflow — see
            // `dumpAstBatch`), and one bad file must not abort the batch.
            let json =
                try
                    let absolute = Path.GetFullPath path
                    let text = readRegularText absolute
                    let sourceText = SourceText.ofString text
                    let isScript = isScriptPath absolute
                    let parsingOptions0, _ =
                        checker.GetParsingOptionsFromCommandLineArgs(
                            [ absolute ],
                            isInteractive = isScript)
                    // Keep `ConditionalDefines` empty, exactly as single-file
                    // `dumpAst` does: `FSharpChecker.ParseFile` (the service
                    // parser) then adds the implicit symbols for the file kind
                    // itself — `COMPILED` + `EDITING` for a compiled `.fs`/`.fsi`,
                    // `INTERACTIVE` + `EDITING` for a `.fsx` script. The Rust
                    // differential sweep defines the matching `.fs`/`.fsi` set.
                    // (Forcing a symbol here would instead desync `.fsx` from the
                    // single-file dump.)
                    let parsingOptions =
                        let opts = { parsingOptions0 with ConditionalDefines = [] } |> withLangVersion
                        match requestLangVersion with
                        | None -> opts
                        | Some v -> { opts with LangVersionText = v }
                    let parseResults =
                        checker.ParseFile(absolute, sourceText, parsingOptions, userOpName = "fcs-dump-ast-batch")
                        |> Async.RunSynchronously
                    let payload =
                        {| Path = path
                           ParseTree = parseResults.ParseTree
                           Diagnostics =
                               parseResults.Diagnostics
                               |> Array.map (fun d ->
                                   {| Severity = d.Severity.ToString()
                                      Message = d.Message
                                      ErrorNumber = d.ErrorNumber
                                      Range = d.Range |})
                           ParseHadErrors = parseResults.ParseHadErrors
                           IsScript = isScript |}
                    JsonSerializer.Serialize(payload, options)
                with ex ->
                    JsonSerializer.Serialize({| Path = path; Error = ex.Message |}, options)
            writeAnswer (fun message -> JsonSerializer.Serialize({| Path = path; Error = message |}, options)) json
        line <- Console.In.ReadLine()

/// Batch AST dump driver. Runs [`dumpAstBatchCore`] on a thread with a large
/// stack: `System.Text.Json` recurses ~5 native frames per JSON nesting level,
/// and the corpus contains files whose ASTs nest ~1000 levels deep — enough to
/// overflow the default 1 MB stack and kill the whole batch (an uncatchable
/// `StackOverflowException`). 512 MB clears that by orders of magnitude.
let private dumpAstBatch () =
    let mutable captured : exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try dumpAstBatchCore ()
                with ex -> captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

/// Parse-only throughput benchmark. Reads file paths from stdin (one per line),
/// loads every file into memory and precomputes its `FSharpParsingOptions`
/// ONCE, then parses the whole set `iterations` times. Per-iteration wall time
/// goes to stderr; a checksum + file count to stdout.
///
/// Only the `ParseFile` loop is timed — file IO and option building happen once
/// up front, outside the timed region — so this measures parsing, not the
/// harness. Mirrors [`dumpAstBatchCore`]'s empty `ConditionalDefines` +
/// implicit per-file-kind symbols so the parsed set matches the Rust-side
/// `parse_bench` example like-for-like.
///
/// `cache` selects what is measured:
///   * `false` — the `FSharpChecker` parse cache is disabled, so every call is
///     a real from-scratch parse (the like-for-like comparison against a Rust
///     parse that has no cache). .NET startup + JIT are paid by iteration 1;
///     iterations 2+ are JIT-warm.
///   * `true` — the parse cache is enabled and `FCS_ParseFileCacheSize` (default
///     2) is raised before the `FSharpChecker` is built so the whole input set
///     stays resident. Iteration 1 populates the cache; iterations 2+ are served
///     from it.
///
///     CAVEAT — a large resident set does NOT measure realistic cache-hit
///     latency. FCS's `MruCache` (`AgedLookup`, InternalCollections.fs) is
///     F#-`list`-backed: every hit runs `FilterAndHold` + `Promote` +
///     `AssignWithStrength`, each an O(resident) list rebuild. So a whole-corpus
///     cached pass is O(n^2) and its per-file time is dominated by MRU
///     bookkeeping, not by handing back a parse. Per-file hit latency measured
///     this way (µs/file): ~10 at 2 files, ~22 at 16, ~39 at 128, ~89 at 1024,
///     ~650 at 6344. FCS's cache is a small working-set cache (default 2), so
///     feed this mode a SMALL working set — the files an editor would keep open
///     — for a representative hit latency (~10–20 µs/file, far below a
///     from-scratch parse). The whole-corpus figure is a scaling probe, not a
///     headline number.
///
/// The `parses=` column reports the number of *real* parse operations that hit
/// the parser this iteration. `FSharpChecker.ActualParseFileCount` increments
/// only on a cache-enabled miss (the uncached branch parses directly without
/// touching it), so the counter is meaningful only under `cache = true`; there
/// it is ~one-per-file on iteration 1 and 0 thereafter, proving the warm
/// iterations are genuine hits rather than silent evictions. Under
/// `cache = false` every non-failing file is parsed, so `parses=` is derived as
/// `files - fails` instead (a flat ~one-per-file every iteration).
let private parseBenchCore (cache: bool) (iterations: int) =
    // Must precede FSharpChecker.Create(): `parseFileCacheSize` is read from the
    // environment when the background compiler's MRU cache is constructed. The
    // default (2) would evict every entry long before the next pass re-requested
    // it, turning a warm-cache sweep into all misses. Raising it keeps the input
    // resident — but note the O(resident) per-hit cost documented above: this is
    // for holding a small working set, not the whole corpus.
    if cache then
        Environment.SetEnvironmentVariable("FCS_ParseFileCacheSize", "1000000")

    let checker = liveChecker (FSharpChecker.Create())

    // Strict UTF-8 decoder: throws on invalid bytes (so a UTF-16 / code-page
    // file is skipped, not silently re-encoded) and does not strip a BOM.
    // Mirrors the Rust side's `String::from_utf8`, so both benchmarks parse the
    // identical file set with byte-identical source rather than diverging on the
    // corpus's handful of non-UTF-8 files.
    let utf8Strict = System.Text.UTF8Encoding(false, true)

    let cases = ResizeArray<string * ISourceText * FSharpParsingOptions>()
    let mutable nonUtf8 = 0
    let mutable ioErr = 0
    let mutable totalBytes = 0L
    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let path = (Option.ofObj line |> Option.defaultValue "").Trim()
        if path <> "" then
            try
                let absolute = Path.GetFullPath path
                let bytes = readRegularBytes absolute
                let decoded = utf8Strict.GetString(bytes)
                // Strip a leading UTF-8 BOM (kept by GetString) so FCS parses
                // BOM-free source, as its real consumers do; the Rust side strips
                // the same, keeping the parsed source byte-identical.
                let text =
                    if decoded.Length > 0 && int decoded.[0] = 0xFEFF then
                        decoded.Substring(1)
                    else
                        decoded
                totalBytes <- totalBytes + int64 (System.Text.Encoding.UTF8.GetByteCount text)
                let sourceText = SourceText.ofString text
                let isScript = isScriptPath absolute
                let parsingOptions0, _ =
                    checker.GetParsingOptionsFromCommandLineArgs([ absolute ], isInteractive = isScript)
                let parsingOptions =
                    { parsingOptions0 with ConditionalDefines = [] } |> withLangVersion
                cases.Add(absolute, sourceText, parsingOptions)
            with
            | :? System.Text.DecoderFallbackException -> nonUtf8 <- nonUtf8 + 1
            | _ -> ioErr <- ioErr + 1
        line <- Console.In.ReadLine()

    eprintfn
        "fcs: loaded %d files (%d bytes); skipped %d non-utf8, %d io-err; cache=%b"
        cases.Count
        totalBytes
        nonUtf8
        ioErr
        cache

    // FCS's MruCache is O(resident) per hit (see the doc comment). Past a small
    // working set the per-file hit time is dominated by MRU list bookkeeping, not
    // by handing back a parse, so a large-resident cached run is a scaling probe,
    // not a realistic hit-latency figure.
    if cache && cases.Count > 64 then
        eprintfn
            "fcs: WARNING cache=true with %d resident files — per-hit cost is O(resident); this measures MRU churn, not realistic cache-hit latency (use a small working set)"
            cases.Count

    let mutable checksum = 0L
    for it in 1 .. iterations do
        let parsesBefore = FSharpChecker.ActualParseFileCount
        let sw = System.Diagnostics.Stopwatch.StartNew()
        let mutable local = 0L
        let mutable fails = 0
        for (absolute, sourceText, parsingOptions) in cases do
            try
                let r =
                    checker.ParseFile(absolute, sourceText, parsingOptions, cache = cache, userOpName = "fcs-dump-parse-bench")
                    |> Async.RunSynchronously
                // Touch the result so nothing is optimised away.
                local <- local + int64 r.Diagnostics.Length
                match r.ParseTree with
                | ParsedInput.ImplFile _ -> local <- local + 1L
                | ParsedInput.SigFile _ -> local <- local + 2L
            with _ ->
                // A throwing ParseFile is still counted in files/s and MB/s, so
                // surface it (the Rust side's `panics=` twin): a non-zero count
                // means the reported throughput divides by a time that parsed
                // fewer files, and the run should not be trusted as-is.
                fails <- fails + 1
        sw.Stop()
        // Real parse operations this iteration. ActualParseFileCount tracks only
        // cache-enabled misses, so it is meaningful only when caching; uncached,
        // every non-failing file is genuinely parsed (files - fails).
        let parses =
            if cache then FSharpChecker.ActualParseFileCount - parsesBefore
            else cases.Count - fails
        checksum <- local
        let secs = sw.Elapsed.TotalSeconds
        eprintfn
            "fcs: iter %d/%d  %.3f ms  (%.0f files/s, %.1f MB/s)  parses=%d fails=%d"
            it
            iterations
            sw.Elapsed.TotalMilliseconds
            (float cases.Count / secs)
            ((float totalBytes / 1e6) / secs)
            parses
            fails
    printfn "fcs checksum=%d files=%d" checksum cases.Count

/// [`parseBenchCore`] on a 512 MB-stack thread, exactly as [`dumpAstBatch`]:
/// FCS's recursive-descent parser can nest ~1000 levels deep on real corpus
/// files and would otherwise overflow the default 1 MB stack.
let private parseBench (cache: bool) (iterations: int) =
    let mutable captured : exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try parseBenchCore cache iterations
                with ex -> captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

/// The case name of `kind`, which is its `ToString()`. An F# union's default
/// `ToString()` is `sprintf "%+A"`, about a millisecond of reflection a call,
/// and a token dump names every token, so each kind is printed once.
let private tokenKindName: FSharpTokenKind -> string =
    let names = System.Collections.Concurrent.ConcurrentDictionary<FSharpTokenKind, string>()
    fun kind -> names.GetOrAdd(kind, (fun (k: FSharpTokenKind) -> k.ToString()))

/// Token-stream dump.
///
/// `withLexFilter = false` returns the raw `lex.fsl` output (one token
/// per logical lexeme). `withLexFilter = true` runs LexFilter on top,
/// which rewrites/inserts virtual tokens for the offside rule, type
/// application disambiguation, etc. — the stream the parser actually
/// consumes.
///
/// `compact = false` emits the JSON payload (`{ WithLexFilter, Tokens }`).
/// `compact = true` emits a plain-text view — one token per line,
/// `Kind\tStartLine:StartCol-EndLine:EndCol` — for eyeballing the stream
/// (offside virtuals included) against our lex-filter without a JSON reader.
/// The tab keeps `cut -f1` yielding the bare kind sequence. Single-file only:
/// the batch path stays JSONL for the Rust harness.
let private dumpTokens (absolute: string) (withLexFilter: bool) (compact: bool) =
    let text = readRegularText absolute
    let sourceText = SourceText.ofString text

    // FSharpLexerFlags.Default = Compiling | SkipTrivia | UseLexFilter.
    // Keep SkipTrivia: despite its name, the `skip` parameter in lex.fsl
    // also gates whether compound constructs like strings get aggregated
    // (see lex.fsl ~line 605: `if not skip then STRING_TEXT(...) else
    // singleQuoteString...`). Without it, `"hello"` lexes as three tokens
    // (StringText / Identifier / StringText) instead of one String, which
    // is useless as an oracle. Trivia (whitespace, comments) gets dropped
    // — diff harnesses on the Rust side must filter the same tokens.
    let flags =
        let base' = FSharpLexerFlags.Compiling ||| FSharpLexerFlags.SkipTrivia
        if withLexFilter then base' ||| FSharpLexerFlags.UseLexFilter else base'

    let tokens = ResizeArray<_>()
    FSharpLexer.Tokenize(
        sourceText,
        (fun tok -> tokens.Add({| Kind = tokenKindName tok.Kind; Range = tok.Range |})),
        filePath = absolute,
        flags = flags)

    if compact then
        let sb = System.Text.StringBuilder()
        for t in tokens do
            let r = t.Range
            sb
                .Append(t.Kind)
                .Append('\t')
                .Append(r.StartLine)
                .Append(':')
                .Append(r.StartColumn)
                .Append('-')
                .Append(r.EndLine)
                .Append(':')
                .Append(r.EndColumn)
                .Append('\n')
            |> ignore
        Console.Out.Write(sb.ToString())
    else
        let payload =
            {| WithLexFilter = withLexFilter
               Tokens = tokens.ToArray() |}

        let json = JsonSerializer.Serialize(payload, buildOptions ())
        Console.Out.Write(json)
        Console.Out.WriteLine()

/// Batch token dump. Reads file paths from stdin, one per line, and emits one
/// JSON object per file to stdout (JSONL). On per-file failure emits
/// `{Path, Error}` so the consumer can correlate but doesn't abort the batch.
/// Amortises the ~150 ms .NET startup cost over a whole corpus run.
let private dumpTokensBatch (withLexFilter: bool) =
    let options = buildOptionsCompact ()
    let flags =
        let base' = FSharpLexerFlags.Compiling ||| FSharpLexerFlags.SkipTrivia
        if withLexFilter then base' ||| FSharpLexerFlags.UseLexFilter else base'

    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let path = (Option.ofObj line |> Option.defaultValue "").Trim()
        if path <> "" then
            let payload =
                try
                    let absolute = Path.GetFullPath path
                    let text = readRegularText absolute
                    let sourceText = SourceText.ofString text
                    let tokens = ResizeArray<_>()
                    FSharpLexer.Tokenize(
                        sourceText,
                        (fun tok -> tokens.Add({| Kind = tokenKindName tok.Kind; Range = tok.Range |})),
                        filePath = absolute,
                        flags = flags)
                    box {| Path = path
                           WithLexFilter = withLexFilter
                           Tokens = tokens.ToArray() |}
                with ex ->
                    box {| Path = path
                           WithLexFilter = withLexFilter
                           Error = ex.Message |}
            let json = JsonSerializer.Serialize(payload, options)
            writeAnswer
                (fun message ->
                    JsonSerializer.Serialize({| Path = path; WithLexFilter = withLexFilter; Error = message |}, options))
                json
        line <- Console.In.ReadLine()

/// The parser-facing token stream *before* the public tokenizer drops what it
/// has no `FSharpTokenKind` for.
///
/// `FSharpLexer.Tokenize` with `UseLexFilter` runs FCS's `LexFilter`, then
/// discards every token whose kind is `FSharpTokenKind.None`. That discards the
/// offside rule's block ends: the outer `LexFilter` wrapper replaces each
/// `OBLOCKEND` (and each `)` / `}`) with six `*_COMING_SOON` tokens and an
/// `*_IS_HERE` token, none of which has a kind. So `tokens-filtered` cannot
/// show where a block ends. This reads the same stream from FCS's internal
/// `FSharpLexerImpl.lex`, which hands its callback every token, and names
/// each by its `FSharpTokenKind` when it has one and by its `token` case name
/// (`OBLOCKEND_IS_HERE`, `OAND_BANG`, …) when it does not. The six
/// `*_COMING_SOON` copies before each `*_IS_HERE` are look-ahead for the
/// parser's error recovery and say nothing the `*_IS_HERE` does not, so they
/// are left out, and a range is written without its file name: the stream is
/// several times the size of the public one otherwise. Reflection, because
/// both are internal: each lookup fails loudly, naming what moved.
let private internalLex =
    lazy (
        let asm = typeof<FSharpLexer>.Assembly
        let flags = BindingFlags.Static ||| BindingFlags.Public ||| BindingFlags.NonPublic
        let impl =
            match asm.GetType("FSharp.Compiler.Tokenization.FSharpLexerImpl") with
            | null -> failwith "fcs-dump: FSharp.Compiler.Tokenization.FSharpLexerImpl not found"
            | t -> t
        let lex =
            match impl.GetMethod("lex", flags) with
            | null -> failwith "fcs-dump: FSharpLexerImpl.lex not found"
            | m -> m
        let ps = lex.GetParameters()
        let param name =
            match ps |> Array.tryFind (fun p -> p.Name = name) with
            | Some p -> p
            | None ->
                failwithf
                    "fcs-dump: FSharpLexerImpl.lex has no parameter %s; it takes (%s)"
                    name
                    (ps |> Array.map (fun p -> string p.Name + ": " + string p.ParameterType) |> String.concat ", ")
        let langVersionType = (param "langVersion").ParameterType
        let pathMap =
            match asm.GetType("Internal.Utilities.PathMapModule") with
            | null -> failwith "fcs-dump: Internal.Utilities.PathMapModule not found"
            | t ->
                match t.GetProperty("empty", flags) with
                | null -> failwith "fcs-dump: PathMap.empty not found"
                | p -> p.GetValue(null)
        let tokenCtor =
            match
                typeof<FSharpToken>.GetConstructors(BindingFlags.Instance ||| BindingFlags.NonPublic)
                |> Array.tryFind (fun c -> c.GetParameters().Length = 2)
            with
            | None -> failwith "fcs-dump: FSharpToken(token, range) constructor not found"
            | Some c -> c
        let callbackType = (param "lexCallback").ParameterType
        // The case name of a boxed `token`, by its tag: `GetUnionFields` would
        // read its fields by reflection too, once per token.
        let tokenType = callbackType.GetGenericArguments().[0]
        let tagOf = FSharpValue.PreComputeUnionTagReader(tokenType, true)
        let caseNames =
            FSharpType.GetUnionCases(tokenType, true)
            |> Array.map (fun case -> case.Tag, case.Name)
            |> dict
        let caseName token = caseNames.[tagOf token]
        lex, callbackType, langVersionType, pathMap, tokenCtor, caseName)

/// FsYacc's `token_to_string` for FCS's parser (the internal module
/// `FSharp.Compiler.Parser`): a token's terminal name, as pars.fsy writes it.
let private tokenToString =
    lazy (
        let asm = typeof<FSharpChecker>.Assembly
        let flags = BindingFlags.Static ||| BindingFlags.Public ||| BindingFlags.NonPublic
        match asm.GetType("FSharp.Compiler.Parser") with
        | null -> failwith "fcs-dump: FSharp.Compiler.Parser not found"
        | parser ->
            match parser.GetMethod("token_to_string", flags) with
            | null -> failwith "fcs-dump: FSharp.Compiler.Parser.token_to_string not found"
            | m ->
                fun (tok: obj | null) ->
                    match m.Invoke(null, [| tok |]) with
                    | :? string as s -> s
                    | _ -> failwith "fcs-dump: token_to_string returned no string")

/// FsYacc's `tagOfToken` for FCS's parser: a token's terminal tag, its index
/// in the parser tables' terminals.
let private tagOfToken =
    lazy (
        let asm = typeof<FSharpChecker>.Assembly
        let flags = BindingFlags.Static ||| BindingFlags.Public ||| BindingFlags.NonPublic
        match asm.GetType("FSharp.Compiler.Parser") with
        | null -> failwith "fcs-dump: FSharp.Compiler.Parser not found"
        | parser ->
            match parser.GetMethod("tagOfToken", flags) with
            | null -> failwith "fcs-dump: FSharp.Compiler.Parser.tagOfToken not found"
            | m ->
                fun (tok: obj | null) ->
                    match m.Invoke(null, [| tok |]) with
                    | :? int as i -> i
                    | _ -> failwith "fcs-dump: tagOfToken returned no int")

/// The stream `lexInternal` reads, named for the parser: with `terminals`,
/// each token by its terminal name ([`tokenToString`]) and its tag
/// ([`tagOfToken`]; -1 without `terminals`), and with its
/// `*_COMING_SOON` copies, which the parser reads too; without, as
/// [`lexInternal`]'s docs say. `defines` are the conditional-compilation
/// symbols the lexer's `#if` reads.
let private lexInternalAs (terminals: bool) (defines: string list) (langVersionText: string) (text: string) =
    let lex, callbackType, langVersionType, pathMap, tokenCtor, caseName = internalLex.Force()
    let langVersion = Activator.CreateInstance(langVersionType, [| box langVersionText; null |])
    let innerType = callbackType.GetGenericArguments().[1]
    let tokens = ResizeArray()
    let callback =
        FSharpValue.MakeFunction(
            callbackType,
            fun tok ->
                FSharpValue.MakeFunction(
                    innerType,
                    fun r ->
                        let m = unbox<range> r
                        let name =
                            if terminals then
                                tokenToString.Force() tok
                            else
                                let kind = (tokenCtor.Invoke([| tok; r |]) :?> FSharpToken).Kind
                                if kind = FSharpTokenKind.None then caseName tok
                                else tokenKindName kind
                        if terminals || not (name.EndsWith("_COMING_SOON", StringComparison.Ordinal)) then
                            tokens.Add(
                                {| Kind = name
                                   Tag = (if terminals then tagOfToken.Force() tok else -1)
                                   Range =
                                    {| Start = {| Line = m.StartLine; Col = m.StartColumn |}
                                       End = {| Line = m.EndLine; Col = m.EndColumn |} |} |}
                            )
                        box ()))
    let flags =
        FSharpLexerFlags.Compiling ||| FSharpLexerFlags.SkipTrivia ||| FSharpLexerFlags.UseLexFilter
    // By name: the parameter list moves between FCS versions
    // (`strictIndentation` arrived after `langVersion`).
    let args =
        lex.GetParameters()
        |> Array.map (fun p ->
            match p.Name with
            | "text" -> box (SourceText.ofString text)
            | "conditionalDefines" -> box defines
            | "flags" -> box flags
            | "reportLibraryOnlyFeatures" -> box true
            | "langVersion" -> langVersion
            // `None`: the language version's default, as `Tokenize` passes.
            | "strictIndentation" -> null
            | "lexCallback" -> callback
            | "pathMap" -> pathMap
            | "ct" -> box System.Threading.CancellationToken.None
            | other -> failwithf "fcs-dump: FSharpLexerImpl.lex has an unknown parameter %s" other)
    lex.Invoke(null, args) |> ignore
    tokens

/// Lex `text` through FCS's internal lexer and LexFilter at `langVersionText`
/// (a `<LangVersion>` token such as `latestmajor` or `4.6`), which decides every
/// `SupportsFeature` gate the lexer and lex-filter consult.
let private lexInternal langVersionText text = lexInternalAs false [] langVersionText text

/// Batch form of [`lexInternal`], in `tokens-filtered-batch`'s JSONL shape.
/// A request `<path>\t<langversion>\tterminals` asks for
/// [`lexInternalAs`]'s terminal stream instead, under the
/// conditional-compilation symbols that `FSharpChecker.ParseFile`, and so
/// `ast-batch`, defines for that kind of file.
let private dumpTokensInternalBatch () =
    let options = buildOptionsCompact ()
    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let request = (Option.ofObj line |> Option.defaultValue "").Trim()
        let request, terminals =
            if request.EndsWith("\tterminals", StringComparison.Ordinal) then
                request.Substring(0, request.Length - "\tterminals".Length), true
            else
                request, false
        // `<path>` or `<path>\t<langversion>`: the version rides on the request
        // rather than the environment, so one resident child serves every version.
        let path, langVersionText =
            match request.LastIndexOf '\t' with
            | -1 -> request, "latestmajor"
            | i -> request.Substring(0, i), request.Substring(i + 1)
        if path <> "" then
            let payload =
                try
                    let absolute = Path.GetFullPath path
                    let defines =
                        if not terminals then []
                        elif isScriptPath absolute then [ "INTERACTIVE"; "EDITING" ]
                        else [ "COMPILED"; "EDITING" ]
                    box {| Path = path
                           WithLexFilter = true
                           Tokens = (lexInternalAs terminals defines langVersionText (readRegularText absolute)).ToArray() |}
                with ex ->
                    box {| Path = path
                           WithLexFilter = true
                           Error = ex.ToString() |}
            writeAnswer
                (fun message -> JsonSerializer.Serialize({| Path = path; WithLexFilter = true; Error = message |}, options))
                (JsonSerializer.Serialize(payload, options))
        line <- Console.In.ReadLine()

// ============================================================================
// Entities dump (assembly-reader differential test oracle)
// ============================================================================

/// Strip the ECMA-335 backtick-arity suffix from each `/`-separated segment
/// of a type name. Mirrors `strip_arity` in `ecma335_assembly.rs`. Only
/// strips when the suffix consists entirely of digits; a backtick followed
/// by anything else is a legal CLR identifier character.
let private stripAritySuffix (name: string) =
    name.Split('/')
    |> Array.map (fun seg ->
        match seg.LastIndexOf '`' with
        | -1 -> seg
        | i when i < seg.Length - 1
                 && seg.Substring(i + 1) |> Seq.forall System.Char.IsDigit ->
            seg.Substring(0, i)
        | _ -> seg)
    |> String.concat "/"

/// An entity's name as a type reference spells it in metadata: namespace-
/// qualified, each nested segment joined by `/` (ECMA-335's nesting
/// separator, which the Rust model keeps). FCS's `FullName` cannot be used
/// as-is for a nested entity: it joins an IL nested type with `+`, and an F#
/// entity nested in a module with `.` — indistinguishable from a namespace.
let rec private ilTypeRefName (td: FSharpEntity) : string =
    match td.DeclaringEntity with
    | Some outer when not outer.IsNamespace -> sprintf "%s/%s" (ilTypeRefName outer) td.CompiledName
    | _ -> (td.TryFullName |> Option.defaultWith (fun () -> td.DisplayName)).Replace('+', '/')

/// Whether `t` is a *real* by-reference type (`byref<T>` / `inref` / `outref`,
/// i.e. `ref`/`in`/`out`) — one that wraps exactly one referent.
///
/// `FSharpEntity.IsByRef` is broader: FCS's `isByrefTyconRef`
/// (`TypedTreeOps.ExprConstruction.fs`) also returns `true` for the byref-*like*
/// intrinsics `System.TypedReference`, `System.ArgIterator`, and
/// `System.RuntimeArgumentHandle`, none of which is generic (they carry zero
/// type arguments). Those are ordinary named value types on the wire — a
/// `TypedReference` sits in a signature as `ELEMENT_TYPE_TYPEDBYREF`, the other
/// two as `ELEMENT_TYPE_VALUETYPE <token>` — and the Rust reader surfaces them
/// as `System.TypedReference` / `System.ArgIterator` / … with no `byref`
/// wrapper. So the diff must treat only the one-referent case as a byref; the
/// zero-arg intrinsics render as their plain named type (and the byref/out
/// prefix is suppressed). Guarding on the arity also protects the callers'
/// `GenericArguments.[0]` access.
let private isRealByref (t: FSharpType) : bool =
    t.HasTypeDefinition && t.TypeDefinition.IsByRef && t.GenericArguments.Count = 1

/// The head of an anonymous record type's compiled form. fsc emits each
/// anonymous record as a class (a struct for `struct {| … |}`) named by FCS's
/// `AnonRecdTypeInfo.ILTypeRef`: top-level in the global namespace of the
/// assembly that declares it, generic over the field types in sorted-name
/// order, which are the `FSharpType`'s `GenericArguments`.
let private anonRecordHead (t: FSharpType) =
    let details = t.AnonRecordTypeDetails
    if details.EnclosingCompiledTypeNames.Length <> 0 then
        failwithf
            "fcs-dump entities: anonymous record %s compiles nested in %A"
            details.CompiledName
            details.EnclosingCompiledTypeNames
    stripAritySuffix details.CompiledName

/// Render an [`FSharpType`] to the stable string shape used by both sides of
/// the assembly-reader diff (see `crates/assembly/src/test_support.rs`):
///
/// - named types         → `Namespace.Name` with `<T, U>` for generic args
/// - arrays              → `T[]` for rank 1, `T[,]` for higher
/// - byref               → `T&`
/// - generic parameters  → `!T<n>` (type) / `!!M<n>` (method), resolved by
///                          name against the enclosing scope's typar lists.
///                          The Rust side carries positional indices on
///                          [`TypeRef::Var`]; FCS exposes only names on the
///                          public surface, so we look up the index from
///                          the typar's name in the parent's
///                          `GenericParameters`.
///
/// `typeTypars` / `methodTypars` are the enclosing type's and method's
/// formal type parameters respectively. Pass `[]` for both at sites where
/// no typar can appear (e.g. an entity's own name in a metadata position
/// outside any signature); a stray typar in such a context fails loud
/// rather than silently emitting an invalid `!T<n>`.
///
/// `headName` spells a named type's head; the two oracles that render through
/// here want different spellings of a nested type (see `renderTypeInScope`
/// and `renderType`).
let rec private renderTypeWith
    (headName: FSharpEntity -> string)
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (t: FSharpType) =
    // FCS represents `System.Object` through the F# `obj` abbreviation
    // entity (defined in FSharp.Core), and `TryFullName` returns `None`
    // for abbreviation entities (see Symbols.fs:`TryFullName`). Without
    // unwrapping we'd render `obj` instead of `System.Object`, which the
    // Rust side never emits. Strip every layer of abbreviation before
    // continuing — this is also what F#'s display contexts do internally
    // for cross-language consumption. A measure abbreviation is its own
    // `AbbreviatedType`, so it is not chased (see [`renderTypeCanonical`]).
    if t.IsAbbreviation && not t.IsMeasureType then
        renderTypeWith headName typeTypars methodTypars t.AbbreviatedType
    elif t.IsGenericParameter then
        // FCS exposes the parameter as a named typar (e.g. `'T`); the Rust
        // side carries a positional index plus an `is_method` flag. Resolve
        // by identity, not by name: legal IL allows a method typar to shadow
        // a same-named type typar (`C<T>.M<T>` referencing the outer `!0`),
        // and `FSharpGenericParameter.Equals` preserves the underlying
        // typar identity (via `typarRefEq`), so reference-equality matches
        // the right scope. Method scope is checked first so an actual
        // method-typar reference wins when names also collide.
        let tp = t.GenericParameter
        let findIndex (xs: System.Collections.Generic.IList<FSharpGenericParameter>) =
            let mutable found = None
            let mutable i = 0
            while found.IsNone && i < xs.Count do
                if xs.[i].Equals(tp) then found <- Some i
                i <- i + 1
            found
        match findIndex methodTypars with
        | Some i -> sprintf "!!M%d" i
        | None ->
            match findIndex typeTypars with
            | Some i -> sprintf "!T%d" i
            | None ->
                failwithf "fcs-dump entities: typar `%s` not found in any enclosing scope" tp.Name
    elif t.IsTupleType then
        // An F# tuple is structural in FCS — no `TypeDefinition`, just the
        // element types — but it compiles to `System.Tuple`n` (reference
        // tuples) or `System.ValueTuple`n` (struct tuples), and the Rust
        // side reads that IL shape. Render the compiled form so the two
        // sides agree. Arities beyond 7 nest the tail through an eighth
        // `TRest` argument in IL while FCS keeps the flat element list;
        // that re-nesting is not ported, so fail loud rather than emit a
        // flat rendering the Rust side would never produce.
        let args = t.GenericArguments
        if args.Count > 7 then
            failwithf "fcs-dump entities: tuple arity %d (> 7 nests via TRest; not ported)" args.Count
        let name = if t.IsStructTupleType then "System.ValueTuple" else "System.Tuple"
        let rendered =
            args
            |> Seq.map (renderTypeWith headName typeTypars methodTypars)
            |> String.concat ", "
        sprintf "%s<%s>" name rendered
    elif t.IsAnonRecordType then
        // Structural in FCS, like a tuple; rendered as its compiled class.
        let head = anonRecordHead t
        if t.GenericArguments.Count = 0 then
            head
        else
            t.GenericArguments
            |> Seq.map (renderTypeWith headName typeTypars methodTypars)
            |> String.concat ", "
            |> sprintf "%s<%s>" head
    elif t.HasTypeDefinition then
        let td = t.TypeDefinition
        if td.IsArrayType then
            let rank = td.ArrayRank
            if t.GenericArguments.Count <> 1 then
                failwithf "fcs-dump entities: array type with %d generic args" t.GenericArguments.Count
            let elem = renderTypeWith headName typeTypars methodTypars t.GenericArguments.[0]
            let commas = String.replicate (rank - 1) ","
            sprintf "%s[%s]" elem commas
        elif isRealByref t then
            sprintf "%s&" (renderTypeWith headName typeTypars methodTypars t.GenericArguments.[0])
        else
            // The head's spelling is the caller's (`headName`). This branch also catches the
            // byref-*like* zero-arg intrinsics (`System.TypedReference` /
            // `ArgIterator` / `RuntimeArgumentHandle`) that `isRealByref`
            // deliberately excludes — see its comment.
            let baseName = headName td
            // ECMA-335 backtick-arity suffix on the *outermost* segment
            // before the first generic arg gets stripped by both sides.
            let baseName = stripAritySuffix baseName
            if t.GenericArguments.Count > 0 then
                let args =
                    t.GenericArguments
                    |> Seq.map (renderTypeWith headName typeTypars methodTypars)
                    |> String.concat ", "
                sprintf "%s<%s>" baseName args
            else
                baseName
    else
        failwithf "fcs-dump entities: unrecognised FSharpType: %s" (t.Format(FSharpDisplayContext.Empty))

/// The entities renderer: every head in its metadata spelling
/// ([`ilTypeRefName`]), the currency the Rust side's `TypeRef` renders in.
let private renderTypeInScope
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (t: FSharpType) =
    renderTypeWith ilTypeRefName typeTypars methodTypars t

/// Render an [`FSharpType`] with no enclosing typar scope. Any generic
/// parameter encountered fails loud. Use this only at sites where the type
/// is metadata-position (an entity FQN reference at the top level, for
/// instance) and a typar would indicate a bug.
///
/// Heads keep FCS's `FullName` (with `+` read as `/`): this feeds the
/// inference oracle's canonical rendering, whose consumer (sema's `Ty`) spells
/// an F# entity nested in a module with `.`, as `FullName` does.
let private renderType (t: FSharpType) : string =
    let empty : System.Collections.Generic.IList<FSharpGenericParameter> = upcast ResizeArray<_>()
    let fullName (td: FSharpEntity) =
        (td.TryFullName |> Option.defaultWith (fun () -> td.DisplayName)).Replace('+', '/')
    renderTypeWith fullName empty empty t

/// Strip a trailing mangled-arity suffix (`` `N ``) from a tycon FQN's final
/// segment, so a head whose `LogicalName` already carries its arity
/// (`` list`1 ``) does not double it when the canonical arity is reapplied.
let private stripBacktickArity (s: string) : string =
    let i = s.LastIndexOf '`'
    if i > 0 && i + 1 < s.Length && s.[i + 1 ..] |> Seq.forall System.Char.IsDigit then
        s.[.. i - 1]
    else
        s

/// The *immediate, unchased, logical* target of a type abbreviation, as a
/// canonical string the Rust-side `AbbreviationTarget` decoder mirrors — or
/// `None` when the target is a shape the first decoder slice does not model.
///
/// Deliberately NOT `renderTypeInScope` (which strips every abbreviation layer
/// and compiles F# tuples/functions to their `System.Tuple`/`FSharpFunc` IL
/// shape) and NOT `chaseAbbreviation` (which walks to the terminal): it renders
/// exactly what the F# signature pickle's `type_abbrev` stores — ONE level, by
/// the target tycon's *logical* FQN (`Microsoft.FSharp.Core.int`, never chased
/// to `System.Int32`), because the single-assembly Rust reader cannot chase a
/// cross-assembly abbreviation. See `docs/abbreviation-target-projection-plan.md`
/// §3.3. Used only for `IsFSharpAbbreviation` entities; `typeTypars` is the
/// abbreviation entity's own `GenericParameters`, so a `'T` on the RHS renders
/// by its positional index (`!T0`).
///
/// **Scope: named apps (any arity), in-scope typars, functions, tuples.** The
/// structural forms are rendered **precedence-explicitly** — a function's domain
/// is parenthesised when it is itself a function, and tuples are always
/// parenthesised — so the string is unambiguous (a precedence-free
/// `int -> int -> int` could not distinguish `(int -> int) -> int` from
/// `int -> (int -> int)`, letting a decoder with wrong associativity pass). This
/// side and the Rust `render_abbreviation_target` produce byte-identical strings.
/// Still declined (`None`): **array types** (they surface as `IsArrayType`, not
/// the `[]`-tycon App the pickle encodes, so the two representations do not yet
/// align), measures, and union cases.
let rec private renderAbbreviationTargetLogical
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (t: FSharpType) : string option =
    // Render every element of a composite, declining the whole if any declines.
    let renderAll (ts: seq<FSharpType>) : string list option =
        let rendered = ts |> Seq.map (renderAbbreviationTargetLogical typeTypars) |> Seq.toList
        if rendered |> List.forall Option.isSome then
            Some(rendered |> List.map Option.get)
        else
            None
    if t.IsGenericParameter then
        let tp = t.GenericParameter
        let mutable found = -1
        let mutable i = 0
        while found < 0 && i < typeTypars.Count do
            if typeTypars.[i].Equals(tp) then found <- i
            i <- i + 1
        // An out-of-scope typar (should not happen for a well-formed alias) is
        // declined rather than rendered as a bare `'name` that could collide
        // with a real type.
        if found >= 0 then Some(sprintf "!T%d" found) else None
    elif t.IsFunctionType then
        // `domain -> range`, right-associative. The `GenericArguments` of a
        // function type are `[domain; range]`. Parenthesise a function-typed
        // domain so `(a -> b) -> c` stays distinct from `a -> b -> c`.
        let dom = t.GenericArguments.[0]
        let rng = t.GenericArguments.[1]
        match renderAbbreviationTargetLogical typeTypars dom,
              renderAbbreviationTargetLogical typeTypars rng
            with
        | Some d, Some r ->
            let d = if dom.IsFunctionType then sprintf "(%s)" d else d
            Some(sprintf "%s -> %s" d r)
        | _ -> None
    elif t.IsTupleType || t.IsStructTupleType then
        match renderAll t.GenericArguments with
        | Some parts ->
            let prefix = if t.IsStructTupleType then "struct " else ""
            Some(sprintf "%s(%s)" prefix (String.concat " * " parts))
        | None -> None
    elif t.HasTypeDefinition then
        // A named tycon. Do NOT branch on `t.IsAbbreviation` (that is the chase
        // `renderTypeInScope` does). `TryFullName` is `None` for abbreviation
        // entities, so build the logical FQN from `AccessPath` + `LogicalName`,
        // which is the form the pickle's nleref path carries.
        let td = t.TypeDefinition
        let head =
            match td.AccessPath with
            | "" -> td.LogicalName
            | ap -> sprintf "%s.%s" ap td.LogicalName
        if t.GenericArguments.Count = 0 then
            Some head
        else
            // `int list` ⇒ `Microsoft.FSharp.Collections.list``1<Microsoft.FSharp.Core.int>`:
            // the tycon's logical path, its arity as a backtick suffix, then the
            // args. `LogicalName` already carries the mangled arity (`` list`1 ``),
            // so strip it before reapplying the canonical one — otherwise the arity
            // doubles. (Array types surface as `IsArrayType`, not this App form, so
            // they fall through to `None` — a deliberate decline for now.)
            match renderAll t.GenericArguments with
            | Some parts ->
                Some(
                    sprintf
                        "%s`%d<%s>"
                        (stripBacktickArity head)
                        t.GenericArguments.Count
                        (String.concat "," parts)
                )
            | None -> None
    else
        // Array / measure / anything else structural — declined.
        None

/// Whether an [`FSharpType`] position can meaningfully carry a nullable
/// annotation — used both by [`fcsTypeNullnessSuffix`] here and by the
/// position-level [`resolveFcsPositionNullability`] further down. Treat
/// the type as annotable when it is *not* a value type (reference types,
/// typars, arrays); byref-wrapping is unwrapped before this is called so
/// a `ref string` parameter looks like its referent.
let rec private fcsTypeIsAnnotable (t: FSharpType) : bool =
    if t.IsAbbreviation && not t.IsMeasureType then
        // See through F# type abbreviations (`int` = `System.Int32`,
        // `string` = `System.String`): annotability is a property of the
        // *underlying* type. Without this an inner abbreviation like the `int`
        // in `int option` is treated as annotable and wrongly decorated `!`,
        // even though `System.Int32` is a value type. The outer-position path
        // (`resolveFcsPositionNullability`) doesn't hit this because it resolves
        // abbreviations before consulting annotability.
        fcsTypeIsAnnotable t.AbbreviatedType
    elif t.IsGenericParameter then
        true
    elif not t.HasTypeDefinition then
        // Tuples / functions / measure / etc — none of these carry the
        // nullable shape, so consult the type-def-bearing path only.
        false
    else
        not t.TypeDefinition.IsValueType

/// Map an [`FSharpType`]'s per-node nullness annotation to the suffix the
/// Rust-side renderer emits. FCS's importer has already run
/// `Nullness.ImportILTypeWithNullness` over the IL type tree by the time
/// we see the `FSharpType`, so `HasNullAnnotation` / `IsNullAmbivalent`
/// hold the *per-position* nullness — equivalent to the per-byte walk
/// the IL-side `walkIlTypeWithNullness` does manually. The result is
/// gated on annotability: value types (non-generic structs,
/// `System.Nullable<T>`, etc.) report no suffix even though the
/// underlying nullness slot may be `KnownWithoutNull`.
let private fcsTypeNullnessSuffix (t: FSharpType) : string =
    if not (fcsTypeIsAnnotable t) then ""
    elif t.HasNullAnnotation then "?"
    else
        // Both remaining states — ambivalent AND `KnownWithoutNull` —
        // render as no suffix. This function only serves F#-*native*
        // (pickle-read) signature positions (IL-imported members go
        // through `walkIlTypeWithNullness`), and for those
        // `KnownWithoutNull` is the pickle's *language-level* default on
        // every F#-declared reference type, present even when the
        // assembly was compiled without the nullness feature. The IL
        // carries no `NullableAttribute` in that (overwhelmingly common)
        // case, so the Rust side correctly reports Oblivious; emitting
        // `!` here would diverge on e.g. the inner `string` of a plain
        // `string option` return. `?` stays: it arises only from an
        // explicit `| null`, which requires the nullness feature and
        // therefore comes with a real IL attribute the Rust side reads.
        // If a `<Nullable>enable</Nullable>` F# fixture ever lands, the
        // `!` mapping must become mode-aware (suffix only when the
        // position carries a real IL annotation).
        ""

/// Recursive sibling of [`renderTypeInScope`] that emits per-node
/// nullability suffixes on *inner* descents (generic args, array
/// elements). The outermost suffix is left to the caller, which composes
/// it from the precedence ladder (`resolveFcsPositionNullability`) — this
/// keeps the outer byte path identical to the Rust-side position-level
/// `nullability` field, and only widens to per-node decoration for the
/// composite type positions phase 4m.3 introduces. Mirrors the IL-side
/// `walkIlTypeWithNullness`.
let rec private renderTypeInScopeWithInnerNullness
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (t: FSharpType) =
    walkFcsType false typeTypars methodTypars t

and private walkFcsType
    (emitSelf: bool)
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (t: FSharpType) =
    let body =
        if t.IsAbbreviation && not t.IsMeasureType then
            walkFcsType false typeTypars methodTypars t.AbbreviatedType
        elif t.IsGenericParameter then
            let tp = t.GenericParameter
            let findIndex (xs: System.Collections.Generic.IList<FSharpGenericParameter>) =
                let mutable found = None
                let mutable i = 0
                while found.IsNone && i < xs.Count do
                    if xs.[i].Equals(tp) then found <- Some i
                    i <- i + 1
                found
            match findIndex methodTypars with
            | Some i -> sprintf "!!M%d" i
            | None ->
                match findIndex typeTypars with
                | Some i -> sprintf "!T%d" i
                | None ->
                    failwithf "fcs-dump entities: typar `%s` not found in any enclosing scope" tp.Name
        elif t.IsTupleType then
            // Structural tuple → its compiled `System.Tuple`n` /
            // `System.ValueTuple`n` form, mirroring the branch in
            // `renderTypeInScope` (see the comment there for the arity-7
            // `TRest` refusal). Elements are inner positions, so they
            // descend with `emitSelf = true` like any generic argument.
            let args = t.GenericArguments
            if args.Count > 7 then
                failwithf "fcs-dump entities: tuple arity %d (> 7 nests via TRest; not ported)" args.Count
            let name = if t.IsStructTupleType then "System.ValueTuple" else "System.Tuple"
            let rendered =
                args
                |> Seq.map (walkFcsType true typeTypars methodTypars)
                |> String.concat ", "
            sprintf "%s<%s>" name rendered
        elif t.IsAnonRecordType then
            // Its compiled class, as in `renderTypeInScope`; the field types
            // are generic arguments, so inner positions.
            let head = anonRecordHead t
            if t.GenericArguments.Count = 0 then
                head
            else
                t.GenericArguments
                |> Seq.map (walkFcsType true typeTypars methodTypars)
                |> String.concat ", "
                |> sprintf "%s<%s>" head
        elif t.HasTypeDefinition then
            let td = t.TypeDefinition
            if td.IsArrayType then
                let rank = td.ArrayRank
                if t.GenericArguments.Count <> 1 then
                    failwithf "fcs-dump entities: array type with %d generic args" t.GenericArguments.Count
                let elem = walkFcsType true typeTypars methodTypars t.GenericArguments.[0]
                let commas = String.replicate (rank - 1) ","
                sprintf "%s[%s]" elem commas
            elif isRealByref t then
                sprintf "%s&" (walkFcsType true typeTypars methodTypars t.GenericArguments.[0])
            else
                // Also the byref-*like* zero-arg intrinsics (`isRealByref`
                // excludes them): they render as their plain named type here.
                let baseName = stripAritySuffix (ilTypeRefName td)
                if t.GenericArguments.Count > 0 then
                    // System.Nullable<T> mirrors the F# compiler's
                    // `isSystemNullable` early-out (`import.fs:270-274`):
                    // the outer wrapper carries no nullness suffix, and
                    // for FCS-surfaced F# types we render the inner `T`
                    // without descending into its nullness annotation.
                    // The IL-side walker, by contrast, recurses into `T`
                    // (matching `import.fs:334`) because Roslyn-emitted
                    // byte[] payloads include bytes for the inner
                    // positions. No F# fixture currently exercises a
                    // non-trivial inner shape here; revisit if one lands.
                    let isNullable =
                        match td.TryFullName with
                        | Some "System.Nullable" -> true
                        | _ -> false
                    let argRenderer =
                        if isNullable then
                            renderTypeInScope typeTypars methodTypars
                        else
                            walkFcsType true typeTypars methodTypars
                    let args =
                        t.GenericArguments
                        |> Seq.map argRenderer
                        |> String.concat ", "
                    sprintf "%s<%s>" baseName args
                else
                    baseName
        else
            failwithf "fcs-dump entities: unrecognised FSharpType: %s" (t.Format(FSharpDisplayContext.Empty))
    if emitSelf then body + fcsTypeNullnessSuffix t else body

/// FCS exposes 4 accessibility predicates (Public/Private/Internal/Protected);
/// ProtectedOr/AndInternal aren't surfaced. For *entities* (types) and F#
/// methods that's the only signal we have, so the projection there stays
/// 4-way; if a future fixture hits the missing cases for an entity we'll
/// need a richer FCS query (TcGlobals + AccessorDomain).
///
/// For IL-imported methods, see [`ilMethodAccessString`] — we read the raw
/// ECMA-335 bits directly via reflection rather than going through this
/// 4-way surface, because the surface collapses `protected ctor` to
/// `Public` and `protected internal` to `Protected`.
let private accessString (a: FSharpAccessibility) =
    if a.IsPublic then "Public"
    elif a.IsPrivate then "Private"
    elif a.IsInternal then "Internal"
    elif a.IsProtected then "Protected"
    else
        failwithf "fcs-dump entities: unhandled FSharpAccessibility (none of Public/Private/Internal/Protected set)"

/// An F#-declared member's accessibility in the IL encoding the Rust side
/// reads: fsc compiles an F# `private` member to IL `assembly`, so FCS's
/// `Private` renders as `Internal` — the pickle's distinction between the two
/// never reaches the metadata row.
let private fsharpIlAccessString (a: FSharpAccessibility) =
    if a.IsPrivate then "Internal" else accessString a

/// An F#-declared property's accessibility as its metadata shows it: the most
/// permissive of its accessors', which is what the Rust side joins from the two
/// accessor MethodDefs. The property symbol's own `Accessibility` is not this —
/// FCS answers it from one accessor's val, so `with get () = … and private set
/// …` can read as private.
let private fsharpPropertyAccessString (m: FSharpMemberOrFunctionOrValue) =
    let accessors =
        [ if m.HasGetterMethod then m.GetterMethod.Accessibility
          if m.HasSetterMethod then m.SetterMethod.Accessibility ]
    let rank (a: FSharpAccessibility) =
        if a.IsPublic then 3
        elif a.IsProtected then 2
        elif a.IsInternal then 1
        else 0
    match accessors with
    | [] -> failwithf "fcs-dump entities: property `%s` has neither getter nor setter" m.DisplayName
    | _ -> accessors |> List.maxBy rank |> fsharpIlAccessString

// ============================================================================
// Attribute-aware access projection for IL-imported methods
// ============================================================================
//
// FCS's public `FSharpAccessibility` surface is lossy for IL-imported
// methods (see `Symbols.fs:Accessibility` for `M`/`C`: it routes through
// `getApproxFSharpAccessibilityOfMember`, which folds
// `Family`/`FamilyOrAssembly`/`Public` together into a 4-way enum then
// applies the `IsProtectedAccessibility` flag — which itself excludes
// constructors, so a `protected` ctor lands in the `IsPublic` bucket and
// `protected internal` methods collapse to `IsProtected`). The raw bits
// are still reachable: the `FSharpMemberOrFunctionOrValue` carries a
// `MethInfo` internally, which for IL methods is `ILMeth(_, ilMethInfo,
// _)`, and `ilMethInfo.RawMetadata.Attributes` is a public BCL
// `System.Reflection.MethodAttributes` flags value that holds the exact
// ECMA-335 `MemberAccessMask` bits.
//
// We reach those via reflection because the relevant FCS types
// (`FSharp.Compiler.Symbols.FSharpMemberOrValData`, `Infos.MethInfo`,
// `Infos.ILMethInfo`, `AbstractIL.IL.ILMethodDef`) are all marked
// `internal`. The `FSharpMemberOrFunctionOrValue.Data` accessor is
// public-on-the-IL but hidden from FCS's `.fsi`, so it's available to
// reflection without the F# type checker noticing.
//
// Reflection is fragile to FCS internal renames; we fail loud on each
// lookup so a regression surfaces as a clean test failure naming the
// missing member rather than as a silently-incorrect Access string.

let private reflectInstanceFlags =
    BindingFlags.GetProperty
    ||| BindingFlags.Public
    ||| BindingFlags.NonPublic
    ||| BindingFlags.Instance

let private getProp (o: obj) (name: string) : obj =
    let t = o.GetType()
    match t.GetProperty(name, reflectInstanceFlags) with
    | null ->
        failwithf "fcs-dump entities: reflection failed to locate property %s on %s" name t.FullName
    | pi ->
        match pi.GetValue(o) with
        | null ->
            failwithf "fcs-dump entities: reflection got null reading %s on %s" name t.FullName
        | v -> v

/// Same as [`getProp`] but tolerates null returns. Use this for F#
/// `option`-typed properties (`None` compiles to a literal `null` for
/// reference-typed payloads, so reading `ILPropertyDef.GetMethod` on a
/// set-only property legitimately yields null) and any other slot
/// documented as nullable in the FCS surface.
let private tryGetProp (o: obj) (name: string) : objnull =
    let t = o.GetType()
    match t.GetProperty(name, reflectInstanceFlags) with
    | null ->
        failwithf "fcs-dump entities: reflection failed to locate property %s on %s" name t.FullName
    | pi -> pi.GetValue(o)

/// Unwrap an `objnull` (typically a DU field or a reflected method
/// return value) into a non-null `obj`. Fails loud on null so callers
/// downstream don't carry a nullness obligation through every reflection
/// step.
let private nonNullObj (o: objnull) : obj =
    match o with
    | null -> failwith "fcs-dump entities: unexpected null obj from reflection"
    | v -> v

/// Read the raw ECMA-335 `MemberAccessMask` bits for an IL-imported
/// method. Returns `None` for non-IL methods (F#-defined values, provided
/// methods, etc.), in which case the caller falls back to the FCS public
/// `Accessibility`.
let private tryReadIlMethodAccess (m: FSharpMemberOrFunctionOrValue) : System.Reflection.MethodAttributes option =
    // `FSharpMemberOrFunctionOrValue.Data` is `member Data = d` in
    // `Symbols.fs` line ~2328. The .fsi opacity hides it from F#
    // consumers but the IL stays public, so a reflection lookup
    // succeeds. Return type is the internal `FSharpMemberOrValData` DU.
    let data = getProp m "Data"
    let dataType = data.GetType().FullName
    // Match the M and C cases; everything else is non-IL by construction.
    let isMethodLike =
        let isProp (name: string) : bool =
            getProp data name :?> bool
        isProp "IsM" || isProp "IsC"
    if not isMethodLike then
        None
    else
        // Both M and C wrap a single `MethInfo` exposed as `Item`.
        let methInfo = getProp data "Item"
        // `MethInfo` is itself a DU with cases FSMeth/ILMeth/...; only
        // ILMeth carries an `ilMethInfo` slot the F# code path here can
        // use. The case discriminator is `IsILMeth`.
        let isIlMeth = getProp methInfo "IsILMeth" :?> bool
        if not isIlMeth then
            None
        else
            let ilMethInfo = getProp methInfo "ilMethInfo"
            let ilMethodDef = getProp ilMethInfo "RawMetadata"
            // `ILMethodDef.Attributes` is the BCL flags type — fully
            // public, so we cast back to it directly. Mask off only the
            // access bits; the caller doesn't care about static/virtual/
            // ... here.
            let attrs = getProp ilMethodDef "Attributes" :?> System.Reflection.MethodAttributes
            Some (attrs &&& System.Reflection.MethodAttributes.MemberAccessMask)

/// Project the masked `MethodAttributes` access bits to the 6-way access
/// string used by both sides of the diff. The Rust normaliser drops
/// `Private`/`Internal`/`ProtectedAndInternal` via
/// `accessible_from_some_fsharp_code`, so we only need to emit the kept
/// half exactly; the dropped half is still rendered (we don't filter on
/// this side — that's the Rust normaliser's job for parity with the
/// Rust-side projection).
let private accessStringFromAttributes (attrs: System.Reflection.MethodAttributes) : string =
    match attrs with
    | System.Reflection.MethodAttributes.Public -> "Public"
    | System.Reflection.MethodAttributes.Private -> "Private"
    | System.Reflection.MethodAttributes.Family -> "Protected"
    | System.Reflection.MethodAttributes.Assembly -> "Internal"
    | System.Reflection.MethodAttributes.FamORAssem -> "ProtectedOrInternal"
    | System.Reflection.MethodAttributes.FamANDAssem -> "ProtectedAndInternal"
    | System.Reflection.MethodAttributes.PrivateScope ->
        // PrivateScope == CompilerControlled in ECMA-335; the Rust-side
        // reader rejects this with `UnsupportedEcmaLayout` since
        // compiler-controlled members aren't reachable from F# source.
        // Match that behaviour on this side so a future fixture hitting
        // it fails loud rather than producing a divergent diff.
        failwith "fcs-dump entities: MethodAttributes.PrivateScope (CompilerControlled) is unsupported"
    | other ->
        failwithf "fcs-dump entities: unrecognised masked MethodAttributes: %A" other

/// Access string for a (possibly IL-imported) member method. For IL
/// methods, reads the raw ECMA-335 bits; for everything else (F# values,
/// provided methods), falls back to the 4-way `Accessibility` surface.
let private memberAccessString (m: FSharpMemberOrFunctionOrValue) : string =
    match tryReadIlMethodAccess m with
    | Some attrs -> accessStringFromAttributes attrs
    | None -> accessString m.Accessibility

// ============================================================================
// IL-imported field projection
// ============================================================================
//
// FCS's public `FSharpEntity.FSharpFields` only emits a `value__` row for
// IL-enum types; for plain IL-imported classes it walks
// `entity.AllFieldsAsList`, which contains only F#-defined fields and is
// therefore empty. The raw IL field rows are still reachable through the
// `FSharpEntity.Entity` accessor (a `TyconRef`, hidden from FCS's `.fsi`
// but public at the IL level) → `IsILTycon` → `ILTyconRawMetadata`
// (`ILTypeDef`) → `Fields.AsList()` (`ILFieldDef list`).
//
// `ILFieldDef` carries `Name` (public), `FieldType: ILType` and
// `Attributes: System.Reflection.FieldAttributes` (BCL flags type — fully
// public). All three are publicly callable through reflection. `ILType`
// is a closed F# DU; we walk it with `FSharpValue.GetUnionFields` and
// render only the cases that show up in IL-field signatures (Value /
// Boxed and the wrapping Array / Byref / Ptr). The remaining cases
// (TypeVar / Modified / FunctionPointer) fail loud so a future fixture
// hitting them surfaces as a clean test failure rather than as a silent
// rendering divergence.

/// Render an [`ILType`] to the same string shape `renderType` produces
/// for [`FSharpType`]. Walked via `FSharp.Reflection` because the DU
/// constructors are internal to FCS.
///
/// `numTypeTypars` is the enclosing type's generic arity. ECMA-335 stores
/// typar references in IL signatures as a flat index space: class-typar
/// indices `[0, numTypeTypars)` come first; method-typar indices follow.
/// FCS's `ILType.TypeVar n` mirrors that layout (see `ilread.fs:2632-2637`,
/// where the reader emits `TypeVar n` for `et_VAR` and `TypeVar (n +
/// numTypars)` for `et_MVAR`). The signature byte that disambiguated them
/// in the binary is gone by the time we see `ILType`, so we recover the
/// distinction by comparing the index against `numTypeTypars`. The Rust
/// side carries the same encoding in [`TypeRef::Var`] and emits `!T<i>`
/// for class typars / `!!M<i>` for method typars.
/// Peel the `ILType.Modified` chain off the front of an IL type, mirroring the
/// Rust-side `classify_mods` (`crates/assembly/src/ecma335_assembly.rs`) and
/// with it ECMA-335 II.7.1.1: an *optional* modifier (`modopt`) may be ignored
/// by a tool that does not understand it, so it is dropped; a *required* one
/// (`modreq`) must be understood, so an unrecognised one fails loud here — the
/// Rust side drops the member, and an oracle that instead emitted it would make
/// the diff disagree.
///
/// `ILType.Modified (required: bool, modifier: ILTypeRef, unmodified: ILType)`.
/// Returns `(readonlyRef, isVolatile, unmodified)`: the two `modreq`s a real
/// compiler emits. Both are position-sensitive (a read-only marker is only
/// meaningful over a byref, `volatile` only on a field), so — exactly as on the
/// Rust side — the caller decides whether what it got is legal where it stands.
let rec private splitIlModifiers (t: obj) : (bool * string) list * obj =
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(t, t.GetType(), bindings)
    if case.Name <> "Modified" then
        ([], t)
    else
        let required = fields.[0] :?> bool
        let modifierName = getProp (nonNullObj fields.[1]) "FullName" :?> string
        let rest, unmodified = splitIlModifiers (nonNullObj fields.[2])
        ((required, modifierName) :: rest, unmodified)

/// Classify the modifier chain: drop the ignorable `modopt`s, recognise the two
/// `modreq`s a real compiler emits, fail loud on any other required one.
let private peelIlModifiers (positionLabel: string) (t: obj) : bool * bool * obj =
    let mods, unmodified = splitIlModifiers t
    let mutable readonlyRef = false
    let mutable isVolatile = false
    for required, name in mods do
        if required then
            match name with
            | "System.Runtime.InteropServices.InAttribute" -> readonlyRef <- true
            | "System.Runtime.CompilerServices.IsVolatile" -> isVolatile <- true
            | other ->
                failwithf
                    "fcs-dump entities: unrecognised required custom modifier `%s` at %s"
                    other positionLabel
    (readonlyRef, isVolatile, unmodified)

let rec private renderIlTypeInScope (numTypeTypars: int) (t: obj) : string =
    let unionType = t.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(t, unionType, bindings)
    match case.Name with
    | "Void" -> "System.Void"
    | "Value"
    | "Boxed" ->
        // Both wrap a single `ILTypeSpec`. ILTypeSpec carries an
        // `Enclosing : string list` plus a leaf `Name` (with the
        // namespace folded into the first enclosing entry when nested,
        // or into the leaf when non-nested). Join with `/` to match the
        // Rust normaliser's nested-type encoding; strip the ECMA-335
        // backtick-arity suffix per segment.
        let tspec = nonNullObj fields.[0]
        let typeRef = getProp tspec "TypeRef"
        let enclosing =
            getProp typeRef "Enclosing" :?> System.Collections.IEnumerable
            |> Seq.cast<string>
            |> Seq.toList
        let leafName = getProp typeRef "Name" :?> string
        let joined = String.concat "/" (enclosing @ [ leafName ])
        let baseName = stripAritySuffix joined
        let genericArgs =
            getProp tspec "GenericArgs" :?> System.Collections.IEnumerable
            |> Seq.cast<obj>
            |> Seq.toList
        if List.isEmpty genericArgs then
            baseName
        else
            sprintf "%s<%s>" baseName (genericArgs |> List.map (renderIlTypeInScope numTypeTypars) |> String.concat ", ")
    | "Array" ->
        let shape = nonNullObj fields.[0]
        let rank = getProp shape "Rank" :?> int
        let elem = renderIlTypeInScope numTypeTypars (nonNullObj fields.[1])
        sprintf "%s[%s]" elem (String.replicate (rank - 1) ",")
    | "Byref" -> sprintf "%s&" (renderIlTypeInScope numTypeTypars (nonNullObj fields.[0]))
    | "Ptr" -> sprintf "%s*" (renderIlTypeInScope numTypeTypars (nonNullObj fields.[0]))
    | "TypeVar" ->
        let idx = int (fields.[0] :?> uint16)
        if idx < numTypeTypars then
            sprintf "!T%d" idx
        else
            sprintf "!!M%d" (idx - numTypeTypars)
    | "Modified" ->
        // Peel per II.7.1.1 (see `peelIlModifiers`), then render what is left.
        // A read-only byref (`modreq(InAttribute)` over `Byref`) renders
        // `readonly T&`, matching `render_type` on the Rust side; `volatile` is
        // a field-level marker with no place in a type rendering, and reaching
        // it here means it sat somewhere the Rust projector refuses.
        let readonlyRef, isVolatile, unmodified = peelIlModifiers "an IL type" t
        if isVolatile then
            failwith "fcs-dump entities: `volatile` modifier outside a field type"
        let innerCase, _ =
            FSharpValue.GetUnionFields(
                unmodified,
                unmodified.GetType(),
                BindingFlags.Public ||| BindingFlags.NonPublic
            )
        if readonlyRef && innerCase.Name <> "Byref" then
            failwith "fcs-dump entities: read-only-ref modifier (`modreq(InAttribute)`) not over a byref"
        let rendered = renderIlTypeInScope numTypeTypars unmodified
        if readonlyRef then sprintf "readonly %s" rendered else rendered
    | "FunctionPointer" ->
        failwith "fcs-dump entities: IL field of function-pointer type (ILType.FunctionPointer) not supported"
    | other ->
        failwithf "fcs-dump entities: unhandled IL type case '%s'" other

/// Render an [`ILType`] outside any generic scope. Any `TypeVar` encountered
/// fails loud — use [`renderIlTypeInScope`] when the signature can legally
/// reference type-parameters.
let private renderIlType (t: obj) : string = renderIlTypeInScope 0 t

/// Project an [`ILFieldDef`]'s access mask to the 6-way string used by
/// both sides of the diff. ECMA-335 packs the access into
/// `FieldAttributes.FieldAccessMask`; the numeric layout matches
/// `MethodAttributes.MemberAccessMask` but the type differs, so we mask
/// against `FieldAttributes` constants explicitly.
let private fieldAccessStringFromAttributes (attrs: System.Reflection.FieldAttributes) : string =
    match attrs &&& System.Reflection.FieldAttributes.FieldAccessMask with
    | System.Reflection.FieldAttributes.Public -> "Public"
    | System.Reflection.FieldAttributes.Private -> "Private"
    | System.Reflection.FieldAttributes.Family -> "Protected"
    | System.Reflection.FieldAttributes.Assembly -> "Internal"
    | System.Reflection.FieldAttributes.FamORAssem -> "ProtectedOrInternal"
    | System.Reflection.FieldAttributes.FamANDAssem -> "ProtectedAndInternal"
    | System.Reflection.FieldAttributes.PrivateScope ->
        // PrivateScope == CompilerControlled in ECMA-335; the Rust-side
        // reader rejects this with `UnsupportedEcmaLayout`. Match here
        // so a future fixture hitting it fails loud rather than
        // silently collapsing to "Public".
        failwith "fcs-dump entities: FieldAttributes.PrivateScope (CompilerControlled) is unsupported"
    | other ->
        failwithf "fcs-dump entities: unrecognised masked FieldAttributes: %A" other

/// If `e` is backed by IL metadata, return its [`ILTypeDef`] (as an
/// untyped `obj` — `ILTypeDef` is internal to FCS, so we deal with it
/// only through reflection). Returns `None` for F#-defined entities,
/// whose fields are reachable through the public `FSharpFields` surface.
let private tryGetIlTypeDef (e: FSharpEntity) : obj option =
    // `FSharpEntity.Entity` returns the underlying `TyconRef`. The
    // `.fsi` hides the accessor from F# consumers but the IL stays
    // public, so a reflection lookup succeeds. `TyconRef.IsILTycon`
    // and `TyconRef.ILTyconRawMetadata` delegate through `Deref` so we
    // can call them on the ref directly.
    let tyconRef = getProp e "Entity"
    let isIlTycon = getProp tyconRef "IsILTycon" :?> bool
    if isIlTycon then Some (getProp tyconRef "ILTyconRawMetadata") else None

/// Read the [`ILFieldDef`] rows on an [`ILTypeDef`]. `Fields.AsList()`
/// is internal to FCS but the IL stays public; invoke it through
/// reflection so we get the same enumeration FCS itself uses for
/// IL-enum projection (`Symbols.fs:FSharpFields`).
let private ilTypeDefFields (ilTypeDef: obj) : obj list =
    let fields = getProp ilTypeDef "Fields"
    let asList =
        let t = fields.GetType()
        match t.GetMethod("AsList", reflectInstanceFlags) with
        | null ->
            failwithf "fcs-dump entities: reflection failed to locate ILFieldDefs.AsList on %s" t.FullName
        | mi -> nonNullObj (mi.Invoke(fields, [||]))
    asList :?> System.Collections.IEnumerable
    |> Seq.cast<obj>
    |> Seq.toList

/// Mirror FCS's `AccessibleFromSomeFSharpCode` predicate for fields.
/// The diff oracle compares only what both sides can observe; the Rust
/// normaliser drops `Private` / `Internal` / `ProtectedAndInternal` on
/// its side, and the FCS-side public surface (`MembersFunctionsAndValues`,
/// the `FSharpFields` path for F# records) already filters these out.
/// Our raw IL walk doesn't, so apply the same filter here to keep the
/// JSON contract honest — see the comment on `fixture_my_lib_json` in
/// `tests/assembly_diff.rs`.
let private ilFieldAccessibleFromSomeFSharpCode (attrs: System.Reflection.FieldAttributes) : bool =
    match attrs &&& System.Reflection.FieldAttributes.FieldAccessMask with
    | System.Reflection.FieldAttributes.Public
    | System.Reflection.FieldAttributes.Family
    | System.Reflection.FieldAttributes.FamORAssem -> true
    | System.Reflection.FieldAttributes.Private
    | System.Reflection.FieldAttributes.Assembly
    | System.Reflection.FieldAttributes.FamANDAssem
    | System.Reflection.FieldAttributes.PrivateScope -> false
    | other ->
        failwithf "fcs-dump entities: unrecognised masked FieldAttributes: %A" other

/// Probe an IL row's `CustomAttrs : ILAttributes` slot for a custom
/// attribute whose constructor's declaring type matches `fullName`. Used
/// by [`projectIlField`] and [`projectIlProperty`] to detect C# 11's
/// `[RequiredMemberAttribute]` on the raw IL surface — the FCS-side
/// `FSharpAttribute` collection that [`hasAttributeByFullName`] reads is
/// only available on entities and members, not on `ILFieldDef` /
/// `ILPropertyDef`.
///
/// `ILAttributes` is a struct (`[<Struct>]` in `il.fsi`); when we read
/// it with `getProp` (which calls `PropertyInfo.GetValue`) it is boxed,
/// and the `AsArray()` call below returns a fresh `ILAttribute[]` so
/// there's no aliasing concern. Each `ILAttribute` is a DU
/// (`Encoded`/`Decoded`) but both cases carry the constructor's
/// `Method : ILMethodSpec` — reading the declaring `ILTypeRef.FullName`
/// avoids having to special-case the DU shape.
let private hasIlAttributeByFullName (fullName: string) (ilCarrier: obj) : bool =
    let attrs = getProp ilCarrier "CustomAttrs"
    let asArray =
        let t = attrs.GetType()
        match t.GetMethod("AsArray", System.Type.EmptyTypes) with
        | null ->
            failwithf "fcs-dump entities: ILAttributes.AsArray() not found on %s" t.FullName
        | mi -> mi
    let arr = nonNullObj (asArray.Invoke(attrs, [||])) :?> System.Array
    let mutable i = 0
    let mutable found = false
    while not found && i < arr.Length do
        let attr = nonNullObj (arr.GetValue(i))
        let method = getProp attr "Method"
        let methodRef = getProp method "MethodRef"
        let declTypeRef = getProp methodRef "DeclaringTypeRef"
        let typeName = getProp declTypeRef "FullName" :?> string
        if typeName = fullName then found <- true
        i <- i + 1
    found

let private hasIlRequiredMemberAttribute (ilCarrier: obj) =
    hasIlAttributeByFullName
        "System.Runtime.CompilerServices.RequiredMemberAttribute"
        ilCarrier

// `projectIlField` lives further down (just above `projectIlProperty`)
// because it depends on the phase-4m.2 nullability helpers
// (`resolveIlPositionNullability` / `nullabilitySuffix`) defined
// alongside the IL attribute decoders.

// ============================================================================
// IL-imported property projection
// ============================================================================
//
// FCS's public `FSharpMemberOrFunctionOrValue.IsProperty` surface for
// IL-imported types is incomplete for the diff oracle: per
// `Infos.fs:GetterAccessibility` / `SetterAccessibility` (lines ~1900-1922
// in the F# compiler), an `ILProp`'s accessor accessibility is hard-coded
// to `Public`. That collapses `protected internal int X { get; set; }`
// and `public int X { get; set; }` to the same surface, which would
// silently agree with neither projector on a fixture that exercises a
// non-public property.
//
// The fix is the same reflection trick the method-access path uses
// (`tryReadIlMethodAccess` above), but applied to the raw IL surface
// for properties: walk `ILTypeDef.Properties.AsList()` directly and read
// each accessor's `MethodAttributes` by looking it up against
// `ILTypeDef.Methods.AsList()` by name.

/// Read the [`ILGenericParameterDef`] rows on an [`ILTypeDef`].
/// `ILTypeDef.GenericParams` is a plain `ILGenericParameterDef list` —
/// already a materialised list, so we read it directly rather than going
/// through an `AsList()` shim like the multi-map collections do.
let private ilTypeDefGenericParams (ilTypeDef: obj) : obj list =
    getProp ilTypeDef "GenericParams" :?> System.Collections.IEnumerable
    |> Seq.cast<obj>
    |> Seq.toList

/// Read the [`ILGenericParameterDef`] rows on an [`ILMethodDef`]. Same
/// shape as [`ilTypeDefGenericParams`] — `GenericParams` is an inline
/// `ILGenericParameterDef list`.
let private ilMethodDefGenericParams (ilMethodDef: obj) : obj list =
    getProp ilMethodDef "GenericParams" :?> System.Collections.IEnumerable
    |> Seq.cast<obj>
    |> Seq.toList

/// Project an [`ILGenericParameterDef`] (as untyped `obj`) to the JSON
/// shape the Rust normaliser reads (see `NormalisedGenericParameter` in
/// `crates/assembly/src/test_support.rs`):
///
/// ```json
/// { "Declaration": "out T", "Constraints": ["class", "new()", "..."] }
/// ```
///
/// `numTypeTypars` is the enclosing type's generic arity, threaded into
/// the [`ILType`] renderer so a constraint that itself references a typar
/// (e.g. `where U : IComparable<T>` would carry an `IComparable<!T0>`
/// constraint) projects correctly.
///
/// FCS's `ILGenericParameterDef` carries everything we need on its public
/// surface (`il.fs:1916-1927`): `Name`, `Variance` (DU
/// `NonVariant`/`CoVariant`/`ContraVariant`), the three boolean special
/// constraints (`HasReferenceTypeConstraint` / `HasNotNullableValueTypeConstraint`
/// / `HasDefaultConstructorConstraint`), the typed constraint list
/// `Constraints : ILTypes`, and `CustomAttrs : ILAttributes` for typar-level
/// attribute markers like `IsUnmanagedAttribute`. The C# 13 / F# 9
/// `allows ref struct` anti-constraint is read off `HasAllowsRefStruct`
/// (the `AllowByRefLike` `0x0020` flag bit) and emitted as the additive
/// `allows ref struct` constraint token, mirroring
/// `TypeParameter::allows_ref_struct` on the Rust side.
///
/// `unmanaged` is emitted as an *additive* constraint token alongside
/// `struct`: in IL the unmanaged constraint sets both the value-type bit
/// AND `IsUnmanagedAttribute` on the typar, so both tokens land in the
/// constraint set. Mirrors `TypeParameter::is_unmanaged` on the Rust side.

/// Returns `true` iff `t` is the F# IL `Boxed(System.ValueType)` shape —
/// the unparameterised reference to `System.ValueType`. `System.ValueType`
/// is a reference type in IL (it's the base class of every value type,
/// but ITSELF a class), so the F# IL surface represents it as
/// `ILType.Boxed(...)` rather than `ILType.Value(...)`. Used by
/// [`isUnmanagedModreqOnValueType`] to validate the canonical
/// `where T : unmanaged` constraint shape.
let private isBoxedSystemValueType (t: obj) : bool =
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(t, t.GetType(), bindings)
    if case.Name <> "Boxed" then
        false
    else
        let tspec = nonNullObj fields.[0]
        let typeRef = getProp tspec "TypeRef"
        let fullName = getProp typeRef "FullName" :?> string
        let genericArgsCount =
            getProp tspec "GenericArgs" :?> System.Collections.IEnumerable
            |> Seq.cast<obj>
            |> Seq.length
        fullName = "System.ValueType" && genericArgsCount = 0

/// Returns `true` iff `t` is exactly the C#/F# compilers' canonical
/// encoding of `where T : unmanaged` — an `ILType.Modified` with
/// `req = true`, modifier `System.Runtime.InteropServices.UnmanagedType`,
/// and underlying type `Boxed(System.ValueType)`. Anything else (a bare
/// `Modified`, a `modreq` of a different modifier, a `modreq` applied to
/// a non-`System.ValueType` constraint) returns `false` and the caller
/// falls through to `renderIlTypeInScope`, which fails loud on
/// unsupported `Modified` shapes — matches the Rust side's refuse-loud
/// arm in `project_generic_parameter`.
let private isUnmanagedModreqOnValueType (t: obj) : bool =
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(t, t.GetType(), bindings)
    if case.Name <> "Modified" then
        false
    else
        let req = fields.[0] :?> bool
        let modifier = nonNullObj fields.[1]
        let modifierFullName = getProp modifier "FullName" :?> string
        let unmodified = nonNullObj fields.[2]
        req
        && modifierFullName = "System.Runtime.InteropServices.UnmanagedType"
        && isBoxedSystemValueType unmodified

/// Find the ILAttribute on `ilCarrier`'s `CustomAttrs` whose constructor's
/// declaring type FullName equals `fullName`. Returns the raw ILAttribute
/// (as `obj`) or `None`. Refuses loud if more than one matching attribute
/// is present on the carrier — mirrors the Rust side's
/// `read_nullable_byte_attribute` duplicate guard so a hand-rolled assembly
/// can't smuggle a second decoded payload past the diff oracle.
let private tryFindIlAttributeByFullName
    (fullName: string)
    (ilCarrier: obj)
    (carrierLabel: string)
    : obj option
    =
    let attrs = getProp ilCarrier "CustomAttrs"
    let asArray =
        let t = attrs.GetType()
        match t.GetMethod("AsArray", System.Type.EmptyTypes) with
        | null ->
            failwithf "fcs-dump entities: ILAttributes.AsArray() not found on %s" t.FullName
        | mi -> mi
    let arr = nonNullObj (asArray.Invoke(attrs, [||])) :?> System.Array
    let mutable hits: obj list = []
    for i in 0 .. arr.Length - 1 do
        let attr = nonNullObj (arr.GetValue(i))
        let method = getProp attr "Method"
        let methodRef = getProp method "MethodRef"
        let declTypeRef = getProp methodRef "DeclaringTypeRef"
        let typeName = getProp declTypeRef "FullName" :?> string
        if typeName = fullName then
            hits <- attr :: hits
    match hits with
    | [] -> None
    | [ a ] -> Some a
    | _ ->
        failwithf
            "fcs-dump entities: %s on %s appears more than once on the same carrier"
            fullName
            carrierLabel

/// Pull the raw `byte[]` blob out of an `ILAttribute.Encoded(_, data, _)`
/// case. FCS's metadata reader populates the `Encoded` case with the
/// raw bytes but does NOT eagerly decode them — `ILAttribute.Elements`
/// reads the `elements: ILAttribElem list` slot, which is left empty by
/// the reader. Decoding requires either a call to the `internal`
/// `decodeILAttribData` (not accessible to consumers) or parsing the blob
/// ourselves.
///
/// For our well-known nullable shapes the blob format is fully
/// specified by ECMA-335 II.23.3 — see [`decodeNullableByteBlob`]. We
/// only need the raw bytes here.
///
/// Returns `None` for `Decoded` attributes (defensive — we'd then read
/// `fixedArgs` instead, but that path isn't reached by anything the
/// metadata reader produces).
let private tryGetEncodedAttributeBytes (attr: obj) : byte[] option =
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(attr, attr.GetType(), bindings)
    match case.Name with
    | "Encoded" -> Some(nonNullObj fields.[1] :?> byte[])
    | _ -> None

/// The `[obsolete ...]` string of a decoded `System.ObsoleteAttribute`, as
/// `format_obsolete` in the Rust-side `test_support` renders it.
let private renderObsolete (isError: bool) (message: string option) : string =
    match isError, message with
    | false, None -> "[obsolete]"
    | false, Some m -> sprintf "[obsolete: %s]" m
    | true, None -> "[obsolete error]"
    | true, Some m -> sprintf "[obsolete error: %s]" m

/// The `[obsolete ...]` string of the raw IL row `ilCarrier` (a property or a
/// field), or `null`: its `System.ObsoleteAttribute`'s blob (ECMA-335
/// II.23.3), decoded here because FCS leaves it encoded. The constructors are
/// `()`, `(string)` and `(string, bool)`. A named argument is refused loud: no
/// fixture sets one on a property or a field.
let private ilObsolete (carrierLabel: string) (ilCarrier: obj) : objnull =
    match tryFindIlAttributeByFullName "System.ObsoleteAttribute" ilCarrier carrierLabel with
    | None -> null
    | Some attr ->
        let refuse why =
            failwithf "fcs-dump entities: ObsoleteAttribute on %s %s" carrierLabel why
        let data =
            match tryGetEncodedAttributeBytes attr with
            | Some data -> data
            | None -> refuse "is not an encoded blob"
        let args =
            getProp (getProp attr "Method") "FormalArgTypes" :?> System.Collections.IEnumerable
            |> Seq.cast<obj>
            |> Seq.length
        use reader = new BinaryReader(new MemoryStream(data))
        if reader.ReadUInt16() <> 1us then
            refuse "has a malformed prolog"
        // A SerString: 0xFF is null, else a compressed length (II.23.2) and
        // that many bytes of UTF-8.
        let readString () =
            match int (reader.ReadByte()) with
            | 0xFF -> None
            | first ->
                let length =
                    if first &&& 0x80 = 0 then
                        first
                    elif first &&& 0x40 = 0 then
                        ((first &&& 0x3F) <<< 8) ||| int (reader.ReadByte())
                    else
                        refuse "has a message of 16 KiB or more"
                Some(System.Text.Encoding.UTF8.GetString(reader.ReadBytes length))
        let message = if args >= 1 then readString () else None
        let isError = args >= 2 && reader.ReadByte() <> 0uy
        if args > 2 then
            refuse (sprintf "has %d constructor arguments" args)
        if reader.ReadUInt16() <> 0us || reader.BaseStream.Position <> int64 data.Length then
            refuse "has named arguments or trailing bytes"
        box (renderObsolete isError message)

/// Decode the well-known "single byte" or "byte[]" shape used by the
/// `Nullable*` family of attributes. The blob format (ECMA-335 II.23.3)
/// is:
///   - 2-byte prolog: `0x01 0x00`
///   - fixed args, in declared order
///   - 2-byte little-endian named-args count (always `0x00 0x00` for
///     the nullable attributes the C# compiler emits)
///
/// For `[NullableAttribute(byte)]` and `[NullableContextAttribute(byte)]`
/// the single fixed arg is one raw byte → total blob is 5 bytes.
///
/// For `[NullableAttribute(byte[])]` the single fixed arg is a 4-byte
/// little-endian length followed by `N` raw bytes, optionally with
/// `0xFFFFFFFF` for the null-array case.
///
/// `Single b` / `Vector bs` express which case we saw; everything else
/// (malformed prolog, leftover bytes, non-empty named args) is refused
/// loud so the diff can't tip over into silent agreement on a malformed
/// payload.
type private NullableAttributePayload =
    | Single of byte
    | Vector of byte[] option

let private decodeNullableByteBlob (label: string) (data: byte[]) : NullableAttributePayload =
    if data.Length < 4 then
        failwithf
            "fcs-dump entities: %s blob is too short (%d bytes; need prolog + named-args count)"
            label
            data.Length
    if data.[0] <> 0x01uy || data.[1] <> 0x00uy then
        failwithf
            "fcs-dump entities: %s blob has malformed prolog 0x%02x 0x%02x (expected 0x01 0x00)"
            label
            (int data.[0])
            (int data.[1])
    // Named args count occupies the trailing two bytes (LE uint16).
    let namedCount =
        (int data.[data.Length - 2])
        ||| ((int data.[data.Length - 1]) <<< 8)
    if namedCount <> 0 then
        failwithf
            "fcs-dump entities: %s blob carries %d named arg(s) (expected 0)"
            label
            namedCount
    let fixedArgsBytes = data.Length - 4
    if fixedArgsBytes = 1 then
        Single data.[2]
    elif fixedArgsBytes >= 4 then
        // 4-byte LE length prefix. 0xFFFFFFFF encodes a null array.
        let len =
            (uint32 data.[2])
            ||| ((uint32 data.[3]) <<< 8)
            ||| ((uint32 data.[4]) <<< 16)
            ||| ((uint32 data.[5]) <<< 24)
        if len = 0xFFFFFFFFu then
            if fixedArgsBytes <> 4 then
                failwithf
                    "fcs-dump entities: %s blob declares null-array but carries %d trailing bytes"
                    label
                    (fixedArgsBytes - 4)
            Vector None
        else
            let n = int len
            if fixedArgsBytes <> 4 + n then
                failwithf
                    "fcs-dump entities: %s byte[] blob length-prefix %d disagrees with payload \
                     size %d"
                    label
                    n
                    (fixedArgsBytes - 4)
            let bs = Array.sub data 6 n
            Vector(Some bs)
    else
        failwithf
            "fcs-dump entities: %s blob carries %d fixed-arg bytes (expected 1 for byte form or \
             >=4 for byte[] form)"
            label
            fixedArgsBytes

let private validateNullableByte (label: string) (b: byte) : byte =
    if b > 2uy then
        failwithf
            "fcs-dump entities: %s carries byte value %d (expected 0/1/2)"
            label
            (int b)
    b

/// Per-node nullability source: the payload of `[NullableAttribute]` in
/// one of its two shapes. The scalar form (or the equivalent length-1
/// vector) broadcasts the same byte to every annotable position the
/// walker visits. The vector form supplies one byte per annotable
/// position in pre-order DFS over the type tree (matches the F#
/// compiler's `Nullness.ImportILTypeWithNullness` walk in
/// `dotnet/fsharp/src/Compiler/Checking/import.fs`).
type private NullableByteSource =
    | NullScalar of byte
    | NullVector of byte[]

/// Length of a [`NullableByteSource`] in the vector sense — useful for
/// the post-walk "did we consume the whole vector?" assertion. A scalar
/// reports `1` (every read returns the same byte; the walker only consumes
/// once-per-position anyway).
let private nullableSourceLength (source: NullableByteSource) : int =
    match source with
    | NullScalar _ -> 1
    | NullVector bs -> bs.Length

/// Consume one byte from `source` at position `idx`, advancing `idx`.
/// Scalar form returns the same byte for every index. Vector form fails
/// loud if the walker would index past the supplied bytes — that's a
/// structural mismatch between Roslyn's emission and our walker.
let private consumeNullableByte
    (source: NullableByteSource)
    (idx: int ref)
    (label: string)
    : byte
    =
    let i = !idx
    idx := i + 1
    match source with
    | NullScalar b -> b
    | NullVector bs ->
        if i >= bs.Length then
            failwithf
                "fcs-dump entities: %s — NullableAttribute byte[] payload exhausted \
                 (the pre-order walk demands more bytes than supplied)"
                label
        bs.[i]

/// Decode the payload of `[NullableAttribute]` into a [`NullableByteSource`].
/// Bytes outside `0`/`1`/`2` are refused loud, matching the Rust-side
/// guard. A length-1 vector collapses to scalar (broadcast equivalence —
/// the F# walker uses `Idx = 0` for all reads when length 1). A null /
/// length-0 vector returns `None` — treat as "attribute absent" and let
/// the precedence ladder apply the scope default.
let private tryReadIlNullableByteSource
    (positionLabel: string)
    (ilCarrier: obj)
    : NullableByteSource option
    =
    match
        tryFindIlAttributeByFullName
            "System.Runtime.CompilerServices.NullableAttribute"
            ilCarrier
            positionLabel
    with
    | None -> None
    | Some attr ->
        let label = sprintf "NullableAttribute on %s" positionLabel
        match tryGetEncodedAttributeBytes attr with
        | None ->
            failwithf
                "fcs-dump entities: %s is in unexpected Decoded form (metadata-loaded \
                 attributes should be Encoded)"
                label
        | Some bytes ->
            match decodeNullableByteBlob label bytes with
            | Single b -> Some(NullScalar(validateNullableByte label b))
            | Vector None -> None
            | Vector(Some bs) ->
                let validated = bs |> Array.map (validateNullableByte label)
                match validated.Length with
                | 0 -> None
                | 1 -> Some(NullScalar validated.[0])
                | _ -> Some(NullVector validated)

/// Single-byte view of [`tryReadIlNullableByteSource`] — used by callsites
/// that only ever see the scalar form (typar-direct
/// `[NullableAttribute(byte)]`). Refuses the byte[] composite form loud,
/// since the F# walker treats typar position as a single annotable byte
/// (`import.fs::Nullness.evaluateFirstOrderNullnessAndAdvance` consumes
/// exactly one byte for a `TType_var` and the typar carrier never sees
/// the vector form Roslyn reserves for composite type positions).
let private tryReadIlNullableByte (positionLabel: string) (ilCarrier: obj) : byte option =
    match tryReadIlNullableByteSource positionLabel ilCarrier with
    | None -> None
    | Some(NullScalar b) -> Some b
    | Some(NullVector _) ->
        failwithf
            "fcs-dump entities: NullableAttribute on %s uses the byte[] form (per-position \
             vector); only the single-byte form is legal at typar position"
            positionLabel

/// Phase-4m.1 thin wrapper: typar-scoped label for the existing typar
/// call site.
let private readTyparNullableAttributeByte (typarName: string) (ilCarrier: obj) : byte option =
    tryReadIlNullableByte (sprintf "typar `%s`" typarName) ilCarrier

/// Decode the byte payload of `[NullableContextAttribute(byte)]` on a
/// scope (method or type). The context attribute is always single-byte —
/// it's Roslyn's condensed form when many positions in the same scope
/// share the same annotation. Refuse loud on missing/extra payload or
/// invalid byte values, matching the Rust-side
/// `detect_nullable_context_attribute` guards.
let private readNullableContextAttributeByte (scopeLabel: string) (ilCarrier: obj) : byte option =
    match
        tryFindIlAttributeByFullName
            "System.Runtime.CompilerServices.NullableContextAttribute"
            ilCarrier
            scopeLabel
    with
    | None -> None
    | Some attr ->
        let label = sprintf "NullableContextAttribute on %s" scopeLabel
        match tryGetEncodedAttributeBytes attr with
        | None ->
            failwithf
                "fcs-dump entities: %s is in unexpected Decoded form (metadata-loaded \
                 attributes should be Encoded)"
                label
        | Some bytes ->
            match decodeNullableByteBlob label bytes with
            | Single b -> Some(validateNullableByte label b)
            | Vector _ ->
                failwithf
                    "fcs-dump entities: %s uses the byte[] form (only the single-byte form \
                     is legal for this attribute)"
                    label

/// Read the `NullableAttribute(byte)` or `NullableAttribute(byte[])`
/// outer byte from an `FSharpAttribute` collection. Mirrors
/// [`tryReadIlNullableByte`] but works against FCS's *decoded* attribute
/// surface — used for the parameter and return-type positions, which are
/// reached through `FSharpParameter.Attributes` rather than the raw IL
/// row. The byte returned is the *outer* annotation only — inner
/// per-node nullability for composite positions (`List<string?>` etc.)
/// is read from `FSharpType.HasNullAnnotation` / `IsNullAmbivalent`,
/// which FCS's importer has already populated via
/// `Nullness.ImportILTypeWithNullness`.
let private tryReadFcsNullableByte
    (positionLabel: string)
    (attrs: System.Collections.Generic.IList<FSharpAttribute>)
    : byte option
    =
    let matches =
        attrs
        |> Seq.filter (fun a ->
            a.AttributeType.TryFullName = Some "System.Runtime.CompilerServices.NullableAttribute")
        |> Seq.toList
    match matches with
    | [] -> None
    | _ :: _ :: _ ->
        failwithf
            "fcs-dump entities: NullableAttribute on %s appears more than once \
             on the same carrier"
            positionLabel
    | [ a ] ->
        let label = sprintf "NullableAttribute on %s" positionLabel
        let args = a.ConstructorArguments
        if args.Count <> 1 then
            failwithf
                "fcs-dump entities: %s has %d ctor arg(s); expected exactly 1"
                label
                args.Count
        let _, value = args.[0]
        match value with
        | :? byte as b -> Some(validateNullableByte label b)
        | :? (obj[]) as arr ->
            if arr.Length = 0 then None
            else
                match arr.[0] with
                | :? byte as b -> Some(validateNullableByte label b)
                | other ->
                    let tyName =
                        match box other with
                        | null -> "<null>"
                        | x ->
                            match x.GetType().FullName with
                            | null -> x.GetType().Name
                            | n -> n
                    failwithf
                        "fcs-dump entities: %s byte[] element 0 has unexpected runtime type %s"
                        label
                        tyName
        | :? (byte[]) as bs ->
            if bs.Length = 0 then None
            else Some(validateNullableByte label bs.[0])
        | other ->
            let tyName =
                match other with
                | null -> "<null>"
                | x ->
                    match x.GetType().FullName with
                    | null -> x.GetType().Name
                    | n -> n
            failwithf
                "fcs-dump entities: %s ctor arg has unexpected runtime type %s"
                label
                tyName

/// Render a resolved nullable byte as the suffix the Rust-side
/// normaliser emits after a type rendering. The empty string for
/// `None`/`Some 0` keeps the existing pre-4m.1 fixture output stable;
/// `!` and `?` were chosen to mirror the C# user-facing syntax for
/// not-annotated vs annotated reference types.
let private nullabilitySuffix (n: byte option) : string =
    match n with
    | None
    | Some 0uy -> ""
    | Some 1uy -> "!"
    | Some 2uy -> "?"
    | Some b ->
        failwithf
            "fcs-dump entities: internal — unexpected validated nullable byte %d"
            (int b)

/// Whether an [`ILType`] position can meaningfully carry a nullable
/// annotation. Mirrors `type_is_annotable` on the Rust side: value-type
/// primitives, byrefs and pointers are not annotable; reference-type
/// primitives, arrays, typars and named types are. We treat `Boxed` (a
/// reference to a class or boxed value) as annotable and `Value` (a
/// value-type by reference) as not. `Named` value-types reach us as
/// `Value`, so the same caveat the Rust side notes — a real `Named` struct
/// can't be distinguished from a class without resolving the typedef —
/// only bites for the FCS path (see [`fcsTypeIsAnnotable`]).
let private ilTypeIsAnnotable (t: obj) : bool =
    let unionType = t.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, _ = FSharpValue.GetUnionFields(t, unionType, bindings)
    match case.Name with
    | "Boxed" -> true
    | "Array" -> true
    | "TypeVar" -> true
    | "Value" -> false
    | "Byref" -> false
    | "Ptr" -> false
    | "Void" -> false
    | "Modified" -> false
    | "FunctionPointer" -> false
    | _ -> false

/// Apply the precedence ladder for a non-typar position whose attributes
/// live on a raw IL carrier (field, property, event, parameter or return
/// `ParameterMetadata`). Mirrors `resolve_position_nullability` on the
/// Rust side.
let private resolveIlPositionNullability
    (positionLabel: string)
    (ilCarrier: obj)
    (positionType: obj)
    (enclosingContext: byte option)
    : byte option
    =
    match tryReadIlNullableByte positionLabel ilCarrier with
    | Some _ as direct -> direct
    | None ->
        if ilTypeIsAnnotable positionType then
            enclosingContext
        else
            None

/// Apply the precedence ladder for a non-typar position whose attributes
/// live on an `FSharpAttribute` list (parameter / return). The
/// `positionType` is the *referent* — byref unwrapping must happen
/// before this is called, matching the Rust-side gate.
let private resolveFcsPositionNullability
    (positionLabel: string)
    (attrs: System.Collections.Generic.IList<FSharpAttribute>)
    (positionType: FSharpType)
    (enclosingContext: byte option)
    : byte option
    =
    match tryReadFcsNullableByte positionLabel attrs with
    | Some _ as direct -> direct
    | None ->
        if fcsTypeIsAnnotable positionType then
            enclosingContext
        else
            None

/// Examine an [`ILType`] of `Value` shape to see whether it names
/// `System.Nullable``1`. The F# compiler's `Nullness.isSystemNullable`
/// (at `import.fs:270-274`) governs the outer-byte decision here: the
/// outer wrapper consumes no byte (`evaluateFirstOrderNullnessAndAdvance`
/// returns `flags` unchanged at `import.fs:281`), but the inner `T` is
/// still walked normally — the `Boxed | Value` branch at
/// `import.fs:334` unconditionally recurses into `tspec.GenericArgs`.
let private ilTypeSpecIsSystemNullable (tspec: obj) : bool =
    let typeRef = getProp tspec "TypeRef"
    let enclosing =
        getProp typeRef "Enclosing" :?> System.Collections.IEnumerable
        |> Seq.cast<string>
        |> Seq.toList
    let leafName = getProp typeRef "Name" :?> string
    // ECMA-335 emits `System.Nullable` with the `1` arity suffix in
    // its `Name` field. Two encoded shapes appear in practice and the
    // F# importer accepts both (`import.fs:270-274`'s `isSystemNullable`):
    //   `Name="Nullable``1"; Enclosing=["System"]`     — typical
    //   `Name="System.Nullable``1"; Enclosing=[]`     — flattened
    let stripped = stripAritySuffix leafName
    (enclosing = [ "System" ] && stripped = "Nullable")
    || (List.isEmpty enclosing && stripped = "System.Nullable")

/// Walk an [`ILType`] in pre-order DFS, consuming bytes from `source`
/// in lockstep with the annotable positions the walker visits.
/// Produces a rendered string with embedded per-node nullability suffixes
/// (`!`, `?`, or none). Mirrors the F# compiler's
/// `Nullness.ImportILTypeWithNullness` walk
/// (`dotnet/fsharp/src/Compiler/Checking/import.fs:276-360`) and the
/// Rust side's nullness-aware type walk (`walk_nullable_sig`).
///
/// Byte-consumption rules per ECMA-335 II.23.2.12 / Roslyn emission:
///   - `Boxed` (reference to class or boxed value): 1 byte consumed,
///     mapped via `0/1/2 → ""/"!"/"?"`.
///   - `Value` for non-generic value type: 0 bytes; no suffix.
///   - `Value` for generic value type *other than* `System.Nullable`:
///     1 byte consumed and **discarded** (forced to no-suffix);
///     args walked normally. Mirrors `import.fs:282`.
///   - `Value` for `System.Nullable<T>`: 0 bytes for the wrapper itself
///     (matches `isSystemNullable` early-out at `import.fs:281`), but the
///     inner `T` is still walked normally because the importer's
///     `Boxed | Value` branch unconditionally recurses into
///     `tspec.GenericArgs` (`import.fs:334`). Roslyn emits per-position
///     bytes for `T` accordingly.
///   - `Array` / `Vector`: 1 byte consumed for the array itself; element
///     walked normally.
///   - `Byref`: 0 bytes for the wrapper; referent walked normally.
///   - `Ptr` / `FunctionPointer`: pointer interiors are not walked with
///     nullness (mirrors `import.fs:342-348` which recurses without
///     `evaluateFirstOrderNullnessAndAdvance`). The wrapper consumes no
///     byte; the referent is rendered structurally only.
///   - `TypeVar`: 1 byte consumed (typar position is annotable).
let rec private walkIlTypeWithNullness
    (numTypeTypars: int)
    (source: NullableByteSource)
    (idx: int ref)
    (t: obj)
    : string
    =
    let unionType = t.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(t, unionType, bindings)
    let nullByteToSuffix (b: byte) : string =
        match b with
        | 0uy -> ""
        | 1uy -> "!"
        | 2uy -> "?"
        | other -> failwithf "fcs-dump entities: internal — unexpected validated nullable byte %d" (int other)
    match case.Name with
    | "Void" -> "System.Void"
    | "Value"
    | "Boxed" ->
        let tspec = nonNullObj fields.[0]
        let typeRef = getProp tspec "TypeRef"
        let enclosing =
            getProp typeRef "Enclosing" :?> System.Collections.IEnumerable
            |> Seq.cast<string>
            |> Seq.toList
        let leafName = getProp typeRef "Name" :?> string
        let joined = String.concat "/" (enclosing @ [ leafName ])
        let baseName = stripAritySuffix joined
        let genericArgs =
            getProp tspec "GenericArgs" :?> System.Collections.IEnumerable
            |> Seq.cast<obj>
            |> Seq.toList
        let isValueType = case.Name = "Value"
        let isNullable = isValueType && ilTypeSpecIsSystemNullable tspec
        let suffix =
            if isValueType then
                if isNullable then
                    "" // System.Nullable: no byte consumed
                elif List.isEmpty genericArgs then
                    "" // non-generic value type: no byte consumed
                else
                    // generic value type: consume one byte but discard
                    let _ =
                        consumeNullableByte source idx (sprintf "generic value type `%s` (byte discarded)" baseName)
                    ""
            else
                let b = consumeNullableByte source idx (sprintf "reference type `%s`" baseName)
                nullByteToSuffix b
        let renderedArgs =
            // `System.Nullable<T>` only skips the OUTER byte (see
            // `isSystemNullable` early-out at `import.fs:281`); the
            // inner `T` still walks normally because the importer's
            // `Boxed | Value` branch unconditionally recurses into
            // `tspec.GenericArgs` (`import.fs:334`). So a payload like
            // `Nullable<KeyValuePair<string?, int>>` consumes bytes for
            // the inner KVP (discarded), the `string` arg, and the
            // `int` arg (0 bytes) — even though the outer Nullable
            // itself consumes nothing.
            if List.isEmpty genericArgs then
                []
            else
                genericArgs |> List.map (walkIlTypeWithNullness numTypeTypars source idx)
        let withArgs =
            if List.isEmpty renderedArgs then baseName
            else sprintf "%s<%s>" baseName (String.concat ", " renderedArgs)
        sprintf "%s%s" withArgs suffix
    | "Array" ->
        let b = consumeNullableByte source idx "array"
        let suffix = nullByteToSuffix b
        let shape = nonNullObj fields.[0]
        let rank = getProp shape "Rank" :?> int
        let elem = walkIlTypeWithNullness numTypeTypars source idx (nonNullObj fields.[1])
        // The outer-array suffix sits *after* the brackets: `T?[]` is
        // `<T's render><T's suffix><array brackets><array's outer suffix>`.
        // Matches `render_type` on the Rust side, which prints
        // `System.String?[]!` for `string?[]` rather than
        // `System.String?![]`.
        sprintf "%s[%s]%s" elem (String.replicate (rank - 1) ",") suffix
    | "Byref" ->
        // Byref wrapper consumes no byte; the referent walks normally.
        // Callers are expected to have already unwrapped the byref before
        // applying the position-level annotability gate, but emit a
        // tolerant render here in case a future fixture lands a byref in
        // an inner generic position.
        sprintf "%s&" (walkIlTypeWithNullness numTypeTypars source idx (nonNullObj fields.[0]))
    | "Ptr" ->
        // Pointer interiors are not walked with nullness — render the
        // referent structurally to preserve the rendered shape, but do
        // not consume any bytes.
        sprintf "%s*" (renderIlTypeInScope numTypeTypars (nonNullObj fields.[0]))
    | "TypeVar" ->
        let b = consumeNullableByte source idx "typar"
        let suffix = nullByteToSuffix b
        let i = int (fields.[0] :?> uint16)
        let name =
            if i < numTypeTypars then sprintf "!T%d" i
            else sprintf "!!M%d" (i - numTypeTypars)
        sprintf "%s%s" name suffix
    | "Modified" ->
        // A modifier is not an annotable position: FCS threads the flag cursor
        // straight through it (`import.fs:350`), as does Roslyn's encoder, so
        // peeling consumes no byte. The two recognised markers are *outer*-only
        // (the byref-position and field paths peel them before the walk starts),
        // so meeting one here means it sat at a nested position — which the Rust
        // `walk_nullable_sig` refuses. Mirror that.
        let readonlyRef, isVolatile, unmodified =
            peelIlModifiers "a nested type position" (nonNullObj t)
        if readonlyRef || isVolatile then
            failwith
                "fcs-dump entities: recognised custom modifier at a nested type position — unsupported"
        walkIlTypeWithNullness numTypeTypars source idx unmodified
    | "FunctionPointer" ->
        failwith "fcs-dump entities: IL field of function-pointer type (ILType.FunctionPointer) not supported"
    | other ->
        failwithf "fcs-dump entities: unhandled IL type case '%s'" other

/// Returns `true` iff the outermost node of an [`ILType`] consumes a
/// nullable byte (and therefore produces a suffix character) during the
/// walk. Generic value types consume a byte but discard it (forcing the
/// outer to `Oblivious`, suffix empty) — so they read as
/// non-suffix-emitting here. Mirrors the table in [`walkIlTypeWithNullness`].
let private ilTypeOuterEmitsSuffix (positionType: obj) : bool =
    let unionType = positionType.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, _ = FSharpValue.GetUnionFields(positionType, unionType, bindings)
    match case.Name with
    | "Value" -> false // value types: byte may be consumed but the suffix is always empty
    | "Boxed" | "Array" | "TypeVar" -> true
    | _ -> false // Byref, Ptr, FunctionPointer, Modified, Void

/// Top-level entry for rendering an [`ILType`] at a non-typar position
/// (field, property, event, parameter, return) with per-node nullability
/// suffixes embedded. Applies the precedence ladder (direct
/// `[NullableAttribute]` → enclosing `[NullableContextAttribute]` byte
/// → Oblivious) to derive the [`NullableByteSource`], walks the type
/// tree, and asserts the byte vector was fully consumed.
///
/// Returns `(body, outerSuffix)` — most callers just want
/// `body + outerSuffix` (see [`renderIlTypeWithNullness`]). The byref-
/// return rendering path needs them separately so it can re-insert the
/// `&` between body and outer suffix: the Rust-side renders byref
/// returns as `T&{suffix}`, never `T{suffix}&`.
let private renderIlTypeWithNullnessSplit
    (numTypeTypars: int)
    (positionLabel: string)
    (ilCarrier: obj)
    (positionType: obj)
    (enclosingContext: byte option)
    : string * string
    =
    let source =
        match tryReadIlNullableByteSource positionLabel ilCarrier with
        | Some s -> Some s
        | None ->
            // No direct attribute. Broadcast the enclosing scope's
            // `NullableContextAttribute` byte (if any) across every
            // annotable position visited by the walk. The walker
            // itself decides per-node whether to consume a byte, so we
            // can pass the source unconditionally — non-annotable
            // outers (non-generic value types, `System.Nullable<T>`)
            // are correctly handled by the walker without an outer
            // gate, while generic value types correctly propagate the
            // context byte into their reference-typed args.
            match enclosingContext with
            | Some b -> Some(NullScalar b)
            | None -> None
    match source with
    | None ->
        // Nothing to walk. Use the existing renderer for the
        // suffix-free render; outer position is Oblivious / no annotation.
        renderIlTypeInScope numTypeTypars positionType, ""
    | Some s ->
        let idx = ref 0
        let rendered = walkIlTypeWithNullness numTypeTypars s idx positionType
        // Scalar form broadcasts the same byte to every annotable
        // position and never "exhausts"; the vector form must be fully
        // consumed (matches the structural-error refusal on the Rust
        // side).
        match s with
        | NullScalar _ -> ()
        | NullVector bs ->
            if !idx <> bs.Length then
                failwithf
                    "fcs-dump entities: NullableAttribute on %s carries %d byte(s) but the \
                     pre-order walk consumed %d (length mismatch)"
                    positionLabel
                    bs.Length
                    !idx
        // Determine the outer suffix from the position type. The walker
        // appends it at the very end of the rendered body, so we can
        // peel it off by length. The outer byte is byte index 0 of the
        // source (for `Vector`) or the broadcast byte (for `Scalar`).
        let outerByte =
            match s with
            | NullScalar b -> b
            | NullVector bs -> if bs.Length = 0 then 0uy else bs.[0]
        let outerSuffix =
            if ilTypeOuterEmitsSuffix positionType then
                match outerByte with
                | 0uy -> ""
                | 1uy -> "!"
                | 2uy -> "?"
                | _ -> ""
            else
                ""
        if outerSuffix = "" then
            rendered, ""
        else
            rendered.Substring(0, rendered.Length - outerSuffix.Length), outerSuffix

/// Composed form of [`renderIlTypeWithNullnessSplit`] returning
/// `body + outerSuffix`. The default for callers that don't need to
/// re-arrange the byref `&` around the suffix.
let private renderIlTypeWithNullness
    (numTypeTypars: int)
    (positionLabel: string)
    (ilCarrier: obj)
    (positionType: obj)
    (enclosingContext: byte option)
    : string
    =
    let body, suffix =
        renderIlTypeWithNullnessSplit numTypeTypars positionLabel ilCarrier positionType enclosingContext
    body + suffix

/// Whether a position's IL carrier (field, parameter, or method return) carries
/// one of the *attribute* encodings of a read-only byref: `[IsReadOnly]` (C# 7.2
/// `in`, a `ref readonly` field/return) or `[RequiresLocation]` (C# 12
/// `ref readonly` parameter). Mirrors the Rust `has_readonly_ref_attribute`;
/// callers OR it with the `modreq(InAttribute)` they peeled off the signature,
/// and consult it only for a position they have already established is a byref.
let private hasReadonlyRefAttribute (ilCarrier: obj) : bool =
    hasIlAttributeByFullName "System.Runtime.CompilerServices.IsReadOnlyAttribute" ilCarrier
    || hasIlAttributeByFullName "System.Runtime.CompilerServices.RequiresLocationAttribute" ilCarrier

/// Render a byref-capable outer position (a field or property/indexer type)
/// with per-node nullness, returning `(rendered, isVolatile)`. A top-level
/// `ILType.Byref` (`ref T`) renders as `T&{suffix}` — the byref wrapper carries
/// no nullness, so the referent's position suffix sits *after* the `&`, matching
/// the Rust side's `render_type(ByRef(t)) + nullability_suffix` and the
/// byref-*return* path ([`renderReturnType`]). Anything else renders straight
/// through. Without the byref-strip the plain walk would emit `T{suffix}&`
/// (suffix inside the `&`), diverging from the Rust model for a
/// nullable-reference referent (`ref string?` → `System.String&?`, not
/// `System.String?&`).
///
/// Custom modifiers are peeled first ([`peelIlModifiers`]), mirroring the Rust
/// `walk_byref_position`: a `modreq(InAttribute)` over the byref makes it
/// read-only (`readonly T&`, a C# `ref readonly` field/indexer), and a
/// `modreq(IsVolatile)` is handed back to the caller — only a *field* may
/// interpret it, so a property carrying one must fail loud.
let private renderPositionTypeWithByref
    (numTypeTypars: int)
    (positionLabel: string)
    (ilCarrier: obj)
    (positionType: obj)
    (enclosingContext: byte option)
    : string * bool
    =
    let modifierReadonly, isVolatile, positionType = peelIlModifiers positionLabel positionType
    // Read-only-ness has two encodings and the Rust model unions them: the
    // `modreq(InAttribute)` (emitted only where the CLI must match on it — a
    // byref return, the property type mirroring it) and, otherwise, an
    // `[IsReadOnly]` attribute on the position (a `ref readonly` field). See
    // `has_readonly_ref_attribute` in `ecma335_assembly.rs`.
    let readonlyRef = modifierReadonly || hasReadonlyRefAttribute ilCarrier
    let unionType = positionType.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(positionType, unionType, bindings)
    if case.Name = "Byref" then
        let referent = nonNullObj fields.[0]
        let body, suffix =
            renderIlTypeWithNullnessSplit numTypeTypars positionLabel ilCarrier referent enclosingContext
        let prefix = if readonlyRef then "readonly " else ""
        (sprintf "%s%s&%s" prefix body suffix), isVolatile
    else
        if readonlyRef then
            failwithf
                "fcs-dump entities: read-only-ref modifier (`modreq(InAttribute)`) not over a byref at %s"
                positionLabel
        (renderIlTypeWithNullness numTypeTypars positionLabel ilCarrier positionType enclosingContext),
        isVolatile

let private projectIlGenericParameter
    (numTypeTypars: int)
    (contextNullability: byte option)
    (ilGenericParameterDef: obj)
    : objnull
    =
    let name = getProp ilGenericParameterDef "Name" :?> string
    let variance = getProp ilGenericParameterDef "Variance"
    let varianceType = variance.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let varianceCase, _ = FSharpValue.GetUnionFields(variance, varianceType, bindings)
    let declaration =
        match varianceCase.Name with
        | "NonVariant" -> name
        | "CoVariant" -> sprintf "out %s" name
        | "ContraVariant" -> sprintf "in %s" name
        | other ->
            failwithf "fcs-dump entities: unhandled ILGenericVariance case '%s'" other
    let hasClass = getProp ilGenericParameterDef "HasReferenceTypeConstraint" :?> bool
    let hasStruct = getProp ilGenericParameterDef "HasNotNullableValueTypeConstraint" :?> bool
    let hasNew = getProp ilGenericParameterDef "HasDefaultConstructorConstraint" :?> bool
    // The C# 13 / F# 9 `allows ref struct` anti-constraint — the
    // `AllowByRefLike` (`0x0020`) bit. Independent of the other special
    // constraints; mirrors `TypeParameter::allows_ref_struct` on the Rust side.
    let hasAllowsRefStruct = getProp ilGenericParameterDef "HasAllowsRefStruct" :?> bool
    let mutable hasUnmanaged =
        hasIlAttributeByFullName
            "System.Runtime.CompilerServices.IsUnmanagedAttribute"
            ilGenericParameterDef
    let typeConstraints =
        getProp ilGenericParameterDef "Constraints" :?> System.Collections.IEnumerable
        |> Seq.cast<obj>
        |> Seq.choose (fun t ->
            if isUnmanagedModreqOnValueType t then
                hasUnmanaged <- true
                None
            else
                Some(renderIlTypeInScope numTypeTypars t))
        |> Seq.toArray
    // Mirror the Rust-side guard: `unmanaged` is documented as
    // additive on top of `struct`, never standalone. If
    // `IsUnmanagedAttribute` (or the modreq path that folds into
    // `hasUnmanaged`) is present without `HasNotNullableValueTypeConstraint`,
    // the metadata is malformed — refuse loud so the two projectors stay in
    // lockstep on this edge case.
    if hasUnmanaged && not hasStruct then
        failwithf
            "fcs-dump entities: generic parameter `%s` carries the `unmanaged` \
             signal (IsUnmanagedAttribute or modreq(UnmanagedType)) without the \
             value-type special-constraint bit — `unmanaged` is additive on top \
             of `struct`, never standalone"
            name
    // Phase 4m.1: a typar-direct `[NullableAttribute(byte)]` wins; otherwise
    // the enclosing scope's `[NullableContextAttribute(byte)]` (passed in as
    // `contextNullability`) supplies the default. Byte 0 → no token,
    // 1 → `notnull`, 2 → `nullable`. Mirrors the Rust-side
    // `direct.or(context).unwrap_or(Oblivious)` fold.
    let directNullability = readTyparNullableAttributeByte name ilGenericParameterDef
    let effectiveNullability =
        match directNullability with
        | Some b -> Some b
        | None -> contextNullability
    let nullabilityToken =
        match effectiveNullability with
        | Some 1uy -> Some "notnull"
        | Some 2uy -> Some "nullable"
        | _ -> None
    let constraints =
        [|
            if hasClass then "class"
            if hasStruct then "struct"
            if hasNew then "new()"
            if hasUnmanaged then "unmanaged"
            if hasAllowsRefStruct then "allows ref struct"
            match nullabilityToken with
            | Some t -> t
            | None -> ()
            yield! typeConstraints
        |]
    box {| Declaration = declaration; Constraints = constraints |}

/// Look up the [`ILMethodDef`] for an IL-imported
/// [`FSharpMemberOrFunctionOrValue`] via the same reflection trick
/// [`tryReadIlMethodAccess`] uses to reach `RawMetadata`. Returns `None`
/// for non-IL methods (F#-defined, provided, etc.) where the caller falls
/// back to the FCS-public surface.
let private tryGetIlMethodDef (m: FSharpMemberOrFunctionOrValue) : obj option =
    let data = getProp m "Data"
    let isMethodLike =
        let isProp (name: string) : bool = getProp data name :?> bool
        isProp "IsM" || isProp "IsC"
    if not isMethodLike then None
    else
        let methInfo = getProp data "Item"
        let isIlMeth = getProp methInfo "IsILMeth" :?> bool
        if not isIlMeth then None
        else
            let ilMethInfo = getProp methInfo "ilMethInfo"
            Some (getProp ilMethInfo "RawMetadata")

/// Read the IL method-def rows on an [`ILTypeDef`]. Mirrors
/// [`ilTypeDefFields`]; `Methods.AsList()` is internal to FCS but the IL
/// stays public so reflection succeeds.
let private ilTypeDefMethods (ilTypeDef: obj) : obj list =
    let methods = getProp ilTypeDef "Methods"
    let asList =
        let t = methods.GetType()
        match t.GetMethod("AsList", reflectInstanceFlags) with
        | null ->
            failwithf "fcs-dump entities: reflection failed to locate ILMethodDefs.AsList on %s" t.FullName
        | mi -> nonNullObj (mi.Invoke(methods, [||]))
    asList :?> System.Collections.IEnumerable
    |> Seq.cast<obj>
    |> Seq.toList

/// Same shape as [`ilTypeDefFields`], walking `ILTypeDef.Properties.AsList()`.
let private ilTypeDefProperties (ilTypeDef: obj) : obj list =
    let properties = getProp ilTypeDef "Properties"
    let asList =
        let t = properties.GetType()
        match t.GetMethod("AsList", reflectInstanceFlags) with
        | null ->
            failwithf "fcs-dump entities: reflection failed to locate ILPropertyDefs.AsList on %s" t.FullName
        | mi -> nonNullObj (mi.Invoke(properties, [||]))
    asList :?> System.Collections.IEnumerable
    |> Seq.cast<obj>
    |> Seq.toList

/// Same shape as [`ilTypeDefProperties`], walking `ILTypeDef.Events.AsList()`.
/// See `il.fs:ILEventDefs` — the `AsList()` instance method materialises the
/// underlying `LazyOrderedMultiMap` into a flat `ILEventDef list`.
let private ilTypeDefEvents (ilTypeDef: obj) : obj list =
    let events = getProp ilTypeDef "Events"
    let asList =
        let t = events.GetType()
        match t.GetMethod("AsList", reflectInstanceFlags) with
        | null ->
            failwithf "fcs-dump entities: reflection failed to locate ILEventDefs.AsList on %s" t.FullName
        | mi -> nonNullObj (mi.Invoke(events, [||]))
    asList :?> System.Collections.IEnumerable
    |> Seq.cast<obj>
    |> Seq.toList

/// F# `option<'T>` for a reference type `T` compiles to a nullable
/// `FSharpOption<T>`: `None` is the actual `null` reference, `Some x` is
/// an `FSharpOption` instance with a public `Value : T` accessor. Reflect
/// the boxed value back into a plain `obj option` so we can pattern-match
/// in F# code without re-deriving the encoding at every call site.
let private unwrapOption (boxed: objnull) : obj option =
    match boxed with
    | null -> None
    | o -> Some (getProp o "Value")

/// Look up the [`ILMethodDef`] an [`ILMethodRef`] resolves to, against the
/// host [`ILTypeDef`]'s method-def list. The accessor name is usually
/// unique, but overloaded indexers (`this[int]` plus `this[string]`) compile
/// to accessors that share a name (`get_Item`) and differ only in their
/// parameter signature — so when the name alone is ambiguous, disambiguate by
/// the `ILMethodRef`'s `ArgTypes` against each candidate's IL parameter types.
/// This mirrors the Rust side, which binds each property to a specific
/// accessor token via ECMA-335 MethodSemantics rather than by name.
/// `numTypeTypars` is threaded only so both sides of the comparison render
/// generic positions consistently (the absolute rendering is irrelevant — we
/// compare ref-against-candidate, both rendered the same way).
let private lookupAccessor (numTypeTypars: int) (methods: obj list) (methodRef: obj) : obj =
    let refName = getProp methodRef "Name" :?> string
    let candidates =
        methods
        |> List.filter (fun m -> (getProp m "Name" :?> string) = refName)
    match candidates with
    | [ m ] -> m
    | [] ->
        failwithf "fcs-dump entities: property accessor `%s` not found in ILTypeDef.Methods" refName
    | many ->
        let refArgs =
            getProp methodRef "ArgTypes" :?> System.Collections.IEnumerable
            |> Seq.cast<obj>
            |> Seq.map (renderIlTypeInScope numTypeTypars)
            |> Seq.toList
        let paramTypes (m: obj) =
            getProp m "Parameters" :?> System.Collections.IEnumerable
            |> Seq.cast<obj>
            |> Seq.map (fun p -> renderIlTypeInScope numTypeTypars (getProp p "Type"))
            |> Seq.toList
        match many |> List.filter (fun m -> paramTypes m = refArgs) with
        | [ m ] -> m
        | [] ->
            failwithf
                "fcs-dump entities: %d methods named `%s` but none with the accessor signature [%s]"
                (List.length many) refName (String.concat ", " refArgs)
        | _ ->
            failwithf
                "fcs-dump entities: %d methods named `%s` with identical signatures — accessor lookup is ambiguous"
                (List.length many) refName

/// Validate that a property accessor's return-type signature carries
/// nothing the model can't represent. The motivating case is C# 9 `init`
/// accessors: the required `IsExternalInit` modreq lives on the *setter
/// method's* return type, not on the property's `PropertyType`, so the
/// existing `renderIlType propType` check doesn't see it. Mirrors the
/// Rust-side `project_method` walk that gets re-applied to accessors —
/// without this, an init setter would slip through and be modelled as a
/// regular `set` while the Rust side correctly rejected.
let private validateAccessorReturnType (propName: string) (kind: string) (ilMethodDef: obj) =
    let return_ = getProp ilMethodDef "Return"
    let retType = getProp return_ "Type"
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, fields = FSharpValue.GetUnionFields(retType, retType.GetType(), bindings)
    match case.Name with
    | "Modified" ->
        // `ILType.Modified (required, modifier: ILTypeRef, unmodified: ILType)`.
        // Two accessor shapes carry one legitimately, and the Rust side projects
        // exactly those two:
        //
        //   - a C# 9 `init` setter: `set_X` whose *void* return carries
        //     `modreq(System.Runtime.CompilerServices.IsExternalInit)`
        //     (a modifier run on a `void` return) — setter-only, `modreq`-only,
        //     `void`-only;
        //   - a `ref readonly` getter/indexer: `modreq(InAttribute)` over a
        //     `Byref` return, which `peelIlModifiers` recognises and the property
        //     type carries too.
        //
        // Anything else — the `init` marker on a getter, a `volatile` accessor
        // return, an unrecognised `modreq` — fails loud here exactly as the Rust
        // side refuses it; otherwise the oracle would emit a member Rust drops
        // and the differential would diverge. Keep the wording recognisable for a
        // cross-side grep.
        // Classify the whole chain rather than peeking at its head: `modopt`s may
        // sit anywhere in it, including *around* the `init` marker, and the Rust
        // `project_return` filters them out before looking at what is required.
        let mods, unmodified = splitIlModifiers retType
        let required = mods |> List.filter fst |> List.map snd
        let unmodCase, _ = FSharpValue.GetUnionFields(unmodified, unmodified.GetType(), bindings)
        let ok =
            match required with
            // Only ignorable `modopt`s (II.7.1.1): the return reads as if
            // unmodified, whatever it is — matching a `void` return whose run has
            // no required modifiers, and `classify_mods` on a non-void return.
            | [] -> true
            // The C# 9 `init` setter's marker — a setter's *void* return, only.
            | [ "System.Runtime.CompilerServices.IsExternalInit" ] ->
                kind = "setter" && unmodCase.Name = "Void"
            // A `ref readonly` getter/indexer — the marker over the byref.
            | [ "System.Runtime.InteropServices.InAttribute" ] -> unmodCase.Name = "Byref"
            | _ -> false
        if not ok then
            failwithf
                "fcs-dump entities: property `%s` %s return type carries custom modifier(s) other than an `init` setter's `modreq(IsExternalInit) void` or a `ref readonly` byref — unsupported"
                propName kind
    | _ -> ()

/// Join (least upper bound) on the C# accessibility lattice over masked
/// [`MethodAttributes`] values, mirroring the Rust-side `max_access` (which
/// also yields property accessibility — least-restrictive of the
/// accessors). The ECMA-335 lattice
/// (II.23.1.10/11) is *partial*: `Family` (protected) and `Assembly`
/// (internal) are incomparable, so a linear rank collapses them and the
/// result depends on argument order. The interesting cell is exactly the
/// case the diff harness pins on the property surface: `Family ∨ Assembly
/// = FamORAssem` (the C# "protected internal" union — accessible from
/// subclasses OR same-assembly), not whichever accessor was passed first.
///
/// Returns the masked access bits (other [`MethodAttributes`] flags are
/// dropped; callers downstream only look at the access mask anyway).
let private accessJoin
    (a: System.Reflection.MethodAttributes)
    (b: System.Reflection.MethodAttributes) : System.Reflection.MethodAttributes =
    let mask = System.Reflection.MethodAttributes.MemberAccessMask
    let ma = a &&& mask
    let mb = b &&& mask
    let validate (m: System.Reflection.MethodAttributes) =
        match m with
        | System.Reflection.MethodAttributes.Private
        | System.Reflection.MethodAttributes.FamANDAssem
        | System.Reflection.MethodAttributes.Assembly
        | System.Reflection.MethodAttributes.Family
        | System.Reflection.MethodAttributes.FamORAssem
        | System.Reflection.MethodAttributes.Public -> ()
        | System.Reflection.MethodAttributes.PrivateScope ->
            failwith "fcs-dump entities: MethodAttributes.PrivateScope (CompilerControlled) is unsupported"
        | other ->
            failwithf "fcs-dump entities: unrecognised masked MethodAttributes for accessor: %A" other
    validate ma
    validate mb
    let isP (x: System.Reflection.MethodAttributes) (target: System.Reflection.MethodAttributes) = x = target
    if isP ma System.Reflection.MethodAttributes.Public
       || isP mb System.Reflection.MethodAttributes.Public then
        System.Reflection.MethodAttributes.Public
    elif isP ma System.Reflection.MethodAttributes.FamORAssem
         || isP mb System.Reflection.MethodAttributes.FamORAssem then
        System.Reflection.MethodAttributes.FamORAssem
    elif (isP ma System.Reflection.MethodAttributes.Family
          && isP mb System.Reflection.MethodAttributes.Assembly)
         || (isP ma System.Reflection.MethodAttributes.Assembly
             && isP mb System.Reflection.MethodAttributes.Family) then
        // The partial-lattice case — Family ∨ Assembly widens to FamORAssem.
        System.Reflection.MethodAttributes.FamORAssem
    elif isP ma System.Reflection.MethodAttributes.Family
         || isP mb System.Reflection.MethodAttributes.Family then
        System.Reflection.MethodAttributes.Family
    elif isP ma System.Reflection.MethodAttributes.Assembly
         || isP mb System.Reflection.MethodAttributes.Assembly then
        System.Reflection.MethodAttributes.Assembly
    elif isP ma System.Reflection.MethodAttributes.FamANDAssem
         || isP mb System.Reflection.MethodAttributes.FamANDAssem then
        System.Reflection.MethodAttributes.FamANDAssem
    else
        System.Reflection.MethodAttributes.Private

/// `ILThisConvention` is an F# DU (`Instance | InstanceExplicit | Static`)
/// in `il.fs`. Walk it via `FSharpValue.GetUnionFields` to discriminate
/// the static case; ECMA-335 stores a property's static-ness as the
/// HASTHIS bit on the property signature blob, which FCS surfaces as
/// `ILThisConvention.Static`.
let private isStaticThisConvention (callingConv: obj) =
    let unionType = callingConv.GetType()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
    let case, _ = FSharpValue.GetUnionFields(callingConv, unionType, bindings)
    match case.Name with
    | "Static" -> true
    | "Instance"
    | "InstanceExplicit" -> false
    | other ->
        failwithf "fcs-dump entities: unhandled ILThisConvention case '%s'" other

/// Project an [`ILFieldDef`] (as an untyped `obj`) to the JSON shape
/// the Rust normaliser reads. Returns `None` for fields invisible to
/// F# code; the corresponding rows are filtered on the Rust side by
/// `accessible_from_some_fsharp_code` in `normalised_assembly.rs`.
///
/// `numTypeTypars` is the enclosing type's generic arity — threaded into
/// the [`ILType`] renderer so `T` in `Box<T>.item` projects to `!T0`.
///
/// Phase 4m.2: `typeNullableContext` is the enclosing TypeDef's
/// `[NullableContextAttribute]` byte (None when absent), used as the
/// scope-default fallback when the field carries no direct
/// `NullableAttribute`. Annotability of the field type gates the
/// fallback so a `int Foo` field stays Oblivious even under
/// `[NullableContext(1)]`.
let private projectIlField
    (numTypeTypars: int)
    (typeNullableContext: byte option)
    (ilFieldDef: obj)
    : objnull option =
    let attrs = getProp ilFieldDef "Attributes" :?> System.Reflection.FieldAttributes
    if not (ilFieldAccessibleFromSomeFSharpCode attrs) then
        None
    else
        let name = getProp ilFieldDef "Name" :?> string
        let isStatic = (attrs &&& System.Reflection.FieldAttributes.Static) <> enum 0
        let isLiteral = (attrs &&& System.Reflection.FieldAttributes.Literal) <> enum 0
        let isInitOnly = (attrs &&& System.Reflection.FieldAttributes.InitOnly) <> enum 0
        // The IL field `Type` for a `ref T` field (a `ref` field in a `ref
        // struct`) is `ILType.Byref`; `renderPositionTypeWithByref` keeps `T&`
        // with the referent's suffix after the `&`, matching the Rust model.
        let fieldType = getProp ilFieldDef "FieldType"
        // A `volatile` field's type carries `modreq(IsVolatile)` — the field type
        // is the one position that marker is meaningful, so the peel hands it back
        // here and it becomes a flag (mirroring `Field::is_volatile`), never a
        // silently-dropped modifier.
        let signature, isVolatile =
            renderPositionTypeWithByref
                numTypeTypars
                (sprintf "field `%s`" name)
                ilFieldDef
                fieldType
                typeNullableContext
        let isRequired = hasIlRequiredMemberAttribute ilFieldDef
        // The Rust side decodes `[CompilerFeatureRequired]` into the
        // field's gate set, but no MiniLib field carries one, so it projects
        // empty here. Fail loud rather than silently diverge if a future
        // fixture adds one: mirroring it would mean decoding the raw-IL
        // payload (feature string + `IsOptional`) the way the entity/method
        // paths read it from FCS's decoded `.Attributes`.
        if
            hasIlAttributeByFullName
                "System.Runtime.CompilerServices.CompilerFeatureRequiredAttribute"
                ilFieldDef
        then
            failwithf
                "fcs-dump entities: CompilerFeatureRequiredAttribute on field `%s` is not yet \
                 mirrored (no fixture exercises it; see phase 4o)"
                name
        let flags =
            [|
                if isStatic then "static" else "instance"
                // Mirror `fieldFlags`: literals (C# `const`) carry Static +
                // Literal in ECMA-335 but not InitOnly, and the diff side
                // expects them to project as `static` only. The `not isLiteral`
                // guard is belt-and-braces for a hypothetical fixture that
                // sets both bits.
                if isInitOnly && not isLiteral then "init_only"
                // The CLI `Literal` bit — a C# `const`, an enum case. Mirrors
                // `Field::is_literal`, which sema reads to decide whether an
                // opened name may be a constant pattern.
                if isLiteral then "literal"
                if isVolatile then "volatile"
                if isRequired then "required"
            |]
        Some (box {| Kind = "Field"
                     Name = name
                     Signature = signature
                     Access = fieldAccessStringFromAttributes attrs
                     Flags = flags
                     Obsolete = ilObsolete (sprintf "field `%s`" name) ilFieldDef
                     GenericParameters = ([||]: obj array) |})

/// Project an [`ILPropertyDef`] (as untyped `obj`) to the JSON shape the
/// Rust normaliser reads. Returns `None` for properties invisible to F#
/// code (private; protected-and-internal); the corresponding rows are
/// filtered on the Rust side by `accessible_from_some_fsharp_code`
/// in `normalised_assembly.rs`.
///
/// `methods` is the list of [`ILMethodDef`]s on the enclosing
/// [`ILTypeDef`] — passed in rather than re-fetched per property so the
/// reflection cost stays linear in the property count.
///
/// `numTypeTypars` is the enclosing type's generic arity; threaded into
/// the [`ILType`] renderer so `T` in `Box<T>.Value` projects to `!T0`.
/// Properties themselves cannot be generic (ECMA-335 II.22.34) so we don't
/// thread a method-typar count here.
let private projectIlProperty
    (numTypeTypars: int)
    (typeNullableContext: byte option)
    (methods: obj list)
    (ilPropDef: obj)
    : objnull option
    =
    let name = getProp ilPropDef "Name" :?> string
    // Indexers carry their index-parameter types in `Args : ILTypes`
    // (types only — ECMA-335 keeps the parameter names / out / default on
    // the accessor methods). `Args` is used only to detect the indexer shape
    // and cross-check arity; the rendered types and their nullability come
    // from an accessor parameter instead (phase B3), because the property
    // signature carries neither the outer annotation nor composite inner
    // annotations (it flattens `List<string?>` to `List<string>`). The Rust
    // importer sources the same accessor parameter, so the diff stays
    // symmetric.
    let args =
        getProp ilPropDef "Args" :?> System.Collections.IEnumerable
        |> Seq.cast<obj>
        |> Seq.toList
    let propType = getProp ilPropDef "PropertyType"
    let getMethodOpt = unwrapOption (tryGetProp ilPropDef "GetMethod")
    let setMethodOpt = unwrapOption (tryGetProp ilPropDef "SetMethod")
    let getter =
        getMethodOpt
        |> Option.map (fun mref ->
            let m = lookupAccessor numTypeTypars methods mref
            validateAccessorReturnType name "getter" m
            m)
    let setter =
        setMethodOpt
        |> Option.map (fun mref ->
            let m = lookupAccessor numTypeTypars methods mref
            validateAccessorReturnType name "setter" m
            m)
    let accessorAttrs (m: obj) =
        getProp m "Attributes" :?> System.Reflection.MethodAttributes
    let maskedAccess =
        let mask = System.Reflection.MethodAttributes.MemberAccessMask
        match getter, setter with
        | Some g, Some s -> accessJoin (accessorAttrs g) (accessorAttrs s)
        | Some g, None -> accessorAttrs g &&& mask
        | None, Some s -> accessorAttrs s &&& mask
        | None, None ->
            failwithf "fcs-dump entities: property `%s` has neither getter nor setter" name
    // Mirror `ilFieldAccessibleFromSomeFSharpCode`: Public/Family/FamORAssem
    // pass the filter; everything else is filtered by the Rust normaliser
    // so we drop here to keep the diff symmetric.
    let visible =
        match maskedAccess with
        | System.Reflection.MethodAttributes.Public
        | System.Reflection.MethodAttributes.Family
        | System.Reflection.MethodAttributes.FamORAssem -> true
        | _ -> false
    if not visible then
        None
    else
        let isStatic = isStaticThisConvention (getProp ilPropDef "CallingConv")
        let isRequired = hasIlRequiredMemberAttribute ilPropDef
        // See `projectIlField`: no MiniLib property carries
        // `[CompilerFeatureRequired]`, so the Rust side projects an
        // empty gate set. Fail loud if a future fixture adds one.
        if
            hasIlAttributeByFullName
                "System.Runtime.CompilerServices.CompilerFeatureRequiredAttribute"
                ilPropDef
        then
            failwithf
                "fcs-dump entities: CompilerFeatureRequiredAttribute on property `%s` is not yet \
                 mirrored (no fixture exercises it; see phase 4o)"
                name
        // A `ref`-returning property/indexer has an `ILType.Byref` `PropertyType`;
        // `renderPositionTypeWithByref` keeps `T&` with the referent's suffix
        // after the `&`, matching the Rust model (and the byref-return path).
        let propTypeRendered, propIsVolatile =
            renderPositionTypeWithByref
                numTypeTypars
                (sprintf "property `%s`" name)
                ilPropDef
                propType
                typeNullableContext
        // `volatile` is a field-only marker; the Rust `project_property` refuses
        // one on a property type, so the oracle must not emit the member either.
        if propIsVolatile then
            failwithf
                "fcs-dump entities: `volatile` modifier (`modreq(IsVolatile)`) on property `%s` — unsupported"
                name
        // Ordinary property: just the type. Indexer: bracketed
        // `[T1, T2] -> Ret`, mirroring `render_property_signature` on the
        // Rust side. Each index position's type AND nullability comes from an
        // accessor parameter (phase B3): the getter's parameters are exactly
        // the index dimension; the setter's are the index dimension plus a
        // trailing `value`. Render under the *accessor's* own NullableContext,
        // matching how the Rust importer projects the same accessor parameter.
        let signature =
            if List.isEmpty args then
                propTypeRendered
            else
                let accessorContext (m: obj) : byte option =
                    match
                        readNullableContextAttributeByte
                            (sprintf "property `%s` accessor" name)
                            m
                    with
                    | Some _ as direct -> direct
                    | None -> typeNullableContext
                let ilParamsOf (m: obj) =
                    getProp m "Parameters" :?> System.Collections.IEnumerable
                    |> Seq.cast<obj>
                    |> Seq.toList
                let accessorMethod, indexIlParams =
                    match getter, setter with
                    | Some g, _ -> g, ilParamsOf g
                    | None, Some s ->
                        match List.rev (ilParamsOf s) with
                        | _value :: revIdx -> s, List.rev revIdx
                        | [] ->
                            failwithf
                                "fcs-dump entities: setter for indexer `%s` has no value parameter"
                                name
                    | None, None ->
                        failwithf "fcs-dump entities: indexer `%s` has neither accessor" name
                if List.length indexIlParams <> List.length args then
                    failwithf
                        "fcs-dump entities: indexer `%s` signature carries %d index parameter(s) but its accessor carries %d"
                        name
                        (List.length args)
                        (List.length indexIlParams)
                let ctx = accessorContext accessorMethod
                let renderIndexParam (ilParam: obj) =
                    let ilType = getProp ilParam "Type"
                    // Strip a byref wrapper before the walker so the
                    // annotability gate sees the referent, mirroring
                    // `renderParameter` and the Rust-side byref-strip.
                    let ilInner =
                        let unionType = ilType.GetType()
                        let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
                        let case, fields = FSharpValue.GetUnionFields(ilType, unionType, bindings)
                        if case.Name = "Byref" then nonNullObj fields.[0] else ilType
                    renderIlTypeWithNullness
                        numTypeTypars
                        (sprintf "property `%s` index parameter" name)
                        ilParam
                        ilInner
                        ctx
                let argsRendered =
                    indexIlParams
                    |> List.map renderIndexParam
                    |> String.concat ", "
                sprintf "[%s] -> %s" argsRendered propTypeRendered
        let flags =
            [|
                if isStatic then "static" else "instance"
                if Option.isSome getMethodOpt then "get"
                if Option.isSome setMethodOpt then "set"
                if isRequired then "required"
            |]
        // The getter's *own* accessibility, which `Access` (the join of both
        // accessors) cannot show: `public int P { private get; set; }` is a
        // public property whose read is private. Mirrors
        // `Property::getter_access`, which sema gates a typed read on.
        let getterAccess : objnull =
            match getter with
            | Some g ->
                box (
                    accessStringFromAttributes (
                        accessorAttrs g &&& System.Reflection.MethodAttributes.MemberAccessMask
                    )
                )
            | None -> null
        Some (box {| Kind = "Property"
                     Name = name
                     Signature = signature
                     Access = accessStringFromAttributes maskedAccess
                     GetterAccess = getterAccess
                     Flags = flags
                     Obsolete = ilObsolete (sprintf "property `%s`" name) ilPropDef
                     GenericParameters = ([||]: obj array) |})

/// Project an [`ILEventDef`] (as untyped `obj`) to the JSON shape the Rust
/// normaliser reads. Returns `None` for events invisible to F# code (private;
/// protected-and-internal). Mirrors `projectIlProperty`:
///
///   - Reject `OtherMethods` non-empty — the v1 model has no slot.
///   - Reject `EventType = None` — ECMA-335 II.22.13 permits it but no real
///     compiler emits one and the model carries the delegate type, not
///     `Option<TypeRef>`.
///   - Validate add/remove (and optional fire) accessor return-type
///     signatures the same way the property accessors are validated, so
///     exotic shapes (modreqs, etc.) fail loud rather than slipping through.
///   - Accessibility = least-restrictive of add and remove (fire is
///     observed-only and intentionally excluded — matching the Rust side).
///   - Static-ness = `MethodAttributes.Static` on the add accessor. No
///     top-level event flag exists; ECMA-335 doesn't formally require add
///     and remove to agree, but every real compiler emits a consistent pair.
let private projectIlEvent
    (numTypeTypars: int)
    (typeNullableContext: byte option)
    (methods: obj list)
    (ilEventDef: obj)
    : objnull option
    =
    let name = getProp ilEventDef "Name" :?> string
    let otherMethods =
        getProp ilEventDef "OtherMethods" :?> System.Collections.IEnumerable
        |> Seq.cast<obj>
        |> Seq.toList
    if not (List.isEmpty otherMethods) then
        failwithf
            "fcs-dump entities: event `%s` has %d non-standard accessor(s)"
            name (List.length otherMethods)
    let eventTypeOpt = unwrapOption (tryGetProp ilEventDef "EventType")
    let eventType =
        match eventTypeOpt with
        | Some t -> t
        | None ->
            failwithf
                "fcs-dump entities: event `%s` has no EventType (ECMA-335 II.22.13 permits but model rejects)"
                name
    let addMethod = lookupAccessor numTypeTypars methods (getProp ilEventDef "AddMethod")
    let removeMethod = lookupAccessor numTypeTypars methods (getProp ilEventDef "RemoveMethod")
    let fireMethodOpt =
        unwrapOption (tryGetProp ilEventDef "FireMethod")
        |> Option.map (lookupAccessor numTypeTypars methods)
    validateAccessorReturnType name "add accessor" addMethod
    validateAccessorReturnType name "remove accessor" removeMethod
    fireMethodOpt
    |> Option.iter (validateAccessorReturnType name "fire accessor")
    let accessorAttrs (m: obj) =
        getProp m "Attributes" :?> System.Reflection.MethodAttributes
    let maskedAccess = accessJoin (accessorAttrs addMethod) (accessorAttrs removeMethod)
    let visible =
        match maskedAccess with
        | System.Reflection.MethodAttributes.Public
        | System.Reflection.MethodAttributes.Family
        | System.Reflection.MethodAttributes.FamORAssem -> true
        | _ -> false
    if not visible then
        None
    else
        let isStaticOf (m: obj) =
            (accessorAttrs m) &&& System.Reflection.MethodAttributes.Static
            <> enum<_> 0
        let addStatic = isStaticOf addMethod
        let removeStatic = isStaticOf removeMethod
        if addStatic <> removeStatic then
            failwithf
                "fcs-dump entities: event `%s` has add/remove disagreeing on static-ness"
                name
        let flags =
            [|
                if addStatic then "static" else "instance"
                "add"
                "remove"
                if Option.isSome fireMethodOpt then "fire"
            |]
        let signature =
            renderIlTypeWithNullness
                numTypeTypars
                (sprintf "event `%s`" name)
                ilEventDef
                eventType
                typeNullableContext
        Some (box {| Kind = "Event"
                     Name = name
                     Signature = signature
                     Access = accessStringFromAttributes maskedAccess
                     Flags = flags
                     GenericParameters = ([||]: obj array) |})

/// `true` when the entity carries the named CLR attribute. FCS does
/// not expose typed `IsReadOnly` / `IsByRefLike` properties on
/// `FSharpEntity`, so the only public signal is to walk the raw
/// `Attributes` collection and match by the attribute type's
/// `TryFullName`. Mirrors the `detect_*_attribute` family on the Rust
/// side.
let private hasAttributeByFullName (fullName: string) (e: FSharpEntity) =
    e.Attributes
    |> Seq.exists (fun a -> a.AttributeType.TryFullName = Some fullName)

let private hasIsReadOnlyAttribute (e: FSharpEntity) =
    hasAttributeByFullName "System.Runtime.CompilerServices.IsReadOnlyAttribute" e

let private hasIsByRefLikeAttribute (e: FSharpEntity) =
    hasAttributeByFullName "System.Runtime.CompilerServices.IsByRefLikeAttribute" e

/// Whether `e` carries FSharp.Core's own attribute `name`. A library can declare
/// a class with the same full name, which F# ignores
/// (`EntityHasWellKnownAttribute`, by way of `resolveAttribPath`).
let private entityHasCoreAttribute (name: string) (e: FSharpEntity) : bool =
    let path = "Microsoft.FSharp.Core." + name
    e.Attributes
    |> Seq.exists (fun a ->
        let t = a.AttributeType
        t.AccessPath + "." + t.LogicalName = path && t.Assembly.SimpleName = "FSharp.Core")

/// `true` when the entity carries FSharp.Core's `[<AutoOpen>]`.
/// F#-only marker on a module meaning "consumers don't need an explicit
/// `open <module>`". Mirrors `detect_autoopen_attribute` on the Rust side.
/// FCS exposes a typed `IsFSharpAbbreviation`-style predicate for many
/// F# attributes but not this one, so we walk the raw `Attributes`
/// collection.
let private hasAutoOpenAttribute (e: FSharpEntity) =
    entityHasCoreAttribute "AutoOpenAttribute" e

/// `true` when the entity carries FSharp.Core's
/// `[<RequireQualifiedAccess>]`. Marker attribute on modules / DUs that forces callers to fully qualify
/// member references. Mirrors `detect_require_qualified_access_attribute`
/// on the Rust side. FCS has no typed predicate for this attribute, so
/// we read it from the raw `Attributes` list.
let private hasRequireQualifiedAccessAttribute (e: FSharpEntity) =
    entityHasCoreAttribute "RequireQualifiedAccessAttribute" e

/// F# derived-impl policy cluster — `NoEquality`, `NoComparison`,
/// `StructuralEquality`, `StructuralComparison`. All four live in
/// `Microsoft.FSharp.Core` and are not catalogued in `WellKnownILAttributes`
/// (FCS tracks them on its TypedTree `WellKnownEntityAttributes` enum
/// instead). No typed predicate on `FSharpEntity` surfaces them, so we
/// read the raw `Attributes` list by full name — same shape as the
/// `AutoOpen` / `RequireQualifiedAccess` helpers above, and same shape
/// as `detect_equality_comparison_attributes` on the Rust side.
let private hasNoEqualityAttribute (e: FSharpEntity) =
    hasAttributeByFullName "Microsoft.FSharp.Core.NoEqualityAttribute" e

let private hasNoComparisonAttribute (e: FSharpEntity) =
    hasAttributeByFullName "Microsoft.FSharp.Core.NoComparisonAttribute" e

let private hasStructuralEqualityAttribute (e: FSharpEntity) =
    hasAttributeByFullName "Microsoft.FSharp.Core.StructuralEqualityAttribute" e

let private hasStructuralComparisonAttribute (e: FSharpEntity) =
    hasAttributeByFullName "Microsoft.FSharp.Core.StructuralComparisonAttribute" e

/// `true` when the entity carries
/// `[Microsoft.FSharp.Core.AllowNullLiteralAttribute]` *and the bool
/// ctor arg resolves to `true`*. F#-only marker on classes and
/// interfaces that opts the type out of F#'s default null-prohibition.
/// The two overloads behave like:
///
///   - parameterless (`[<AllowNullLiteral>]`)        → `true`
///   - `AllowNullLiteralAttribute(false)`            → `false`
///     (the deliberate *disable* form — opts out of an inherited `(true)`)
///   - `AllowNullLiteralAttribute(true)`             → `true`
///
/// Mirrors `detect_allow_null_literal_attribute` on the Rust side: both
/// halves emit the same bool so `[<AllowNullLiteral(false)>]` does not
/// surface the `allow_null_literal` token.
let private hasAllowNullLiteralAttribute (e: FSharpEntity) =
    e.Attributes
    |> Seq.tryFind (fun a ->
        a.AttributeType.TryFullName = Some "Microsoft.FSharp.Core.AllowNullLiteralAttribute")
    |> Option.map (fun a ->
        match a.ConstructorArguments |> Seq.toList with
        | [] -> true
        | [ (_, value) ] ->
            match value with
            | :? bool as b -> b
            // Defensive: the attribute's only typed ctor overload is `(bool)`,
            // so anything else means a future FSharp.Core shipped a new
            // overload. Fall back to "present == enabled" rather than crash.
            | _ -> true
        | _ ->
            // Same defensive fallback: a multi-arg overload would be a future
            // shape we haven't seen; treat presence as enabled.
            true)
    |> Option.defaultValue false

/// FCS classifies `SetsRequiredMembersAttribute` as the same
/// well-known marker under either of two namespaces — see
/// `TypedTreeOps.Attributes.fs` in the F# compiler:
///   * `System.Diagnostics.CodeAnalysis.SetsRequiredMembersAttribute`
///     (the canonical net10.0 home; what Roslyn always emits).
///   * `System.Runtime.CompilerServices.SetsRequiredMembersAttribute`
///     (accepted for polyfill / older-runtime scenarios).
/// Match both so the Rust-side mirror's widened check stays in sync.
let private hasSetsRequiredMembersAttribute (m: FSharpMemberOrFunctionOrValue) =
    m.Attributes
    |> Seq.exists (fun a ->
        match a.AttributeType.TryFullName with
        | Some "System.Diagnostics.CodeAnalysis.SetsRequiredMembersAttribute"
        | Some "System.Runtime.CompilerServices.SetsRequiredMembersAttribute" -> true
        | _ -> false)

/// `true` when `attrs` carries the specific Roslyn marker
/// `[CompilerFeatureRequired("RequiredMembers")]`. Other feature names
/// (e.g. `"RefStructs"`) are deliberately not matched: only the
/// `"RequiredMembers"` flavour comes paired with a synthetic Obsolete,
/// so widening the match would suppress legitimate user-authored
/// Obsoletes on unrelated feature-gated APIs.
///
/// Mirrors `has_required_members_feature_gate` in the Rust-side
/// reader. `projectMember` uses this in conjunction with a
/// constructor check to decide whether to drop a paired Obsolete —
/// Roslyn only emits the synthetic shape on non-`[SetsRequiredMembers]`
/// constructors, so both conditions must hold for the suppression to
/// fire. The Rust side enforces the same pair of conditions; this
/// keeps the MiniLib diff oracle balanced.
let private carriesRequiredMembersFeatureGate
    (attrs: System.Collections.Generic.IList<FSharpAttribute>) =
    attrs
    |> Seq.exists (fun a ->
        a.AttributeType.TryFullName = Some "System.Runtime.CompilerServices.CompilerFeatureRequiredAttribute"
        && a.ConstructorArguments.Count = 1
        && (match a.ConstructorArguments.[0] with
            | (_, (:? string as s)) -> s = "RequiredMembers"
            | _ -> false))


/// Render the `[compiler-feature-required: <feature>]` strings the diff
/// harness expects, one per `[CompilerFeatureRequiredAttribute]` on
/// `attrs`. Mirrors `detect_compiler_feature_required_attributes` +
/// `format_compiler_feature_required` on the Rust side.
///
/// `CompilerFeatureRequiredAttribute` is `AllowMultiple = true`, so a
/// carrier can hold several gates (the diff side folds them into a set, so
/// order is irrelevant). Roslyn emits it on `ref struct` types
/// (`"RefStructs"`), on non-`[SetsRequiredMembers]` constructors of
/// required-member types (`"RequiredMembers"`), and a handful of other
/// feature gates.
///
/// Decode rules mirror the Rust refusals exactly — fail loud, never
/// degrade to presence-only, because the feature name *is* the entire
/// payload:
///   - exactly one constructor arg, a non-null string → the feature name;
///   - the only legal named arg is `IsOptional : bool`.
/// The feature string is decoded verbatim however long (the owned reader
/// decodes long CA strings correctly, and FCS decodes them faithfully).
let private formatCompilerFeatureRequiredList
    (attrs: System.Collections.Generic.IList<FSharpAttribute>)
    : string list
    =
    let compilerFeatureRequiredFullName =
        "System.Runtime.CompilerServices.CompilerFeatureRequiredAttribute"
    attrs
    |> Seq.filter (fun a -> a.AttributeType.TryFullName = Some compilerFeatureRequiredFullName)
    |> Seq.map (fun a ->
        let feature =
            match a.ConstructorArguments |> Seq.toList with
            | [ (_, (:? string as s)) ] -> s
            | [ (_, null) ] ->
                failwithf "fcs-dump entities: CompilerFeatureRequiredAttribute has null ctor arg"
            | other ->
                failwithf
                    "fcs-dump entities: CompilerFeatureRequiredAttribute has %d ctor args; \
                     expected 1"
                    other.Length
        let mutable isOptional = false
        for (_ty, name, _isField, value) in a.NamedArguments do
            match name, value with
            | "IsOptional", (:? bool as b) -> isOptional <- b
            | _ ->
                failwithf
                    "fcs-dump entities: CompilerFeatureRequiredAttribute has unexpected named \
                     arg `%s`"
                    name
        if isOptional then
            sprintf "[compiler-feature-required: %s (optional)]" feature
        else
            sprintf "[compiler-feature-required: %s]" feature)
    |> Seq.toList

/// Render the `[obsolete ...]` string the diff harness expects when `attrs`
/// contains a `System.ObsoleteAttribute`, otherwise `None`. Mirrors
/// `format_obsolete` in the Rust-side `test_support` and the decoding rules of
/// `Ecma335Assembly::detect_obsolete`: ctor `()`/`(string)`/`(string, bool)`;
/// `Message`/`IsError` named args overlay (last-write-wins); `DiagnosticId`/
/// `UrlFormat` ignored. Long strings are decoded verbatim — `Ecma335Assembly`'s
/// reader decodes long CA strings correctly, and FCS decodes them faithfully.
let private tryFormatObsolete (attrs: System.Collections.Generic.IList<FSharpAttribute>) : string option =
    attrs
    |> Seq.tryFind (fun a -> a.AttributeType.TryFullName = Some "System.ObsoleteAttribute")
    |> Option.map (fun a ->
        let mutable message : string option = None
        let mutable isError = false
        // The `(string)` and `(string, bool)` overloads accept a
        // null literal — `[Obsolete(null, true)]` is legal C# — and
        // FCS surfaces that as a literal `null` payload. Treat it the
        // same as an absent message; the Rust side does the equivalent
        // via `Option<Cow<str>>`.
        let typeNameOf (o: objnull) : string =
            match o with
            | null -> "<null>"
            | x ->
                match x.GetType().FullName with
                | null -> x.GetType().Name
                | n -> n
        let readMessageArg (v: objnull) =
            match v with
            | :? string as s -> message <- Some s
            | null -> message <- None
            | other ->
                failwithf
                    "fcs-dump entities: ObsoleteAttribute message arg has \
                     unexpected runtime type %s" (typeNameOf other)
        let readIsErrorArg (v: objnull) =
            match v with
            | :? bool as b -> isError <- b
            | other ->
                failwithf
                    "fcs-dump entities: ObsoleteAttribute IsError arg has \
                     unexpected runtime type %s" (typeNameOf other)
        let ctorArgs = a.ConstructorArguments
        match ctorArgs.Count with
        | 0 -> ()
        | 1 -> readMessageArg (snd ctorArgs.[0])
        | 2 ->
            readMessageArg (snd ctorArgs.[0])
            readIsErrorArg (snd ctorArgs.[1])
        | n ->
            failwithf
                "fcs-dump entities: ObsoleteAttribute has %d ctor args; \
                 expected 0/1/2" n
        for (_ty, name, _isField, value) in a.NamedArguments do
            match name with
            | "Message" -> readMessageArg value
            | "IsError" -> readIsErrorArg value
            | _ -> ()
        // `Ecma335Assembly`'s reader decodes long CA strings correctly, so
        // the message is emitted verbatim however long it is — FCS likewise
        // decodes it faithfully.
        renderObsolete isError message)

/// [`tryFormatObsolete`] as a JSON cell.
let private obsoleteCell (attrs: System.Collections.Generic.IList<FSharpAttribute>) : objnull =
    match tryFormatObsolete attrs with
    | Some s -> box s
    | None -> null

/// Render the `[experimental ...]` string the diff harness expects
/// when `attrs` contains a `System.Diagnostics.CodeAnalysis.ExperimentalAttribute`,
/// otherwise `None`.
///
/// Mirrors `format_experimental` in the Rust-side `test_support`
/// module byte-for-byte. Decoding rules match the Rust-side
/// `detect_experimental_attribute`:
///
/// - constructor args: `(string diagnosticId)` (the single overload)
/// - named args: `UrlFormat` and `Message` (both strings); also
///   `DiagnosticId` as a named arg overrides the positional one
///   (last-write-wins — matches the Rust-side decoder)
///
/// Long strings are decoded verbatim, as in [`tryFormatObsolete`].
let private tryFormatExperimental (attrs: System.Collections.Generic.IList<FSharpAttribute>) : string option =
    attrs
    |> Seq.tryFind (fun a ->
        a.AttributeType.TryFullName = Some
            "System.Diagnostics.CodeAnalysis.ExperimentalAttribute")
    |> Option.map (fun a ->
        let typeNameOf (o: objnull) : string =
            match o with
            | null -> "<null>"
            | x ->
                match x.GetType().FullName with
                | null -> x.GetType().Name
                | n -> n
        let readString fieldName (v: objnull) : string option =
            match v with
            | :? string as s -> Some s
            | null -> None
            | other ->
                failwithf
                    "fcs-dump entities: ExperimentalAttribute %s arg has \
                     unexpected runtime type %s" fieldName (typeNameOf other)
        let ctorArgs = a.ConstructorArguments
        let mutable diagnosticId : string option =
            match ctorArgs.Count with
            | 1 -> readString "DiagnosticId" (snd ctorArgs.[0])
            | n ->
                failwithf
                    "fcs-dump entities: ExperimentalAttribute has %d ctor args; \
                     expected 1" n
        let mutable urlFormat : string option = None
        let mutable message : string option = None
        for (_ty, name, _isField, value) in a.NamedArguments do
            match name with
            | "DiagnosticId" -> diagnosticId <- readString "DiagnosticId" value
            | "UrlFormat" -> urlFormat <- readString "UrlFormat" value
            | "Message" -> message <- readString "Message" value
            | _ -> ()
        // Long strings are decoded verbatim (no SerString degradation) — see
        // `tryFormatObsolete`.
        let parts = System.Collections.Generic.List<string>()
        match diagnosticId with
        | Some id -> parts.Add(sprintf "id=%s" id)
        | None -> ()
        match urlFormat with
        | Some u -> parts.Add(sprintf "url=%s" u)
        | None -> ()
        match message with
        | Some m -> parts.Add(sprintf "message=%s" m)
        | None -> ()
        if parts.Count = 0 then "[experimental]"
        else sprintf "[experimental %s]" (System.String.Join(", ", parts)))

/// Render the `[default-member: ...]` string the diff harness expects
/// when `attrs` contains a `System.Reflection.DefaultMemberAttribute`,
/// otherwise `None`.
///
/// Mirrors `format_default_member` in the Rust-side `test_support`
/// module, and the refuse-loud policy of `Ecma335Assembly::
/// detect_default_member`. Concretely:
///
/// - Named args present → `failwithf`. Roslyn never emits them.
/// - The member name is decoded verbatim (long strings are fine — the reader
///   decodes long CA strings correctly, and FCS decodes them faithfully).
/// - Anything other than a single positional `string` ctor arg →
///   `failwithf`.
let private tryFormatDefaultMember (attrs: System.Collections.Generic.IList<FSharpAttribute>) : string option =
    attrs
    |> Seq.tryFind (fun a ->
        a.AttributeType.TryFullName = Some "System.Reflection.DefaultMemberAttribute")
    |> Option.map (fun a ->
        let typeNameOf (o: objnull) : string =
            match o with
            | null -> "<null>"
            | x ->
                match x.GetType().FullName with
                | null -> x.GetType().Name
                | n -> n
        let ctorArgs = a.ConstructorArguments
        let memberName =
            match ctorArgs.Count with
            | 1 ->
                match snd ctorArgs.[0] with
                | :? string as s -> s
                | null ->
                    failwithf
                        "fcs-dump entities: DefaultMemberAttribute has null ctor arg"
                | other ->
                    failwithf
                        "fcs-dump entities: DefaultMemberAttribute ctor arg has \
                         unexpected runtime type %s" (typeNameOf other)
            | n ->
                failwithf
                    "fcs-dump entities: DefaultMemberAttribute has %d ctor args; \
                     expected 1" n
        if a.NamedArguments.Count > 0 then
            failwithf
                "fcs-dump entities: DefaultMemberAttribute has %d named args; \
                 expected 0" a.NamedArguments.Count
        sprintf "[default-member: %s]" memberName)

/// Discriminate the entity kind into the same string set the Rust
/// projection emits. Order matters: F#-specific kinds (Module, Union,
/// Record, Abbreviation, Exception) take priority over the underlying
/// IL kind so an F# DU doesn't fall through to "Class".
///
/// Struct flavour markers (`readonly` / `ref` / `struct`) are prepended
/// to the base kind so the differential test sees them as part of the
/// same string. Order matches C# 11 surface syntax (`readonly ref
/// struct`). The `struct` marker only fires when the entity is a CLR
/// value type AND the base kind hides that — i.e. `[<Struct>] type R = {
/// ... }` projects as `Record` from the F# kind, but we want the diff
/// to see `struct Record`. Enums are already named `Enum` and the
/// base-kind `Struct` already names itself, so we suppress the
/// redundant prefix on those. Mirrors the [`Entity::is_struct`] flag
/// and its renderer on the Rust side.
let private entityKindString (e: FSharpEntity) =
    let baseKind =
        // `[<Measure>] type m` exposes as a class shape with
        // `IsMeasure = true`; the `IsMeasure` check must precede
        // `IsClass`, otherwise the kind round-trips as "Class".
        // The Rust merge upgrades the ECMA-derived `Class` to
        // `Measure` based on the pickle's `typar_kind`, so the
        // string here must match.
        if e.IsMeasure then "Measure"
        elif e.IsFSharpModule then "Module"
        elif e.IsFSharpUnion then "Union"
        elif e.IsFSharpRecord then "Record"
        elif e.IsFSharpAbbreviation then "Abbreviation"
        elif e.IsFSharpExceptionDeclaration then "Exception"
        elif e.IsInterface then "Interface"
        elif e.IsDelegate then "Delegate"
        elif e.IsEnum then "Enum"
        elif e.IsValueType then "Struct"
        elif e.IsClass then "Class"
        else
            failwithf "fcs-dump entities: unhandled FSharpEntity kind for %s" e.FullName
    let isStructPrefix =
        e.IsValueType && baseKind <> "Struct" && baseKind <> "Enum"
    let prefix =
        let parts = ResizeArray<string>()
        if hasIsReadOnlyAttribute e then parts.Add "readonly"
        if hasIsByRefLikeAttribute e then parts.Add "ref"
        if isStructPrefix then parts.Add "struct"
        if hasAutoOpenAttribute e then parts.Add "auto_open"
        if hasRequireQualifiedAccessAttribute e then parts.Add "require_qualified_access"
        if hasNoEqualityAttribute e then parts.Add "no_equality"
        if hasNoComparisonAttribute e then parts.Add "no_comparison"
        if hasStructuralEqualityAttribute e then parts.Add "structural_equality"
        if hasStructuralComparisonAttribute e then parts.Add "structural_comparison"
        if hasAllowNullLiteralAttribute e then parts.Add "allow_null_literal"
        if parts.Count = 0 then ""
        else (String.concat " " parts) + " "
    prefix + baseKind

/// FQN as the Rust normaliser computes it: `Namespace.DisplayNameCore` (or
/// just `DisplayNameCore` if the entity has no enclosing namespace, which is
/// the case for nested types — those are emitted inside their parent's
/// `NestedTypes`, where the diff harness doesn't look at the inner FQN).
/// The core name is the name itself, which the Rust side reads; `DisplayName`
/// wraps one that is not an identifier (`<>f__AnonymousType…`) in double
/// backticks.
let private entityFqn (e: FSharpEntity) =
    match e.Namespace with
    | Some ns when ns <> "" -> sprintf "%s.%s" ns e.DisplayNameCore
    | _ -> e.DisplayNameCore

/// FCS exposes property accessors, event add/remove handlers, and the
/// property/event symbol itself through `MembersFunctionsAndValues`.
/// Phase 3b adds fields (via `FSharpFields`) but not properties or events
/// — properties land in 3c — so filter the synthesised accessors out
/// here. The Rust side likewise skips property/event projection so
/// the diff agrees.
///
/// Phase 4g admits F# module-level `let` bindings (`let x = 42`,
/// `let foo x = …`) on Module entities. FCS surfaces these as
/// `IsModuleValueOrMember = true && IsMember = false`; the wider
/// gate uses `IsModuleValueOrMember` so it covers both module
/// values/functions AND `member` declarations on F# types.
/// Detect C# extension methods by their `[ExtensionAttribute]` marker.
///
/// `FSharpMemberOrFunctionOrValue.IsExtensionMember` is *not* a reliable
/// signal for C#-style extension methods — FCS reports it as `false`
/// for imported C# extensions, leaving the `[Extension]` attribute as
/// the authoritative discriminator (see `infos.fs` in the F# compiler,
/// which itself reads the attribute to recognise these).
let private isCSharpExtensionMethod (m: FSharpMemberOrFunctionOrValue) =
    m.Attributes
    |> Seq.exists (fun a ->
        a.AttributeType.TryFullName = Some "System.Runtime.CompilerServices.ExtensionAttribute")

let private isProjectableMethod (m: FSharpMemberOrFunctionOrValue) =
    m.IsModuleValueOrMember
    && not m.IsProperty
    && not m.IsPropertyGetterMethod
    && not m.IsPropertySetterMethod
    && not m.IsEvent
    && not m.IsEventAddMethod
    && not m.IsEventRemoveMethod
    // *Generic* F#-native extension member — a generic method extending a
    // builder, or a generic *target* type whose typars are lifted onto the
    // augmenting method. The receiver rendering cannot thread a generic
    // target's typars through, so the whole shape is elided; the Rust-side
    // mirror (`is_unmirrorable_generic_module_method` in `test_support.rs`)
    // drops exactly `Module ∧ extension-flagged ∧ generic` — the flag is
    // pickle-authoritative there since the member-list cutover. (Plain
    // generic module `let`s are NOT dropped on either side any more:
    // `projectMember` renders their generic parameters from the FCS
    // public surface.)
    && not (m.IsExtensionMember && m.GenericParameters.Count > 0)
    // A non-IL generic binding whose typar carries an **IL-visible**
    // constraint (`array2D`'s flexible `#seq` parameter compiles to a
    // coercion constraint row) — the FCS-surface rendering in
    // `projectMember` is name-only and cannot mirror the Rust side's
    // IL-derived constraint tokens, so elide the member rather than abort
    // the dump (previously `entities` crashed on the shipped FSharp.Core
    // here). Mirrored by the same predicate in
    // `is_unmirrorable_generic_module_method`; the IL-*erased* constraint
    // kinds (SRTP member constraints, comparison/equality) stay
    // projectable.
    && not (
        (tryGetIlMethodDef m).IsNone
        && m.GenericParameters
           |> Seq.exists (fun gp ->
               gp.Constraints
               |> Seq.exists (fun c ->
                   c.IsCoercesToConstraint
                   || c.IsNonNullableValueTypeConstraint
                   || c.IsReferenceTypeConstraint
                   || c.IsRequiresDefaultConstructorConstraint
                   || c.IsUnmanagedConstraint
                   || c.IsEnumConstraint
                   || c.IsDelegateConstraint)))
    // Module-level `[<Literal>] let X = …` constants compile to a static
    // literal field on the module class (no property, no method body).
    // FCS still surfaces them through `MembersFunctionsAndValues` as
    // zero-arg methods, but the Rust-side projector sees the field, so
    // `projectEntity` projects them as fields (`moduleLiterals`) instead.
    && m.LiteralValue.IsNone

/// Render an [`FSharpParameter`] to the same string form `render_parameter`
/// uses in `crates/assembly/src/test_support.rs`:
///
/// - `out T`     for an `out` parameter (CLR byref + Param.is_out)
/// - `byref T`   for a plain byref parameter (no is_out)
/// - `T`         otherwise
///
/// FCS surfaces `out`/`byref` parameters with a `byref<T>` parameter type,
/// so we unwrap the byref before rendering the element — otherwise the
/// output would read `out T&` rather than `out T`.
let private renderParameter
    (numTypeTypars: int)
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (paramReturnContext: byte option)
    (ilParam: obj option)
    (p: FSharpParameter) =
    let pType = p.Type
    // A byref-*like* zero-arg intrinsic (`TypedReference` / `ArgIterator` /
    // `RuntimeArgumentHandle`) reports `IsByRef` but is passed by value, not by
    // reference — so it takes no `byref`/`out` prefix and its referent is
    // itself (`isRealByref` returns false; see its comment).
    let isByRef = isRealByref pType
    let inner =
        if isByRef then pType.GenericArguments.[0]
        else pType
    let paramLabel =
        match p.Name with
        | Some n -> sprintf "parameter `%s`" n
        | None -> "parameter <unnamed>"
    // Phase 4m.3: for IL-imported methods, the FCS public surface drops
    // `NullableAttribute` from `FSharpParameter.Attributes` and reports
    // per-position nullness on `FSharpType` as Oblivious — there is no
    // route from the FCS view back to the byte[] composite encoding for
    // method parameters. Read directly off the raw `ILParameter` instead
    // (carrier for the attribute, source of the IL `Type` to walk) so the
    // diff agrees with the Rust-side `walk_method_type`. F#-native methods
    // (no `ilMethodDef`) keep the FCS-side path — they don't carry the
    // composite encoding in practice and the existing scalar ladder
    // suffices.
    let typeWithSuffix =
        match ilParam with
        | Some il ->
            let ilType = getProp il "Type"
            // The IL parameter `Type` for `out`/`ref`/`byref` is
            // `ILType.Byref`. Mirror the Rust-side byref-strip before the
            // walker so the annotability gate sees the referent, not the
            // wrapper. The `byref`/`out` keyword prefix is still chosen
            // from the FCS-side `IsOutArg`/`isByRef` discovered above.
            let ilInner =
                // Peel any custom modifiers first (`in`/`ref readonly` carries
                // `modreq(InAttribute)` over the byref): the `readonly` bit rides
                // the `inref` prefix below, and the walker must see the referent.
                let _, isVolatile, unmodified = peelIlModifiers paramLabel ilType
                if isVolatile then
                    failwithf
                        "fcs-dump entities: `volatile` modifier (`modreq(IsVolatile)`) on %s — unsupported"
                        paramLabel
                let unionType = unmodified.GetType()
                let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
                let case, fields = FSharpValue.GetUnionFields(unmodified, unionType, bindings)
                if case.Name = "Byref" then nonNullObj fields.[0] else unmodified
            renderIlTypeWithNullness
                numTypeTypars
                paramLabel
                il
                ilInner
                paramReturnContext
        | None ->
            let rendered = renderTypeInScopeWithInnerNullness typeTypars methodTypars inner
            let nullable =
                resolveFcsPositionNullability paramLabel p.Attributes inner paramReturnContext
            sprintf "%s%s" rendered (nullabilitySuffix nullable)
    // A read-only byref — C# `in` / `ref readonly`, F# `inref<'T>` — is a
    // `modreq(System.Runtime.InteropServices.InAttribute)` over the byref. Read
    // it off the raw IL parameter type where we have one (the C#-fixture path);
    // for an F#-native member FCS's own `IsInArg` carries the same bit.
    let isReadonlyRef =
        isByRef
        && match ilParam with
           | Some il ->
               let modifierReadonly, _, _ = peelIlModifiers paramLabel (getProp il "Type")
               modifierReadonly || hasReadonlyRefAttribute il
           | None -> p.IsInArg
    let withPrefix =
        if p.IsOutArg then sprintf "out %s" typeWithSuffix
        elif isByRef && isReadonlyRef then sprintf "inref %s" typeWithSuffix
        elif isByRef then sprintf "byref %s" typeWithSuffix
        // C# `params T[]` (and F# `[<ParamArray>] T[]`) compile to a
        // value parameter carrying `[System.ParamArrayAttribute]`; the
        // IL type is unchanged. The Rust side reads the attribute
        // and surfaces `is_param_array`; FCS exposes the same bit via
        // `IsParamArrayArg`. Render `params T[]` so the diff agrees.
        // `params` is mutually exclusive with `out`/`byref` (the
        // attribute only sits on the trailing value parameter), so
        // these branches don't overlap.
        elif p.IsParamArrayArg then sprintf "params %s" typeWithSuffix
        else typeWithSuffix
    // The shared normaliser renders a parameter with `Param.has_default`
    // set as `T = ?`. The Rust side reads the parameter's default row;
    // FCS surfaces the equivalent through `IsOptionalArg`. Without this,
    // any API with a default argument would silently mis-render.
    if p.IsOptionalArg then sprintf "%s = ?" withPrefix else withPrefix

/// Render a return type. FCS surfaces a CLR `void` return as the F# `unit`
/// abbreviation (`Microsoft.FSharp.Core.Unit`) because F#'s type system has
/// no `void` — every function returns something. The Rust side reads
/// the raw IL and emits `System.Void`; collapse FCS's representation to
/// match so the diff agrees. Only applies in the return position: `unit`
/// can't appear as a parameter in IL (an `f : unit -> int` compiles down
/// to a parameterless method).
let private renderReturnType
    (numTypeTypars: int)
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (paramReturnContext: byte option)
    (ilReturn: obj option)
    (returnParam: FSharpParameter) =
    let t = returnParam.Type
    let resolved = if t.IsAbbreviation then t.AbbreviatedType else t
    let isUnit =
        resolved.HasTypeDefinition
        && (match resolved.TypeDefinition.TryFullName with
            | Some "Microsoft.FSharp.Core.Unit" -> true
            | _ -> false)
    if isUnit then
        "System.Void"
    else
        // Phase 4m.3 IL-side path: see the matching comment in
        // `renderParameter`. The Rust-side `project_return_type` reads
        // attributes off the return `ParameterMetadata` and walks the IL
        // return type — mirror by reading off `ILReturn.CustomAttrs` and
        // `Type`. F#-native methods (no `ilReturn`) fall back to FCS.
        match ilReturn with
        | Some il ->
            let ilType = getProp il "Type"
            // The IL return `Type` for a `ref T` return is `ILType.Byref`.
            // Strip the wrapper before walking so the position-level
            // attribute targets the referent (matches the Rust-side
            // `project_return_type` byref-strip); then reattach `&`
            // between the rendered body and the outer position suffix.
            //
            // The Rust side renders byref returns as `T&{suffix}`:
            // `render_type(ByRef(t))` produces `"{T}&"`, then
            // `render_signature` appends the position-level
            // `return_nullability` suffix at the end. Using
            // [`renderIlTypeWithNullnessSplit`] gives us the body and
            // outer suffix separately so we can compose
            // `body + "&" + suffix` to match. Without this, any
            // ref-returning API would diverge in the diff oracle.
            // A `ref readonly` return is `modreq(InAttribute)` over the byref;
            // peel it and render `readonly T&`, matching `render_type` on the
            // Rust side. (`volatile` has no meaning on a return — `peelIlModifiers`
            // hands it back and it is refused.)
            let modifierReadonly, retIsVolatile, ilUnmodified = peelIlModifiers "return type" ilType
            let readonlyRef = modifierReadonly || hasReadonlyRefAttribute il
            if retIsVolatile then
                failwith
                    "fcs-dump entities: `volatile` modifier (`modreq(IsVolatile)`) on a return type — unsupported"
            let isByref, ilInner =
                let unionType = ilUnmodified.GetType()
                let bindings = BindingFlags.Public ||| BindingFlags.NonPublic
                let case, fields = FSharpValue.GetUnionFields(ilUnmodified, unionType, bindings)
                if case.Name = "Byref" then true, nonNullObj fields.[0] else false, ilUnmodified
            if readonlyRef && not isByref then
                failwith
                    "fcs-dump entities: read-only-ref modifier (`modreq(InAttribute)`) not over a byref return"
            if isByref then
                let body, suffix =
                    renderIlTypeWithNullnessSplit
                        numTypeTypars
                        "return type"
                        il
                        ilInner
                        paramReturnContext
                let prefix = if readonlyRef then "readonly " else ""
                sprintf "%s%s&%s" prefix body suffix
            else
                renderIlTypeWithNullness
                    numTypeTypars
                    "return type"
                    il
                    ilInner
                    paramReturnContext
        | None ->
            // Only a real `byref<T>` return unwraps to its referent for the
            // nullability walk; a zero-arg byref-like intrinsic annotates
            // nothing and stays the whole type (see `isRealByref`).
            let annotable =
                if isRealByref t then t.GenericArguments.[0]
                else t
            let nullable =
                resolveFcsPositionNullability
                    "return type"
                    returnParam.Attributes
                    annotable
                    paramReturnContext
            sprintf
                "%s%s"
                (renderTypeInScopeWithInnerNullness typeTypars methodTypars t)
                (nullabilitySuffix nullable)

/// Return `true` if `t` is the F# `unit` type (`Microsoft.FSharp.Core.unit`,
/// the alias for the `Unit` class). Used to strip the synthetic `unit`
/// parameter FCS reports for nullary F#-native extension members.
let private isUnitType (t: FSharpType) =
    let resolved = if t.IsAbbreviation then t.AbbreviatedType else t
    resolved.HasTypeDefinition
    && (match resolved.TypeDefinition.TryFullName with
        | Some "Microsoft.FSharp.Core.Unit" -> true
        | _ -> false)

/// Render the receiver type of an F#-native instance extension member so
/// that it agrees with the Rust-side rendering of the first IL
/// parameter (the `this`-shaped receiver the F# compiler re-prepends to
/// the compiled MethodDef signature). For the cross-assembly extension
/// pattern used in the `MiniLibFsExt` fixture this is just the augmented
/// type's `entityFqn`. F#-native extensions on generic target types are
/// filtered out upstream in `isProjectableMethod` — the augmented type's
/// typars would need to thread through the receiver rendering, and the
/// Rust-side mirror drops the same shape. The assertions below
/// turn that contract into loud diagnostics if a future change to the
/// filter accidentally lets a generic-receiver member through.
let private renderExtensionReceiver (m: FSharpMemberOrFunctionOrValue) =
    let apparent =
        match m.ApparentEnclosingEntity with
        | Some e -> e
        | None ->
            failwithf
                "fcs-dump entities: F#-native extension member `%s` has no ApparentEnclosingEntity"
                m.LogicalName
    if apparent.GenericParameters.Count > 0 then
        failwithf
            "fcs-dump entities: F#-native extension on generic type `%s` reached \
             renderExtensionReceiver (member `%s`) — `isProjectableMethod` should \
             have dropped this; the receiver renderer cannot thread the augmented \
             type's typars."
            apparent.DisplayName
            m.LogicalName
    entityFqn apparent

/// Render a method's signature as `(p1, p2, ...) -> ret`. For CLR-imported
/// methods FCS always exposes a single parameter group, but F#-curried
/// functions can have multiple — flatten them since the diff contract is
/// the IL parameter list, not the F# currying shape.
///
/// Two FCS-vs-IL adjustments are needed to make the projected signature
/// match the raw MethodDef the Rust side reads:
///
/// 1. Synthetic `unit` parameter on nullary functions. FCS reports a
///    single `unit` parameter (`CurriedParameterGroups = [|[|unit|]|]`)
///    for two source shapes whose compiled IL has zero parameters:
///
///      a. F#-native extension members declared with explicit `()`,
///         e.g. `type T with member this.M() = …`.
///      b. Module-level `let` functions declared with explicit `()`,
///         e.g. `let ping () = 1` in a module. FCS surfaces these as
///         `IsModuleValueOrMember = true && IsMember = false`.
///
///    Critically, F# does NOT erase a *user-named* unit parameter —
///    `let f (u: unit) = …` and `member this.M(u: unit) = …` both
///    compile to a real `Microsoft.FSharp.Core.Unit` IL parameter, and
///    FCS faithfully surfaces it. The two shapes are distinguished by
///    `FSharpParameter.Name`: `None` for the synthetic `()`, `Some "u"`
///    for the user-named binding. Strip only when the name is absent.
///
///    KNOWN LIMITATION (deferred phase): F# *wildcard* unit parameters
///    — `let f (_: unit) = …` — also compile to a real Unit IL parameter
///    (named `_arg1` by the compiler), but FCS reports them with
///    `Name = None`, identical to the synthetic `()` shape. The strip
///    below would erroneously drop them, causing fcs-dump to emit
///    `() -> …` while the Rust side faithfully reads
///    `(Microsoft.FSharp.Core.Unit) -> …` and the diff diverges. No
///    fixture currently exercises this shape; a future phase needs to
///    bridge from the Rust side (e.g. detect IL parameter name
///    `_arg<N>` of type Unit on a method in an F# module entity and
///    drop it there too) since FCS itself does not surface a reliable
///    discriminator at the symbol level.
///
///    Regular F# instance members on a freshly-defined type
///    (`member this.M() = …`) report `CurriedParameterGroups = [|[||]|]`
///    (empty group) instead, so the strip below doesn't fire for them.
///
/// 2. Instance extension members strip the compiled `this` receiver
///    from `CurriedParameterGroups` (the F# surface presents the
///    member as an instance method, but the IL signature has the
///    receiver as the first parameter). Re-prepend it via
///    `renderExtensionReceiver` so the diff agrees.
let private renderMethodSignature
    (numTypeTypars: int)
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (methodNullableContext: byte option)
    (ilMethodDef: obj option)
    (m: FSharpMemberOrFunctionOrValue) =
    let methodTypars : System.Collections.Generic.IList<FSharpGenericParameter> =
        m.GenericParameters
    let parameters =
        m.CurriedParameterGroups
        |> Seq.collect id
        |> Seq.toArray
    // Strip the synthetic `unit` parameter FCS surfaces for nullary
    // F#-native extension members and nullary module-level `let`
    // functions (see (1) in the doc comment above). The `Name.IsNone`
    // check discriminates the synthetic `()` shape from a user-written
    // `(u: unit)` parameter — F# does NOT erase the latter; it emits a
    // real Unit IL parameter, which the Rust side projects. Both
    // kinds of source can carry either shape, so the kind gate AND the
    // anonymity check are both load-bearing.
    let parameters =
        if (m.IsExtensionMember || (m.IsModuleValueOrMember && not m.IsMember))
           && parameters.Length = 1
           && isUnitType parameters.[0].Type
           && parameters.[0].Name.IsNone then
            [||]
        else
            parameters
    // Phase 4m.3: fetch IL parameters / return so we can read
    // NullableAttribute off the raw IL carrier (FCS strips it from
    // `FSharpParameter.Attributes`). The IL parameter list is 1:1 with
    // FCS's `CurriedParameterGroups` except for F#-native instance
    // extension members, whose compiled IL has the receiver as
    // `Parameters[0]` while FCS strips it from the surface — slice it
    // off here so the indices align.
    let ilParameters : obj option [] =
        match ilMethodDef with
        | None -> Array.replicate parameters.Length None
        | Some d ->
            let allIlParams =
                getProp d "Parameters" :?> System.Collections.IEnumerable
                |> Seq.cast<obj>
                |> Seq.toArray
            let aligned =
                if m.IsExtensionMember && m.IsInstanceMember && allIlParams.Length = parameters.Length + 1 then
                    Array.sub allIlParams 1 parameters.Length
                else
                    allIlParams
            if aligned.Length <> parameters.Length then
                failwithf
                    "fcs-dump entities: IL parameter count %d does not match FCS parameter count %d for method `%s`"
                    aligned.Length
                    parameters.Length
                    m.LogicalName
            aligned |> Array.map Some
    let ilReturn : obj option =
        match ilMethodDef with
        | None -> None
        | Some d -> Some (getProp d "Return")
    let renderedParams =
        Array.map2
            (fun ilParam fcsParam ->
                renderParameter numTypeTypars typeTypars methodTypars methodNullableContext ilParam fcsParam)
            ilParameters
            parameters
    // Re-prepend the receiver for instance-style F#-native extension
    // members (see (2) in the doc comment above). Static extension
    // members (`type T with static member …`) skip this branch —
    // their compiled signature has no receiver to re-prepend.
    let paramStrs =
        if m.IsExtensionMember && m.IsInstanceMember then
            Array.append [| renderExtensionReceiver m |] renderedParams
        else
            renderedParams
    let paramStr = paramStrs |> String.concat ", "
    // Constructors return `void` in IL — `.ctor` MethodDef signatures
    // always carry a `void` return type per ECMA-335 §I.8.9.6.6. FCS
    // surfaces the *constructed* type (`() -> Foo`) on its symbol view
    // because that's how F#'s expression-level type system sees `new Foo()`,
    // but the diff oracle compares the IL surface. Collapse to `System.Void`
    // so the projection matches the Rust-side reading of the raw
    // MethodDef. This mirrors the unit-as-void collapse for normal methods
    // in `renderReturnType`: both halves should report the IL truth, not
    // the FCS surface artifact.
    let returnStr =
        if m.IsConstructor then "System.Void"
        else
            renderReturnType
                numTypeTypars
                typeTypars
                methodTypars
                methodNullableContext
                ilReturn
                m.ReturnParameter
    sprintf "(%s) -> %s" paramStr returnStr

/// Whether a non-constructor member is projected `instance`, which is FCS's
/// semantic `IsInstanceMember` for an intrinsic member and the compiled shape
/// (`IsInstanceMemberInCompiledCode`) for an F# extension member.
///
/// The two views differ exactly where fsc compiles a member under a staticness
/// other than the one F# declares. An extension member compiles to a static of
/// its module taking the receiver, and the Rust side keeps that IL shape (with
/// the receiver re-prepended in the rendered signature, below). An intrinsic
/// instance member of a null-as-true union, or one carrying
/// `[<CompilationRepresentation(Static)>]`, also compiles to a static taking
/// the receiver; the Rust side reshapes it into the instance member F#
/// declares, and FCS's `CurriedParameterGroups` already omit its receiver.
let private projectedAsInstance (m: FSharpMemberOrFunctionOrValue) =
    if m.IsExtensionMember then m.IsInstanceMemberInCompiledCode
    else m.IsInstanceMember

/// Project the flag set the Rust-side `normalise_method` emits:
/// - `instance` / `static`
/// - `virtual` if the method participates in dispatch (declares a slot OR
///   overrides one); the Rust side reads ECMA-335's `virtual` bit
///   directly, which is set in both cases, so OR matches it.
/// - `abstract` if the IL method def's `IsAbstract` bit is set (interface
///   members and abstract-class members). Read off the raw `ILMethodDef`
///   to match the Rust-side `method.abstract_member`.
/// - `constructor` if `IsConstructor`
let private memberFlags (ilMethodDef: obj option) (m: FSharpMemberOrFunctionOrValue) =
    // Two adjustments to FCS's view of "instance":
    //
    // 1. Non-constructors: see `projectedAsInstance`.
    //
    // 2. Constructors: FCS reports both `.ctor` and `.cctor` as not-instance
    //    (you don't "call a constructor on an instance" semantically), but
    //    in IL `.ctor` carries the `instance` calling-convention flag (it
    //    takes a `this` pointer) and `.cctor` does not. Override the
    //    compiled-code answer for those.
    let isInstance =
        if m.IsConstructor then m.LogicalName <> ".cctor"
        else projectedAsInstance m
    let isAbstract =
        match ilMethodDef with
        | Some d -> getProp d "IsAbstract" :?> bool
        | None ->
            // F#-defined members have no raw ILMethodDef to read the bit
            // from (FCS reads its own assemblies through the pickled
            // signature, not IL). An interface member always compiles
            // with the IL `abstract` bit set, so recover it structurally.
            // (Abstract members on F# `[<AbstractClass>]` types would
            // need the same treatment via `not m.HasImplementation`; no
            // fixture exercises them yet, and the generative harness
            // doesn't emit them.)
            m.IsDispatchSlot
            && (match m.DeclaringEntity with
                | Some de -> de.IsInterface
                | None -> false)
    [|
        if isInstance then "instance" else "static"
        if m.IsDispatchSlot || m.IsOverrideOrExplicitInterfaceImplementation then
            "virtual"
        if isAbstract then
            "abstract"
        if m.IsConstructor then
            "constructor"
        // C#-style extension method (`static T M(this U)`): FCS surfaces
        // `[ExtensionAttribute]` through `m.Attributes`, and
        // `IsExtensionMember = false` (FCS reserves that flag for the
        // F#-native form). The Rust side picks up the IL
        // attribute via `detect_extension_attribute`.
        //
        // F#-native INSTANCE extension method (`type T with member
        // this.M …`): FCS sets `IsExtensionMember = true &&
        // IsInstanceMember = true`. The F# compiler does NOT emit
        // `[ExtensionAttribute]` on the compiled MethodDef for
        // augmentations — only on methods that are explicitly
        // decorated with `[<Extension>]`. The Rust side recovers
        // the flag structurally from the IL name mangling
        // (`Counter.M` on a Module-kind class), which is the only
        // signal available in pure IL.
        //
        // F#-native STATIC extensions (`type T with static member …`)
        // are deliberately NOT flagged on either side: FCS reports
        // `IsInstanceMember = false`, and the Rust-side heuristic
        // skips names ending in `.Static`.
        if isCSharpExtensionMethod m || (m.IsExtensionMember && m.IsInstanceMember) then
            "extension"
        // C# 11 `[SetsRequiredMembers]` is presence-only on the FCS side;
        // both the Rust and FCS halves of the diff oracle gate the
        // `sets_required_members` flag purely on the attribute being
        // present, with no further filtering (the model documents that
        // the bit is only *meaningful* on constructors, but the importer
        // surfaces the raw signal faithfully wherever it appears).
        if hasSetsRequiredMembersAttribute m then
            "sets_required_members"
    |]

/// Project an [`FSharpField`] to the JSON shape the Rust normaliser
/// reads. Mirrors `projectMember` for methods.
///
/// Only fires for fields surfaced through the public `FSharpFields`
/// accessor — i.e. F#-defined record/class/struct fields, plus the
/// `value__` row on IL enums. For plain IL-imported classes (the MiniLib
/// shape) FCS's `FSharpFields` returns `[]` and the projection runs
/// through [`projectIlField`] instead, which reads the raw `ILFieldDef`
/// rows via reflection.
///
/// Field-level details:
///
/// - **Flags.** `instance` / `static` and `init_only` for `readonly` —
///   matches the Rust-side normalisation in
///   `crates/assembly/src/test_support.rs`. `IsLiteral` is a C# `const`;
///   ECMA-335 packs it as `static + Literal + !InitOnly`, so the projection
///   drops `init_only` for literals to agree with the Rust side.
let private fieldFlags (f: FSharpField) =
    [|
        if f.IsStatic then "static" else "instance"
        // For C# `const`, FCS reports `IsLiteral = true` and `IsMutable = false`,
        // but ECMA-335's `InitOnly` is not set on a literal. We must NOT
        // emit `init_only` for literals — otherwise the diff would diverge
        // (the Rust side reads the raw bit and sees `init_only = false`).
        // `value__` on an F#-defined enum: FCS reports `IsMutable = false`,
        // but the compiled row carries no `initonly` bit — the Rust side
        // reads the raw bit and sees a plain mutable field. Match the IL.
        // Gate on `IsCompilerGenerated` so a *user* field that happens to
        // be named `value__` (legal in a record) keeps its real
        // `init_only`; only the synthesised enum slot is exempt.
        if not f.IsMutable
           && not f.IsLiteral
           && not (f.IsCompilerGenerated && f.Name = "value__") then
            "init_only"
        // An F#-defined enum's cases are CLI literal fields, exactly as an IL
        // enum's are; FCS reports them `IsLiteral`.
        if f.IsLiteral then "literal"
    |]

let private projectField
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (f: FSharpField) : objnull =
    let emptyTypars : System.Collections.Generic.IList<FSharpGenericParameter> =
        upcast ResizeArray<_>()
    box {| Kind = "Field"
           Name = f.Name
           Signature = renderTypeInScope typeTypars emptyTypars f.FieldType
           Access = accessString f.Accessibility
           Flags = fieldFlags f
           // fsc emits a record field's attributes on its property, and an
           // explicit `val` field's or an enum case's on the field.
           Obsolete = obsoleteCell (Seq.append f.PropertyAttributes f.FieldAttributes |> Seq.toArray)
           GenericParameters = ([||]: obj array) |}

let private projectMember
    (typeTypars: System.Collections.Generic.IList<FSharpGenericParameter>)
    (numTypeTypars: int)
    (enclosingNullableContext: byte option)
    (m: FSharpMemberOrFunctionOrValue) : objnull =
    // Method generics live on the IL side: FCS's public surface gives us
    // typar *names* via `m.GenericParameters` (used for typar lookups
    // inside the method's signature), but variance and constraints are
    // only on `ILGenericParameterDef`. Walk the raw IL row for the
    // declarations; fall back to the public count for non-IL methods (no
    // such fixture exists yet, but the gap is loud rather than silent).
    let ilMethodDef = tryGetIlMethodDef m
    // Phase 4m.1: a typar with no direct `NullableAttribute` falls back to
    // a `[NullableContextAttribute(byte)]` at the closest enclosing
    // scope. Roslyn emits the attribute at the tightest scope where it
    // saves bytes — method first, then type — and an inner scope's
    // attribute shadows an outer one's. So: prefer the method-level
    // attribute when present; otherwise fall back to the enclosing
    // type's (passed in by `projectEntity`).
    let methodNullableContext : byte option =
        let direct =
            match ilMethodDef with
            | Some d -> readNullableContextAttributeByte (sprintf "method `%s`" m.LogicalName) d
            | None -> None
        match direct with
        | Some _ -> direct
        | None -> enclosingNullableContext
    let genericParameters =
        match ilMethodDef with
        | Some d ->
            ilMethodDefGenericParams d
            |> List.map (projectIlGenericParameter numTypeTypars methodNullableContext)
            |> List.toArray
        | None ->
            // FCS reads its own assemblies through the pickled signature
            // (module vals / FSMeth), so there is no raw ILMethodDef row to
            // walk. Render the typars from the FCS public surface instead:
            // method typars are invariant in IL, and the constraint kinds F#
            // module bindings carry in practice — SRTP member constraints
            // (`let inline addThem (x: ^a) …`), `comparison`/`equality` —
            // are *erased* from IL, so the Rust side (reading the raw rows)
            // sees an unconstrained typar; emit the same. A constraint that
            // WOULD compile into IL (coercion, struct/class, new(),
            // unmanaged, enum, delegate) has no reachable fixture through
            // this path; fail loudly rather than silently diverge from the
            // IL-derived Rust rendering.
            m.GenericParameters
            |> Seq.map (fun (gp: FSharpGenericParameter) ->
                let ilVisible =
                    gp.Constraints
                    |> Seq.filter (fun c ->
                        c.IsCoercesToConstraint
                        || c.IsNonNullableValueTypeConstraint
                        || c.IsReferenceTypeConstraint
                        || c.IsRequiresDefaultConstructorConstraint
                        || c.IsUnmanagedConstraint
                        || c.IsEnumConstraint
                        || c.IsDelegateConstraint)
                    |> Seq.length
                if ilVisible > 0 then
                    failwithf
                        "fcs-dump entities: non-IL generic method `%s` typar `%s` \
                         carries an IL-visible constraint; rendering it from the \
                         FCS public surface is not supported"
                        m.LogicalName
                        gp.Name
                box {| Declaration = gp.Name
                       Constraints = ([||]: string array) |})
            |> Seq.toArray
    // The Rust side carries the raw IL MethodDef name. `CompiledName`
    // always matches that — it's the F#-aware projection of the IL
    // name. `LogicalName` is the source-level identifier and diverges
    // from `CompiledName` for:
    //
    //   - F#-native extension members: `LogicalName = "Tripled"`,
    //     `CompiledName = "Counter.Tripled"` (qualified mangling).
    //
    //   - `[<CompiledName("Foo")>] let bar = …` (or `member …`):
    //     `LogicalName = "bar"`, `CompiledName = "Foo"`.
    //
    //   - F# operators: `LogicalName = "+"`,
    //     `CompiledName = "op_Addition"`.
    //
    // Use `CompiledName` unconditionally so all three cases agree with
    // the IL. The cases where they happen to match (regular F# members,
    // plain module-let bindings without `[<CompiledName>]`) are
    // unaffected.
    let name = m.CompiledName
    // Roslyn pairs `[Obsolete("...", error: true)]` with
    // `[CompilerFeatureRequired("RequiredMembers")]` on every non-
    // `[SetsRequiredMembers]` constructor of a type containing required
    // members. The Obsolete is a pre-C#-11 fallback; modern compilers
    // ignore it. Drop the Obsolete projection only when we see that
    // exact emission shape — a constructor carrying the
    // `"RequiredMembers"` feature gate — so user-authored Obsoletes on
    // ordinary methods or on APIs gated behind other features (e.g.
    // `"RefStructs"`) survive. Mirrors `project_method` in the Rust
    // backend.
    let obsolete : objnull =
        if m.IsConstructor && carriesRequiredMembersFeatureGate m.Attributes then
            null
        else
            match tryFormatObsolete m.Attributes with
            | Some s -> box s
            | None -> null
    let experimental : objnull =
        match tryFormatExperimental m.Attributes with
        | Some s -> box s
        | None -> null
    // Fold any `[CompilerFeatureRequiredAttribute]` gates into the flag set
    // (the Rust normaliser does the same for member kinds). On a
    // constructor the typical gate is `"RequiredMembers"`, paired with the
    // synthetic Obsolete that's dropped above.
    let flags =
        Array.append
            (memberFlags ilMethodDef m)
            (formatCompilerFeatureRequiredList m.Attributes |> List.toArray)
    // The argument groups a *caller* writes: `let f a b` is two, `member
    // x.M(a, b)` one, a value binding zero, and every IL method one. FCS
    // already strips an instance extension member's receiver group, which is
    // exactly the count `MethodLike::arg_group_count` carries (the overload
    // engine and the active-pattern splitter read it).
    let argGroups = m.CurriedParameterGroups.Count
    box {| Kind = "Method"
           Name = name
           Signature = renderMethodSignature numTypeTypars typeTypars methodNullableContext ilMethodDef m
           Access = memberAccessString m
           ArgGroups = argGroups
           Flags = flags
           GenericParameters = genericParameters
           Obsolete = obsolete
           Experimental = experimental |}

/// Project one non-namespace entity (a class, struct, interface, etc.) to
/// the JSON shape the Rust-side normaliser parses. Phase 3b emits methods
/// and fields alongside the type skeleton; properties and events arrive
/// in 3c.
let rec private projectEntity (e: FSharpEntity) : objnull =
    let typeTypars : System.Collections.Generic.IList<FSharpGenericParameter> =
        e.GenericParameters
    let emptyMethodTypars : System.Collections.Generic.IList<FSharpGenericParameter> =
        upcast ResizeArray<_>()
    // A type ABBREVIATION is name-only on the Rust side (a marker entity: no
    // members, no base, no interfaces). FCS instead surfaces the *target's*
    // members and (for a generic abbreviation) its typars through the
    // transparent entity — which the full projection below cannot render (it
    // fails loud on `list`/`string` indexed properties and on F#-defined
    // generic typars). Emit a minimal record carrying only the immediate-logical
    // target, so the differential compares exactly what the marker models. See
    // `docs/abbreviation-target-projection-plan.md` §3.3.
    if e.IsFSharpAbbreviation then
        let target : objnull =
            try
                match renderAbbreviationTargetLogical typeTypars e.AbbreviatedType with
                | Some s -> box s
                | None -> null
            with _ ->
                null
        // Name-only typars — invariant, unconstrained. The full generic-param
        // projection fails loud on an F#-defined entity (variance/constraints are
        // not on the FCS public surface), but the marker the Rust side
        // synthesises carries exactly these names, and the arity is load-bearing:
        // `type Foo = …` and `type Foo<'T> = …` are distinct aliases the target
        // (`!T0`) and any arity-keyed lookup must tell apart. Emit them.
        let genericParameters =
            typeTypars
            |> Seq.map (fun tp ->
                box {| Declaration = tp.Name; Constraints = ([||]: string array) |})
            |> Seq.toArray
        box {| Fqn = entityFqn e
               Kind = entityKindString e
               Access = accessString e.Accessibility
               GenericParameters = genericParameters
               BaseType = (null: objnull)
               Interfaces = ([||]: string array)
               Members = ([||]: obj array)
               NestedTypes = ([||]: obj array)
               Obsolete = (null: objnull)
               Experimental = (null: objnull)
               DefaultMember = (null: objnull)
               AbbreviatedTarget = target
               UnionCases = (null: objnull)
               CompilerFeatureRequired = ([||]: obj array) |}
    else
    // System.Text.Json's null encoding of `objnull` matches the
    // `"BaseType": null` shape the harness's `Option<String>` deserialiser
    // expects, so we can keep the field a single nullable cell rather than
    // wrapping the type-rendering in a discriminated option.
    let baseType : objnull =
        // Interfaces extend nothing in IL: the TypeDef row's `extends`
        // is null, which is what the Rust side reads. FCS's
        // pickle-backed view of an F#-*defined* interface reports
        // `BaseType = Some System.Object` (the TAST records `obj` as
        // every type's super); force the IL truth so the two sides
        // agree. IL-imported interfaces already report `None` here.
        if e.IsInterface then null
        else
            match e.BaseType with
            | Some t -> box (renderTypeInScope typeTypars emptyMethodTypars t)
            | None -> null

    let interfaces =
        e.DeclaredInterfaces
        |> Seq.map (renderTypeInScope typeTypars emptyMethodTypars)
        |> Seq.toArray

    let nestedTypes =
        e.NestedEntities
        |> Seq.filter (fun n -> not n.IsNamespace)
        |> Seq.map projectEntity
        |> Seq.toArray

    // Methods + fields, concatenated. Order doesn't matter for the diff
    // (the Rust-side normaliser sorts members by `kind`/`name`/`signature`),
    // but emitting both kinds in the same array keeps the JSON shape
    // single-array — there's no separate "Fields" key in the contract.
    //
    // Field source depends on backing:
    //
    // - IL-imported classes: walk `ILTyconRawMetadata.Fields.AsList()`
    //   directly. FCS's public `FSharpFields` only emits a `value__`
    //   row for IL enums; for everything else it returns the F#-side
    //   `AllFieldsAsList`, which is empty for plain IL imports. The
    //   raw walk uses the same `ILFieldDef` rows the Rust side
    //   reads, so the diff stays honest.
    //
    // - F#-defined entities (records, F# classes/structs, modules with
    //   `val` slots): fall back to `FSharpFields`. The
    //   `IsCompilerGenerated` filter drops auto-property backing
    //   fields (`<Count>k__BackingField`) — those are private and
    //   would be filtered by the diff normaliser anyway, but skipping
    //   them here keeps the JSON output cleaner.
    let ilTypeDef = tryGetIlTypeDef e
    // Fire accessors on an event live in `ILTypeDef.Methods` under their
    // own name (no `add_`/`remove_` prefix), and FCS exposes no
    // `IsEventRaiseMethod` predicate — `isProjectableMethod` above will
    // happily emit them as regular methods. The Rust side pulls
    // raise accessors *into* the `Event` via `MethodSemantics`, so the
    // diff would either duplicate them (Method + Event.fire) or, more
    // commonly, surface a method on the FCS side that doesn't exist on
    // the Rust side. C# never emits a `FireMethod`, but ILAsm and
    // managed-C++ do.
    let fireMethodNames : Set<string> =
        match ilTypeDef with
        | Some ilTypeDef ->
            ilTypeDefEvents ilTypeDef
            |> List.choose (fun ev ->
                unwrapOption (tryGetProp ev "FireMethod")
                |> Option.map (fun mref -> getProp mref "Name" :?> string))
            |> Set.ofList
        | None -> Set.empty
    // `numTypeTypars` is the enclosing type's generic arity — IL signatures
    // disambiguate class typars from method typars by index (class typars
    // occupy `[0, numTypeTypars)`; method typars come after). Threaded
    // through every IL-level signature renderer so a `TypeVar n` inside a
    // field/property/event/method signature projects to the right
    // `!T<n>` / `!!M<n>` string. Read from the raw IL row for IL-imported
    // types; the FCS-public `e.GenericParameters.Count` agrees for those
    // but we use the IL count as the authoritative source.
    let numTypeTypars =
        match ilTypeDef with
        | Some il -> List.length (ilTypeDefGenericParams il)
        | None -> e.GenericParameters.Count
    // Phase 4m.1: read the type-level `[NullableContextAttribute(byte)]`
    // up-front so it can serve as the scope-default fallback both for the
    // type's own typars (below) AND for any method on the type whose
    // typars carry no closer attribute. Roslyn elides the per-method
    // attribute when all of the method's typar positions agree with the
    // type-level default, so without this thread-through such typars
    // project as `Oblivious`.
    let typeNullableContext : byte option =
        match ilTypeDef with
        | Some il -> readNullableContextAttributeByte (sprintf "type `%s`" (entityFqn e)) il
        | None -> None
    // Mirror the Rust normaliser's `accessible_from_some_fsharp_code` on
    // the F#-*native* paths. For IL-imported entities FCS itself already
    // applies `AccessibleFromSomeFSharpCode` when enumerating
    // `MembersFunctionsAndValues` (see `GetImmediateIntrinsicMethInfosOfType`),
    // so private/internal members never reach us — but the pickle view of
    // an F#-defined assembly is unfiltered, and a `member private` /
    // `let private` would otherwise project here while the Rust side
    // drops it. FCS's 4-way approximation buckets the kept IL shapes as
    // `IsPublic`/`IsProtected` (protected-internal collapses to
    // Protected, protected ctors to Public — both kept), so the same
    // predicate is a no-op on the IL path; still, gate it to F#-native
    // entities so IL projection provably keeps its raw-bits behaviour.
    let fcsMemberAccessible (m: FSharpMemberOrFunctionOrValue) =
        ilTypeDef.IsSome || m.Accessibility.IsPublic || m.Accessibility.IsProtected
    let methods =
        e.MembersFunctionsAndValues
        |> Seq.filter isProjectableMethod
        |> Seq.filter fcsMemberAccessible
        |> Seq.filter (fun m -> not (Set.contains m.LogicalName fireMethodNames))
        |> Seq.map (projectMember typeTypars numTypeTypars typeNullableContext)
    let fields =
        match ilTypeDef with
        | Some ilTypeDef ->
            ilTypeDefFields ilTypeDef
            |> List.choose (projectIlField numTypeTypars typeNullableContext)
            :> seq<_>
        | None ->
            // `value__` (the enum backing slot every IL enum carries) is
            // `IsCompilerGenerated` on the F#-defined-enum path, but the
            // Rust side reads it off the raw `Field` table like any
            // other row — keep it so the diff agrees. (IL-imported enums
            // take the `Some` branch above, where the raw walk already
            // includes it.)
            e.FSharpFields
            |> Seq.filter (fun f -> not f.IsCompilerGenerated || f.Name = "value__")
            |> Seq.map (projectField typeTypars)
    let properties =
        // IL-imported types walk the raw `ILPropertyDef` rows — the
        // public surface's accessor-accessibility collapse for IL
        // properties (see `Infos.fs:GetterAccessibility`) is exactly the
        // bug the raw walk avoids. F#-*defined* types have no raw rows
        // to walk (FCS reads them through the pickle), so those project
        // property symbols from `MembersFunctionsAndValues` instead;
        // accessor accessibility is not collapsed on that path (the
        // pickle stores the property's own accessibility).
        match ilTypeDef with
        | Some ilTypeDef ->
            let methodDefs = ilTypeDefMethods ilTypeDef
            ilTypeDefProperties ilTypeDef
            |> List.choose (projectIlProperty numTypeTypars typeNullableContext methodDefs)
            :> seq<_>
        | None ->
            e.MembersFunctionsAndValues
            |> Seq.filter (fun m -> m.IsProperty)
            // Same accessibility mirror as `fcsMemberAccessible` above: the
            // pickle view is unfiltered, and the Rust normaliser drops
            // private/internal members — by the accessor join, not the
            // property symbol's own accessibility (see
            // `fsharpPropertyAccessString`).
            |> Seq.filter (fun m ->
                match fsharpPropertyAccessString m with
                | "Public" | "Protected" -> true
                | _ -> false)
            |> Seq.map (fun m ->
                // An indexed property (an F# `Item` indexer) carries its
                // index dimension in `CurriedParameterGroups`; rendering
                // it needs the bracketed `[T] -> Ret` shape plus
                // index-type threading. No fixture exercises one yet —
                // fail loud rather than project a zero-arg shape the
                // Rust side would contradict.
                let hasIndex =
                    m.CurriedParameterGroups
                    |> Seq.exists (fun g -> g.Count > 0)
                if hasIndex then
                    failwithf
                        "fcs-dump entities: F#-defined indexed property `%s` not supported"
                        m.DisplayName
                let flags =
                    [|
                        if projectedAsInstance m then "instance" else "static"
                        if m.HasGetterMethod then "get"
                        if m.HasSetterMethod then "set"
                    |]
                // The getter's own accessibility (see `projectIlProperty`),
                // in the IL encoding the Rust side reads.
                let getterAccess : objnull =
                    if m.HasGetterMethod then
                        box (fsharpIlAccessString m.GetterMethod.Accessibility)
                    else
                        null
                // Render nullability the same way the F#-native method
                // return path does (`renderReturnType`'s no-ILMethodDef
                // branch): nullness-aware inner descent plus the
                // precedence-ladder outer suffix, so a nullness-enabled
                // F# property (`string | null`) carries the same `?` the
                // Rust side reads off the IL `NullableAttribute`.
                let propType = m.ReturnParameter.Type
                let outerNullable =
                    resolveFcsPositionNullability
                        (sprintf "property `%s`" m.DisplayName)
                        m.ReturnParameter.Attributes
                        propType
                        None
                let signature =
                    sprintf
                        "%s%s"
                        (renderTypeInScopeWithInnerNullness typeTypars emptyMethodTypars propType)
                        (nullabilitySuffix outerNullable)
                box {| Kind = "Property"
                       Name = m.DisplayName
                       Signature = signature
                       Access = fsharpPropertyAccessString m
                       GetterAccess = getterAccess
                       Flags = flags
                       Obsolete = obsoleteCell m.Attributes
                       GenericParameters = ([||]: obj array) |})
    let events =
        // Phase 3d: same constraint as properties — only the raw IL path.
        // FCS's `ILEvent`-derived `EventInfo` surface hard-codes accessor
        // accessibility to Public (parallel to the ILProp gap), so reading
        // the raw IL is what keeps the diff honest against the Rust side.
        match ilTypeDef with
        | Some ilTypeDef ->
            let methodDefs = ilTypeDefMethods ilTypeDef
            ilTypeDefEvents ilTypeDef
            |> List.choose (projectIlEvent numTypeTypars typeNullableContext methodDefs)
            :> seq<_>
        | None -> Seq.empty
    // A module's `[<Literal>]` bindings. `isProjectableMethod` keeps them out
    // of `methods` — fsc emits no method for one — and they are not
    // `FSharpFields`, so they are projected here as the static field fsc
    // compiles each to. The field's CLI shape follows from the value's type:
    // a `decimal` cannot be a CLI literal (ECMA-335 II.16.2 admits only
    // primitive constants), so fsc emits a `static initonly` field carrying
    // `[DecimalConstant]` instead; every other literal is a `static literal`
    // field. The Rust side reads that IL row (`Field::is_literal`).
    let moduleLiterals =
        if e.IsFSharpModule then
            e.MembersFunctionsAndValues
            |> Seq.filter (fun m -> m.LiteralValue.IsSome)
            |> Seq.filter fcsMemberAccessible
            |> Seq.map (fun m ->
                let signature = renderTypeInScope typeTypars emptyMethodTypars m.FullType
                box {| Kind = "Field"
                       Name = m.CompiledName
                       Signature = signature
                       Access = accessString m.Accessibility
                       Flags =
                        [|
                            "static"
                            if signature = "System.Decimal" then "init_only" else "literal"
                        |]
                       Obsolete = obsoleteCell m.Attributes
                       GenericParameters = ([||]: obj array) |})
        else
            Seq.empty
    let members =
        Seq.concat [ methods; fields; moduleLiterals; properties; events ]
        |> Seq.toArray

    // Generic parameters: phase 3e emits these on every entity (empty
    // array for non-generic types). IL-imported types carry variance +
    // constraints on `ILGenericParameterDef`, which FCS's public
    // `FSharpGenericParameter` surface doesn't expose; reach for the raw
    // IL row through reflection so we can emit the same shape the Rust
    // side does.
    // Phase 4m.1: the type-level `[NullableContextAttribute(byte)]`
    // (computed above for method-typar fallback) is also the scope
    // default for the type's *own* typars when they carry no direct
    // attribute.
    let genericParameters =
        match ilTypeDef with
        | Some il ->
            ilTypeDefGenericParams il
            |> List.map (projectIlGenericParameter numTypeTypars typeNullableContext)
            |> List.toArray
        | None ->
            if e.GenericParameters.Count > 0 then
                failwithf
                    "fcs-dump entities: non-IL generic entity `%s` (arity %d) \
                     not supported — variance/constraints unavailable through \
                     the FCS public surface"
                    (entityFqn e)
                    e.GenericParameters.Count
            [||]

    let obsolete : objnull =
        match tryFormatObsolete e.Attributes with
        | Some s -> box s
        | None -> null
    let experimental : objnull =
        match tryFormatExperimental e.Attributes with
        | Some s -> box s
        | None -> null
    let defaultMember : objnull =
        match tryFormatDefaultMember e.Attributes with
        | Some s -> box s
        | None -> null
    // The immediate, unchased, logical abbreviation target (see
    // `renderAbbreviationTargetLogical`); `null` for non-abbreviations. The
    // Rust `parse_fcs_dump` ignores this field until the decoder half lands
    // (Stage 2), so emitting it now is safe.
    let abbreviatedTarget : objnull =
        let isAbbrev =
            try e.IsFSharpAbbreviation with _ -> false
        if isAbbrev then
            try
                box (renderAbbreviationTargetLogical e.GenericParameters e.AbbreviatedType)
            with _ ->
                null
        else
            null
    // The union's cases a referencing assembly can name, in declaration
    // order: those whose accessibility is unrestricted. A `private` or
    // `internal` representation hides every case, which is the empty list,
    // not an absent one. `null` for anything that is not an F# union.
    // Mirrors `Entity::union_cases`, which sema folds into an `open`'s
    // bare-name surface.
    let unionCases : objnull =
        if e.IsFSharpUnion then
            e.UnionCases
            |> Seq.filter (fun uc -> uc.Accessibility.IsPublic)
            |> Seq.map (fun uc -> uc.Name)
            |> Seq.toArray
            |> box
        else
            null
    box {| Fqn = entityFqn e
           Kind = entityKindString e
           Access = accessString e.Accessibility
           GenericParameters = genericParameters
           BaseType = baseType
           Interfaces = interfaces
           Members = members
           NestedTypes = nestedTypes
           Obsolete = obsolete
           Experimental = experimental
           DefaultMember = defaultMember
           AbbreviatedTarget = abbreviatedTarget
           UnionCases = unionCases
           CompilerFeatureRequired = formatCompilerFeatureRequiredList e.Attributes |> List.toArray |}

/// Walk the FSharpAssemblySignature tree, flattening namespace nodes and
/// emitting one JSON object per real type definition at the top level. A
/// "real type" is any `FSharpEntity` for which `IsNamespace = false`,
/// excluding the ECMA-335 `<Module>` pseudo-class (II.22.37) which holds
/// module-level pseudo-members and isn't a type the LSP would surface.
/// Mirrors the Rust side's `<Module>` skip (`is_skipped_type`); without this
/// both projections would diverge by one extra entity.
let rec private collectTopLevelEntities (entities: System.Collections.Generic.IList<FSharpEntity>) : seq<objnull> =
    seq {
        for e in entities do
            if e.IsNamespace then
                yield! collectTopLevelEntities e.NestedEntities
            elif e.LogicalName = "<Module>" then
                ()
            else
                yield projectEntity e
    }

/// The referenced assembly that `file`, an absolute path, holds.
///
/// A file that another F# library was linked into (`--staticlink`) is several
/// assemblies to FCS, one for each signature in it. The one that goes by the
/// file's own assembly name is the one asked for.
let private referencedAssemblyOf (context: FSharpProjectContext) (file: string) : FSharpAssembly option =
    // FCS normalises paths, but not their case on every platform we run on.
    let fromFile =
        context.GetReferencedAssemblies()
        |> List.filter (fun a ->
            match a.FileName with
            | Some f -> String.Equals(Path.GetFullPath f, file, StringComparison.OrdinalIgnoreCase)
            | None -> false)
    match fromFile with
    | []
    | [ _ ] -> List.tryHead fromFile
    | several ->
        match System.Reflection.AssemblyName.GetAssemblyName(file).Name with
        | null -> None
        | own -> several |> List.tryFind (fun a -> a.SimpleName = own)

let private dumpEntities (dllAbsolute: string) =
    // Build minimal FSharpProjectOptions by feeding a synthetic .fsx that
    // does `#r "<dll>"`. ParseAndCheckProject forces FCS to import the
    // referenced assembly; we then pull the matching FSharpAssembly out
    // of GetReferencedAssemblies and walk its Entities tree.
    let checker = liveChecker (FSharpChecker.Create())
    let scriptPath = Path.Combine(Path.GetTempPath(), sprintf "fcs-dump-entities-%s.fsx" (System.Guid.NewGuid().ToString("N")))
    // If the target DLL has sibling `.dll`s in its directory they are
    // (almost certainly) its dependencies that MSBuild's CopyLocal pass
    // dropped next to it — e.g. the `MiniLibFsExt` fixture sits next to
    // `MiniLib.dll` because the augmentations target `MiniLib.Counter`.
    // Without referencing them explicitly FCS can't resolve cross-DLL
    // symbols and member enumeration throws
    // `entity ... is in an unresolved assembly`. `#r` each sibling DLL
    // up front; FCS de-duplicates against the target.
    //
    // Skip files that aren't managed assemblies (native interop DLLs
    // commonly ship in the same output directory on Windows). FCS
    // surfaces a native DLL via `#r` as a fatal script diagnostic, which
    // would mask the real assembly load below. `AssemblyName.GetAssemblyName`
    // probes the metadata header without holding a file lock; it throws
    // `BadImageFormatException` on non-PE files and `FileLoadException`
    // on PE files without managed metadata, both of which we treat as
    // "not a managed assembly".
    let isManagedAssembly (path: string) =
        // A file that is not regular is no assembly, and opening a FIFO to
        // find out would wait for a writer.
        isRegularFile path
        && (try
                System.Reflection.AssemblyName.GetAssemblyName(path) |> ignore
                true
            with _ ->
                false)
    let dir = Path.GetDirectoryName dllAbsolute |> Option.ofObj
    let extraRefs =
        match dir with
        | None -> [||]
        | Some d when not (Directory.Exists d) -> [||]
        | Some d ->
            Directory.GetFiles(d, "*.dll")
            |> Array.filter (fun p ->
                not (String.Equals(Path.GetFullPath p, Path.GetFullPath dllAbsolute, System.StringComparison.OrdinalIgnoreCase)))
            |> Array.filter isManagedAssembly
    let refLines =
        extraRefs
        |> Array.map (fun p -> sprintf "#r @\"%s\"\n" p)
        |> String.concat ""
    let source = SourceText.ofString (sprintf "%s#r @\"%s\"\n()\n" refLines dllAbsolute)

    let opts, scriptDiags =
        scriptOptions checker scriptPath source [||]

    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "
        failwithf "fcs-dump entities: script resolution failed: %s" summary

    let projResults =
        checker.ParseAndCheckProject(opts, userOpName = "fcs-dump-entities")
        |> Async.RunSynchronously

    let target = referencedAssemblyOf projResults.ProjectContext (Path.GetFullPath dllAbsolute)

    match target with
    | None ->
        failwithf "fcs-dump entities: %s not found in FCS-resolved assembly list" dllAbsolute
    | Some asm ->
        let entities =
            collectTopLevelEntities asm.Contents.Entities
            |> Seq.toArray

        // The assembly-level `[<assembly: AutoOpen("path")>]` paths, in
        // manifest order — FCS's own `GetAutoOpenAttributes` rule
        // (`TryFindAutoOpenAttr`): the attribute is recognised by its full
        // type name alone, the single-string form contributes its path, the
        // no-argument form contributes nothing. These are the implicit opens
        // a reference brings into scope (mirrors `EcmaView::assembly_auto_opens`).
        let assemblyAutoOpens =
            asm.Contents.Attributes
            |> Seq.filter (fun a ->
                a.AttributeType.TryFullName = Some "Microsoft.FSharp.Core.AutoOpenAttribute")
            |> Seq.choose (fun a ->
                match List.ofSeq a.ConstructorArguments with
                | [ (_, (:? string as path)) ] -> Some path
                // `AutoOpen(null)` decodes to `ILAttribElem.String None`.
                | [ (_, null) ]
                | [] -> None
                | other ->
                    failwithf
                        "fcs-dump entities: assembly-level AutoOpenAttribute with unexpected arguments %A"
                        other)
            |> Seq.toArray
        let payload =
            {| Assembly = asm.SimpleName
               AssemblyAutoOpens = assemblyAutoOpens
               Entities = entities |}

        let json = JsonSerializer.Serialize(payload, buildOptions ())
        Console.Out.Write(json)
        Console.Out.WriteLine()

// ============================================================================
// Symbol-uses dump (sema name-resolution differential test oracle)
// ============================================================================

/// Turn one caller-supplied ref path into a `-r:` switch, or crash: a relative
/// path here does not fail, it silently no-ops — FCS's script-reference
/// resolution treats an unresolvable `-r:` as simply absent, so the assembly
/// it names never loads and every symbol in it reads back as "FCS couldn't
/// resolve this", indistinguishable from a genuine resolution gap. Every
/// caller in this workspace already builds the path it passes here from an
/// absolute root (`CARGO_MANIFEST_DIR`, the NuGet global-packages folder, the
/// dotnet install root), so this should never fire; it exists to turn a
/// regression into a loud failure instead of a silently wrong differential.
let private refArg (source: string) (p: string) : string =
    let trimmed = p.Trim()
    // `Path.IsPathRooted` is not the right check here: on Windows it also
    // accepts drive-relative (`C:foo.dll`) and current-drive-rooted
    // (`\foo.dll`) forms, both still resolved against a base directory FCS
    // does not share with the caller — exactly the silent-no-op failure mode
    // this guard exists to catch. `IsPathFullyQualified` requires a path that
    // means the same thing regardless of the current directory or drive.
    if not (Path.IsPathFullyQualified trimmed) then
        failwithf "%s: expected an absolute .dll path, got relative path %s" source trimmed
    "-r:" + trimmed

/// Extra `-r:` reference arguments from `BORZOI_FCS_EXTRA_REFS`
/// (`;`- or newline-separated absolute `.dll` paths). Lets a `uses` /
/// `uses-project` caller make a fixture assembly resolvable without putting an
/// offset-shifting `#r` line in the source the differential also feeds to the
/// Rust parser.
let private extraRefArgs () : string[] =
    match Option.ofObj (Environment.GetEnvironmentVariable("BORZOI_FCS_EXTRA_REFS")) with
    | None -> [||]
    | Some paths ->
        paths.Split([| ';'; '\n' |], StringSplitOptions.RemoveEmptyEntries)
        |> Array.map (refArg "BORZOI_FCS_EXTRA_REFS")

/// Render an expression's inferred type for the oracle. Uses FCS's own
/// pretty-printer (`FSharpType.Format`), which — unlike the entity-metadata
/// `renderType` — handles function / tuple / measure types and never throws;
/// the *canonical* renderer that the Rust `Ty` will diff against is the Phase-3.1
/// "Ty representation" open question, deferred until that lands.
let private renderExprType (t: FSharpType) : string =
    try t.Format(FSharpDisplayContext.Empty) with _ -> "?"

/// [`renderExprType`] with every type's arguments after it, in angle brackets.
/// FCS otherwise displays a type as it was declared, `int node` for a
/// `type 'a node` and `node<int>` for a `type node<'a>`, which is no part of
/// the type.
let private renderDisplayedType (t: FSharpType) : string =
    try t.Format(FSharpDisplayContext.Empty.WithPrefixGenericParameters()) with _ -> "?"

/// The canonical name of the type parameter at position `i` — the **shared
/// convention** with the Rust side's `Ty::typar_name` (`crates/sema/src/ty.rs`):
/// `'a`, `'b`, …, `'z` for the first 26, then a fixed overflow tail `'t26`,
/// `'t27`, … past `'z`. We control both sides of this oracle, so the scheme is
/// chosen once and mirrored — a generalised scheme then compares by string
/// equality regardless of FCS's arbitrary internal typar names.
let private canonicalTyparName (i: int) : string =
    if i < 26 then sprintf "'%c" (char (int 'a' + i)) else sprintf "'t%d" i

/// Canonical type rendering for the inference differential
/// (`infer_literals_diff` / `infer_binder_types_diff`): abbreviation-resolved BCL
/// FQNs (`System.Int32`, `System.Byte[]`) — the *same* convention the
/// entity-metadata [`renderType`] emits, so the Rust `Ty` renderer can match it
/// byte-for-byte. A **reference tuple** renders `a * b` with FQN elements (nested
/// tuples parenthesised), a **function** `dom -> ran`, and a **generic parameter**
/// renders canonically by first appearance (`'a`, `'b`, …) — the same numbering
/// `Ty::render` emits for a generalised scheme's `Ty::Param`s (Stage 3.2c-2c).
///
/// This lives *here*, not in the shared [`renderType`], so it stays confined to
/// the inference `TypeCanon` path and does not change the assembly-metadata dump's
/// tuple/typar currency (which keeps the IL `System.Tuple<…>` / positional-typar
/// forms the Rust assembly normaliser mirrors). An **array** renders
/// `(canonical elem)[,…]`, recursing rather than delegating, so the convention
/// holds all the way down the array spine: `(int * string)[]` is
/// `(System.Int32 * System.String)[]`, not the IL `System.Tuple<…>[]` the
/// metadata renderer would emit, and `'a[]` keeps its canonical typar instead of
/// throwing into the display fallback. The element is parenthesised for a tuple
/// or function, since `[]` binds tighter than both `*` and `->` and a bare
/// `System.Int32 * System.String[]` denotes a different type. A **generic
/// application** renders `Head<a, b>`, recursing the same way, so the convention
/// holds under the arguments too: `option<int * string>` is
/// `Microsoft.FSharp.Core.FSharpOption<System.Int32 * System.String>`. Arguments
/// are *not* parenthesised — a comma-separated list has no regrouping to
/// prevent, since both `*` and `->` bind tighter than `,`. A **measure** or **SRTP**
/// (`^`-static-req) typar renders *distinctively* — `<measure:name>` /
/// `<srtp:name>` — a shape the Rust side never emits, so a wrong emission on our
/// side fails loudly instead of matching by accident. Falls back to FCS's display
/// ([`renderDisplayedType`]) for a type [`renderType`] does not model, such as
/// that of a value a match has narrowed to one union case, which FCS presents
/// with no type definition.
let private renderTypeCanonical (t: FSharpType) : string =
    // A rename table threaded through one top-level render call, mapping each
    // generic parameter to its canonical index by first appearance. Fresh per
    // call, so distinct binders each start their numbering at `'a`. Keyed on
    // the parameter itself (`FSharpGenericParameter` compares by typar
    // identity), not its name: FCS names a generalised inference variable
    // `'a`, `'b`, … without avoiding the names a type annotation wrote, so in
    // `let f (x: 'a) y = 1` both parameters' variables are named `a`, and a
    // name-keyed table renders `'a -> 'a -> int` for FCS's `'a -> 'b -> int`.
    let rename = System.Collections.Generic.Dictionary<FSharpGenericParameter, int>()
    let canonTypar (tp: FSharpGenericParameter) : string =
        match rename.TryGetValue tp with
        | true, i -> canonicalTyparName i
        | false, _ ->
            let i = rename.Count
            rename.[tp] <- i
            canonicalTyparName i
    // Strip every abbreviation layer. Grouping is a property of the *type*, not
    // of how it was spelled, so each precedence test below asks the stripped
    // type: an alias is the one way to put a tuple or a function somewhere the
    // writer could not parenthesise it (`type Pair = int * string` then
    // `Pair[]`), and testing the unexpanded type there emits
    // `System.Int32 * System.String[]` — a well-formed canonical string denoting
    // a *different* type. `an_alias_and_its_expansion_render_identically` is the
    // property that holds this.
    //
    // A unit-of-measure abbreviation (`[<Measure>] type sqrm = m^2`) is not
    // stripped: FCS reports it as an abbreviation whose `AbbreviatedType` is the
    // measure itself (`stripTyEqns` reduces only a type application), so the
    // chase would never end. Every other abbreviation-chasing site in this file
    // carries the same guard.
    let rec strip (t: FSharpType) : FSharpType =
        if t.IsAbbreviation && not t.IsMeasureType then strip t.AbbreviatedType else t
    // Whether `t` must be parenthesised where ` * `, `[]` or a tuple join would
    // otherwise regroup it. A *struct* tuple renders in application form
    // (`System.ValueTuple<…>`), so it needs no parens.
    let needsGrouping (t: FSharpType) : bool =
        let t = strip t
        (t.IsTupleType && not t.IsStructTupleType) || t.IsFunctionType
    // Render a child that sits under an operator binding tighter than ` * ` and
    // ` -> ` — an array element, a byref referent, a tuple element. Every such
    // position goes through this rather than deciding for itself, so adding one
    // is a call to this function, not a grouping rule to remember: a bare
    // `System.Int32 * System.String&` denotes a tuple whose second element is a
    // byref, which is a different type from a byref tuple.
    let rec goGrouped (t: FSharpType) : string =
        let s = go t
        if needsGrouping t then sprintf "(%s)" s else s

    and go (t: FSharpType) : string =
        // The canonical currency names the *compiled* tycon
        // (`Microsoft.FSharp.Core.FSharpOption`, not `option`), so strip before
        // dispatching — the same first step [`renderTypeInScope`] takes, hoisted
        // here so every branch below sees the stripped type rather than only the
        // fallthrough.
        if t.IsAbbreviation && not t.IsMeasureType then
            go (strip t)
        elif t.IsTupleType && not t.IsStructTupleType then
            // A tuple or function element is parenthesised so the flat ` * ` join
            // stays unambiguous, matching `Ty::render`'s `render_tuple` (`*`
            // binds tighter than `->`, so a bare function element would be
            // mis-grouped as `a -> (b * c)`).
            t.GenericArguments |> Seq.map goGrouped |> String.concat " * "
        elif t.IsTupleType then
            // A **struct** tuple. FCS exposes it structurally — no
            // `TypeDefinition` — so the generic-application arm below cannot see
            // it, and without this arm an element that makes the metadata
            // renderer throw drops the whole type into display currency.
            //
            // `struct (a * b)`, F#'s own surface spelling and the convention
            // `borzoi_assembly`'s `AbbreviationTarget` already documents, rather
            // than the compiled `System.ValueTuple<…>`. The compiled form would
            // not be injective: FCS presents an 8+-element struct tuple with a
            // *flat* `GenericArguments` list even though `ValueTuple` nests the
            // tail through an eighth `TRest` slot, so `struct (a * … * h)` and a
            // written `System.ValueTuple<a, …, h>` would render alike. The
            // surface form cannot collide with an application at any arity, and
            // its own parens mean it never needs grouping.
            let args = t.GenericArguments |> Seq.map goGrouped |> String.concat " * "
            sprintf "struct (%s)" args
        elif t.IsFunctionType then
            // `dom -> ran`, matching `Ty::render`'s `render_fun`: `->` is right-
            // associative and looser than `*`, so the range is never parenthesised
            // (a curried `a -> b -> c` reads flat via recursion on the range) and
            // the domain is parenthesised only when it is itself a function
            // (`(a -> b) -> c`); a tuple domain (`a * b -> c`) needs none.
            let args = t.GenericArguments |> Seq.toArray
            if args.Length = 2 then
                let dom = go args.[0]
                let dom = if (strip args.[0]).IsFunctionType then sprintf "(%s)" dom else dom
                sprintf "%s -> %s" dom (go args.[1])
            else
                try renderType t with _ -> renderDisplayedType t
        elif t.IsGenericParameter then
            let tp = t.GenericParameter
            // A measure or SRTP typar renders distinctively — a shape the Rust
            // side never produces, so any accidental match is impossible.
            if tp.IsMeasure then sprintf "<measure:%s>" tp.Name
            elif tp.IsSolveAtCompileTime then sprintf "<srtp:%s>" tp.Name
            else canonTypar tp
        elif t.HasTypeDefinition && t.TypeDefinition.IsArrayType
             && t.GenericArguments.Count = 1 then
            // Recurse, so the canonical convention holds under the array rather
            // than handing the whole subtree to the metadata renderer. Delegating
            // switches currency silently: a tuple element comes back as the IL
            // `System.Tuple<…>`, and a function or typar element throws, which the
            // caller's `try` turns into FCS's *display* rendering of the entire
            // type from the root — three currencies in one field.
            let commas = String.replicate (t.TypeDefinition.ArrayRank - 1) ","
            sprintf "%s[%s]" (goGrouped t.GenericArguments.[0]) commas
        elif isRealByref t && t.GenericArguments.Count = 1 then
            // `T&`, as [`renderTypeInScope`] spells it, recursing for the same
            // reason every other arm does — the metadata renderer throws on a
            // function or typar referent and drops the whole type into display
            // currency.
            sprintf "%s&" (goGrouped t.GenericArguments.[0])
        elif t.HasTypeDefinition && not (isRealByref t) && t.GenericArguments.Count > 0 then
            // A generic application: `Head<a, b>`, recursing into the arguments
            // for the same reason the array branch recurses into its element —
            // the metadata renderer runs a *different* currency, so delegating
            // makes the convention depend on what an argument happens to
            // contain. A tuple argument would come back as the IL
            // `System.Tuple<…>`, and a function or typar argument throws, which
            // the caller's `try` turns into FCS's display rendering of the whole
            // type from the root (postfix `X option`, source aliases).
            //
            // The head is spelled exactly as [`renderType`] spells it, so the
            // canonical renderer names a tycon identically on every path: `TryFullName`
            // (falling back to `DisplayName` for an entity FCS reports without
            // one), FCS's nested-type `+` normalised to `/`, and the ECMA-335
            // backtick-arity suffix stripped.
            let td = t.TypeDefinition
            let baseName =
                td.TryFullName
                |> Option.defaultWith (fun () -> td.DisplayName)
            let baseName = stripAritySuffix (baseName.Replace('+', '/'))
            // Arguments are *not* parenthesised. Unlike a tuple element, an
            // array element or a function domain — where the enclosing operator
            // binds tighter and a bare structural child would regroup into a
            // different type — a comma-separated argument list has nothing to
            // regroup: both `*` and `->` bind tighter than `,`, which the F#
            // compiler itself confirms by accepting `Func<int -> string, bool>`
            // and `Dictionary<int * string, bool>` as two-argument applications.
            // The rendering also stays injective without them: `H<a * b>` is one
            // tuple argument, `H<a, b>` is two.
            let args = t.GenericArguments |> Seq.map go |> String.concat ", "
            sprintf "%s<%s>" baseName args
        else
            try renderType t with _ -> renderDisplayedType t
    go t

/// What identifies the symbol a use binds, where it is not a binder of the
/// checked file: the declaring assembly's simple name and the symbol's full name
/// (`null` when FCS cannot produce them), its kind and generic arity, its
/// declaring entity named structurally, whether it is a constructor, and the
/// logical name its name environment keys it by. Shared by `uses` (flattened
/// into each record) and the census (as each record's `Identity`), so the two
/// oracles cannot name one symbol differently.
let private symbolIdentity (u: FSharpSymbolUse) =
    let assemblyName : objnull =
        try box u.Symbol.Assembly.SimpleName with _ -> null
    let fullName : objnull =
        // `FSharpEntity.TryFullName` is `None` for a type-abbreviation entity
        // (`option`, `int`, a library's `type IntId = int`), so `FullName`
        // throws — but the use is real and the sema side now resolves it (to
        // the abbreviation's marker), so the oracle must name it or every
        // such resolution reads as unconfirmed. Reconstruct the logical FQN
        // the same way `renderAbbreviationTargetLogical` names abbreviation
        // tycons: access path + logical name, backtick arity stripped (the
        // sema side's `entity_full_name` carries no arity suffix).
        try
            box u.Symbol.FullName
        with _ ->
            match u.Symbol with
            | :? FSharpEntity as e when e.IsFSharpAbbreviation ->
                let logical =
                    match e.LogicalName.LastIndexOf '`' with
                    | -1 -> e.LogicalName
                    | i -> e.LogicalName.Substring(0, i)
                match e.AccessPath with
                | "" | "global" -> box logical
                | path -> box (path + "." + logical)
            | _ -> null
    // FCS reports an F# *module*'s `FullName` as the bare display name — `Seq`,
    // not `Microsoft.FSharp.Collections.Seq` (its `TryFullName` carries the
    // compiled `SeqModule` name instead, which no consumer resolves to). An
    // unqualified name cannot witness *which* symbol was bound, so qualify it
    // from the entity's own `AccessPath` when there is one; every already-dotted
    // name is left exactly as FCS gave it.
    let qualifiedFullName : objnull =
        match fullName with
        | :? string as name when not (name.Contains ".") ->
            match u.Symbol with
            | :? FSharpEntity as e ->
                (try
                    match e.AccessPath with
                    | "" | "global" -> fullName
                    | path -> box (path + "." + name)
                 with _ -> fullName)
            | _ -> fullName
        | _ -> fullName
    // One `(namespace, name)` can hold a type AND its companion module, and
    // both render the same `FullName` — so a consumer diffing name resolution
    // cannot tell from the name alone *which* of them a use bound. Emit the
    // entity's kind and generic arity beside it: they are the only fields that
    // witness that choice, and without them a wrong pick reads as agreement
    // (codex review of the companion-head sweep).
    let symbolKind : objnull =
        match u.Symbol with
        | :? FSharpEntity as e ->
            (try
                if e.IsNamespace then box "namespace"
                elif e.IsFSharpModule then box "module"
                else box "type"
             with _ -> null)
        | :? FSharpMemberOrFunctionOrValue -> box "member"
        | :? FSharpUnionCase -> box "unioncase"
        | :? FSharpField -> box "field"
        | :? FSharpActivePatternCase -> box "activepatterncase"
        | :? FSharpGenericParameter -> box "genericparameter"
        | _ -> null
    let genericArity : objnull =
        match u.Symbol with
        | :? FSharpEntity as e -> (try box e.GenericParameters.Count with _ -> null)
        | _ -> null
    // The entity a member/field/case hangs off, named **structurally**.
    //
    // `FullName` above is a *rendering*: `SymbolHelpers.FullNameOfItem` prints
    // the enclosing type through `NicePrint`, so it arrives decorated with type
    // arguments — `Holder<_>.Value`, `ImmutableArray<(int -> string)>.Empty`,
    // `ImmutableArray<Probe.A,B>.Empty` (that last one is *one* argument whose
    // type is named ``A,B``, with the quoting dropped). A consumer that needs
    // the enclosing type's identity and arity cannot recover them from that
    // string: the arguments carry commas that are not separators and `>`s that
    // do not close the list. So emit the two facts directly — the declaring
    // entity's own full name and its type-parameter count — and leave the
    // rendering to be read by humans.
    let declaringEntity : FSharpEntity option =
        try
            match u.Symbol with
            | :? FSharpMemberOrFunctionOrValue as m -> m.DeclaringEntity
            | :? FSharpField as f -> f.DeclaringEntity
            | :? FSharpUnionCase as c -> Some c.DeclaringEntity
            | :? FSharpEntity as e -> e.DeclaringEntity
            | _ -> None
        with _ ->
            None
    // Emitted as a **path of segments**, not a dotted string. A compiled name
    // may itself contain a dot — `[<CompiledName "Clr.Holder">] type H<'T>`
    // declares its cases in `Renamed.Clr.Holder`, one metadata identifier —
    // so a consumer that split on dots would read one entity as two. Each
    // segment carries the entity's *compiled* name and its own generic-parameter
    // count (cumulative through nesting, as ECMA-335 declares them), which is
    // the domain a metadata reader is already in; the enclosing namespace rides
    // alongside, since it is what pins the path to a place rather than to a
    // shape.
    let rec declaringSegments (e: FSharpEntity) : FSharpEntity list =
        match (try e.DeclaringEntity with _ -> None) with
        | Some parent when not (try parent.IsNamespace with _ -> true) ->
            declaringSegments parent @ [ e ]
        | Some _
        | None -> [ e ]
    let declaringPath : objnull =
        match declaringEntity with
        | None -> null
        | Some e ->
            try
                declaringSegments e
                |> List.map (fun segment ->
                    {| Name = segment.CompiledName
                       Arity = segment.GenericParameters.Count |})
                |> List.toArray
                |> box
            with _ ->
                null
    /// The namespace the path's outermost segment sits in, `null` for the
    /// **root** one.
    ///
    /// `FSharpEntity.Namespace` rather than `AccessPath`: the latter renders the
    /// root as the string `global`, which a namespace *called* ``global`` also
    /// renders as, so a root declaration and a `global.…` one would arrive
    /// indistinguishable. `Namespace` is `None` only for the root (and only ever
    /// `Some` when every access-path component is a namespace, which the
    /// outermost segment's are by construction).
    let declaringNamespace : objnull =
        match declaringEntity with
        | None -> null
        | Some e ->
            try
                let outermost = List.head (declaringSegments e)
                match outermost.Namespace with
                | None -> null
                | Some path -> box path
            with _ ->
                null
    // A constructor use names its *type*: FCS reports the display name of the
    // type for it, so composing "declaring entity plus symbol name" would name
    // `Dictionary.Enumerator.Enumerator` for `Dictionary<_,_>.Enumerator()`.
    // Reported rather than guessed at from the spelling.
    // Always a JSON boolean, never `null`: the consumers deserialise it as a
    // `bool`, and a null would fail the *whole* dump's parse — turning one
    // unreadable symbol into a skipped project. `false` on failure is the
    // fail-closed answer: a constructor read as an ordinary member composes a
    // name that matches nothing, so the site stays a divergence.
    let isConstructor : bool =
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m -> (try m.IsConstructor with _ -> false)
        | _ -> false
    // The name FCS's name environment keys a value by: an operator's
    // *compiled* name (`op_Addition` for `(+)`, whose `DisplayName` is the
    // rendering `(+)`). It is the domain a resolver's own keys live in, so a
    // consumer can compare an operator without reversing the rendering.
    // `null` for anything but a value/member, or when the accessor throws.
    let logicalName : objnull =
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m ->
            (try box m.LogicalName with _ -> null)
        | _ -> null
    {| Assembly = assemblyName
       FullName = qualifiedFullName
       SymbolKind = symbolKind
       GenericArity = genericArity
       DeclaringPath = declaringPath
       DeclaringNamespace = declaringNamespace
       IsConstructor = isConstructor
       LogicalName = logicalName |}

/// Whether `s` is a symbol the whole-list check compares, or a constructor
/// of one: a type (an abbreviation included), a union case, a module's value
/// or function, or a constructor. A value is a module's exactly when
/// `uses-project` gives it the kind `module` (not a member, extension
/// members included, and `IsModuleValueOrMember`), which is what the check
/// compares. Where FCS throws, so does this, rather than leave a declaration
/// unnumbered.
let private isNumberedDeclaration (s: FSharpSymbol) =
    match s with
    | :? FSharpEntity as e -> not e.IsNamespace && not e.IsFSharpModule
    | :? FSharpUnionCase -> true
    | :? FSharpMemberOrFunctionOrValue as v ->
        v.IsConstructor || (not v.IsMember && v.IsModuleValueOrMember)
    | _ -> false

/// The names by which a declaration `s` could be meant: its own, and for a
/// constructor its type's.
let private lookupNames (s: FSharpSymbol) : string list =
    let typeName =
        try
            match s with
            | :? FSharpMemberOrFunctionOrValue as v when v.IsConstructor ->
                v.DeclaringEntity |> Option.map (fun e -> e.DisplayName)
            | _ -> None
        with _ ->
            None
    let logicalName =
        match s with
        | :? FSharpMemberOrFunctionOrValue as v -> Some v.LogicalName
        | :? FSharpEntity as e -> Some e.LogicalName
        | :? FSharpUnionCase as c -> Some c.Name
        | _ -> None
    List.distinct (s.DisplayName :: Option.toList logicalName @ Option.toList typeName)

/// Whether `s` may equal a declaration none of whose names it has: a
/// constructor (called through an abbreviation, `B 2` after `type B = A`
/// and `type A = T`, it equals `B`) or an abbreviation. Those are compared
/// with every numbered type and constructor. A symbol FCS can't classify
/// is too.
let private mayEqualAnotherName (s: FSharpSymbol) =
    try
        match s with
        | :? FSharpMemberOrFunctionOrValue as v -> v.IsConstructor
        | :? FSharpEntity as e -> e.IsFSharpAbbreviation
        | _ -> false
    with _ ->
        true

/// Whether the numbered declaration `s` is a type or a constructor.
let private isTypeOrConstructor (s: FSharpSymbol) =
    match s with
    | :? FSharpEntity -> true
    | :? FSharpMemberOrFunctionOrValue as v -> v.IsConstructor
    | _ -> false

/// A numbering of the declarations one project check holds that the
/// whole-list check compares ([`isNumberedDeclaration`]), by F#'s own equality
/// (`IsEffectivelySameAs`, by which `GetUsesOfSymbol` filters). The
/// declarations in `uses` are numbered from 1 in order, a declaration equal
/// to one already numbered taking its numbers. The result gives a symbol the
/// numbers of the declarations it equals among those that could be meant by
/// one of its names ([`lookupNames`]), or, for a constructor or an
/// abbreviation ([`mayEqualAnotherName`]), among every numbered type and
/// constructor; a local, a parameter or a member gets none. F#'s equality isn't transitive (a constructor group equals both its
/// type and the constructor's own value, which don't equal each other), so
/// a symbol can equal two numbered declarations, and then it has both
/// numbers. Each request makes its own numbering, so a resident child
/// answers as a fresh one does.
let private symbolNumbering (uses: FSharpSymbolUse[]) : FSharpSymbol -> int list =
    let byName = System.Collections.Generic.Dictionary<string, ResizeArray<FSharpSymbol * int>>()
    let typesAndConstructors = ResizeArray<FSharpSymbol * int>()
    let candidates (s: FSharpSymbol) =
        if mayEqualAnotherName s then
            List.ofSeq typesAndConstructors
        else
            lookupNames s
            |> List.collect (fun name ->
                match byName.TryGetValue name with
                | true, declared -> List.ofSeq declared
                | false, _ -> [])
    let numbersOf (s: FSharpSymbol) =
        candidates s
        |> List.filter (fun (d, _) -> d.IsEffectivelySameAs s)
        |> List.map snd
        |> List.distinct
        |> List.sort
    let mutable last = 0
    for u in uses do
        if u.IsFromDefinition && isNumberedDeclaration u.Symbol && List.isEmpty (numbersOf u.Symbol) then
            last <- last + 1
            if isTypeOrConstructor u.Symbol then
                typesAndConstructors.Add(u.Symbol, last)
            for name in lookupNames u.Symbol do
                match byName.TryGetValue name with
                | true, declared -> declared.Add(u.Symbol, last)
                | false, _ -> byName.[name] <- ResizeArray [ (u.Symbol, last) ]
    numbersOf

/// [`symbolNumbering`] computed without its lookup by name: every
/// declaration it numbers is compared with every other, and with the symbol
/// asked about. Quadratic, for testing the numbering.
let private pairwiseSymbolNumbering (uses: FSharpSymbolUse[]) : FSharpSymbol -> int list =
    let declared = ResizeArray<FSharpSymbol * int>()
    let numbersOf (s: FSharpSymbol) =
        declared
        |> Seq.filter (fun (d, _) -> d.IsEffectivelySameAs s)
        |> Seq.map snd
        |> Seq.distinct
        |> Seq.sort
        |> List.ofSeq
    let mutable last = 0
    for u in uses do
        if u.IsFromDefinition && isNumberedDeclaration u.Symbol && List.isEmpty (numbersOf u.Symbol) then
            last <- last + 1
            declared.Add(u.Symbol, last)
    numbersOf

/// One record of `symbol-numbers-check`: a use, and the numbers
/// [`symbolNumbering`] and [`pairwiseSymbolNumbering`] give its symbol.
let private symbolNumbersCheckUse (uses: FSharpSymbolUse[]) =
    let byName = symbolNumbering uses
    let pairwise = pairwiseSymbolNumbering uses
    fun (u: FSharpSymbolUse) ->
        {| SymbolName = u.Symbol.DisplayName
           Range = u.Range
           Numbers = byName u.Symbol
           Pairwise = pairwise u.Symbol |}

/// Normalise one symbol use to the JSON shape the sema differential consumes:
/// the symbol's display name, the use range, whether it is the defining
/// occurrence, the declaration range (`null` for an out-of-any-file symbol),
/// and — for resolving into referenced assemblies — the declaring assembly's
/// simple name and the symbol's full name (`null` when FCS cannot produce
/// them). The latter two let the consumer match an assembly resolution without
/// a usable in-file declaration range.
let private projectSymbolUse (u: FSharpSymbolUse) =
    let declRange : objnull =
        match u.Symbol.DeclarationLocation with
        | Some r -> box r
        | None -> null
    let identity = symbolIdentity u
    // Whether the compiler *made* this value rather than the author writing it.
    // A destructuring parameter pattern (`let inline toUnit FakeUnit.FakeUnit =
    // ()`) gives the parameter a synthetic `_arg1`, whose use spans the pattern
    // — the same span as the union case the pattern matches. A consumer keyed on
    // spans sees two answers for one site and cannot tell which is the author's
    // without this.
    let isCompilerGenerated : bool =
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m -> (try m.IsCompilerGenerated with _ -> false)
        | _ -> false
    // What a hover on this use could show as the symbol's type, and where the
    // symbol lives: present for a value — a local or parameter, a module-level
    // value or function, a member — and for a field, `null` for anything else
    // (an entity, a union case, an active-pattern case, a type parameter),
    // which has no value type to show.
    //
    // `TypeCanon` is the symbol's *own* type, not its type at this use: a
    // generic value's use records the value itself, so a generic function reads
    // `('a -> 'b) -> …` everywhere it is used, which is what a hover that shows
    // the binder's type shows. In the canonical currency the inference
    // differentials share ([`renderTypeCanonical`]); `null` where it throws.
    //
    // `Kind` is checked in this order because a member is also
    // `IsModuleValueOrMember`: `member`, then `module` (a module-level `let`),
    // then `local` (a parameter, a pattern binder, a local `let`).
    let value : objnull =
        let canon (t: unit -> FSharpType) : objnull =
            try box (renderTypeCanonical (t ())) with _ -> null
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m ->
            let kind : objnull =
                try
                    if m.IsMember then box "member"
                    elif m.IsModuleValueOrMember then box "module"
                    else box "local"
                with _ ->
                    null
            box {| Kind = kind; TypeCanon = canon (fun () -> m.FullType) |}
        | :? FSharpField as f -> box {| Kind = box "field"; TypeCanon = canon (fun () -> f.FieldType) |}
        | _ -> null
    // The documentation signature of a value or member
    // (`M:System.String.Substring(System.Int32)`): what tells apart two
    // overloads of one name that differ in their parameter types, though not
    // two that differ only in their return type (`op_Explicit`), since it
    // encodes none. `null` for any other symbol, where FCS gives none
    // (empty), and where reading it throws.
    let xmlDocSig : objnull =
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m ->
            try
                let signature = m.XmlDocSig
                if String.IsNullOrEmpty signature then null else box signature
            with _ ->
                null
        | _ -> null
    {| SymbolName = u.Symbol.DisplayName
       LogicalName = identity.LogicalName
       XmlDocSig = xmlDocSig
       Value = value
       Range = u.Range
       IsFromDefinition = u.IsFromDefinition
       DeclRange = declRange
       Assembly = identity.Assembly
       FullName = identity.FullName
       SymbolKind = identity.SymbolKind
       GenericArity = identity.GenericArity
       DeclaringPath = identity.DeclaringPath
       DeclaringNamespace = identity.DeclaringNamespace
       IsConstructor = identity.IsConstructor
       IsCompilerGenerated = isCompilerGenerated |}

let private projectDiagnostic (d: FSharp.Compiler.Diagnostics.FSharpDiagnostic) =
    {| Severity = d.Severity.ToString()
       Message = d.Message
       ErrorNumber = d.ErrorNumber
       Range = d.Range |}

/// Classify one symbol use for the *bucket census* (the Phase-3 scoping
/// measurement, `crates/sema/tests/uses_census.rs`). Emits the FCS facts that
/// determine *what machinery* a resolver needs to resolve this use — the symbol
/// category plus the member / instance / extension / overload flags — and lets
/// the Rust analyser bucket them (lexical / shallow-inference / hard-pile).
///
/// Every field read is guarded: `GetAllUsesOfAllSymbolsInFile` on a
/// partially-erroring file (the common case when a corpus file is checked in
/// isolation, with no siblings) can return symbols whose property accessors
/// throw. `IsOverloaded` is computed structurally — does the declaring entity
/// hold more than one member of this logical name — so it reflects the *symbol*,
/// not the use site, and stays meaningful even when cross-file context is
/// missing.
let private projectSymbolUseCensus (u: FSharpSymbolUse) =
    let sym = u.Symbol
    let mfv =
        match sym with
        | :? FSharpMemberOrFunctionOrValue as m -> Some m
        | _ -> None
    let ent =
        match sym with
        | :? FSharpEntity as e -> Some e
        | _ -> None
    let cls =
        match sym with
        | :? FSharpMemberOrFunctionOrValue -> "Mfv"
        | :? FSharpEntity -> "Entity"
        | :? FSharpField -> "Field"
        | :? FSharpUnionCase -> "UnionCase"
        | :? FSharpActivePatternCase -> "ActivePatternCase"
        | :? FSharpGenericParameter -> "GenericParameter"
        | :? FSharpParameter -> "Parameter"
        | _ -> "Other"
    let mb (f: FSharpMemberOrFunctionOrValue -> bool) =
        match mfv with
        | Some m -> (try f m with _ -> false)
        | None -> false
    let isOverloaded =
        match mfv with
        | Some m ->
            try
                if m.IsMember then
                    match m.DeclaringEntity with
                    | Some e ->
                        let nm = m.LogicalName
                        let count =
                            e.MembersFunctionsAndValues
                            |> Seq.filter (fun x -> (try x.LogicalName = nm with _ -> false))
                            |> Seq.length
                        count > 1
                    | None -> false
                else
                    false
            with _ ->
                false
        | None -> false
    // Carry the use range and (in-file-or-not) declaration range too — the
    // census proper buckets by *machinery* and ignores them, but the
    // resolution corpus-diff (`crates/sema/tests/resolve_corpus_diff.rs`) needs
    // them to check *which binder* our resolver points at. Same shape and
    // boxing as `projectSymbolUse` (a `range` carries its `File`, so the Rust
    // side tells an in-file declaration from a referenced-assembly one).
    let declRange : objnull =
        match u.Symbol.DeclarationLocation with
        | Some r -> box r
        | None -> null
    {| SymbolName = u.Symbol.DisplayName
       Range = u.Range
       DeclRange = declRange
       IsFromDefinition = u.IsFromDefinition
       Class = cls
       IsMember = mb (fun m -> m.IsMember)
       IsInstance = mb (fun m -> m.IsInstanceMember)
       IsExtension = mb (fun m -> m.IsExtensionMember)
       // A C#-style extension method's *declaration*: FCS reserves
       // `IsExtensionMember` for an F# augmentation's (and for a use that
       // resolved as an extension), so a `[<Extension>] static member`'s own
       // record says so only through its attribute.
       IsCSharpExtension = mb isCSharpExtensionMethod
       IsProperty = mb (fun m -> m.IsProperty)
       IsConstructor = mb (fun m -> m.IsConstructor)
       IsModuleValueOrMember = mb (fun m -> m.IsModuleValueOrMember)
       IsValue = mb (fun m -> m.IsValue)
       IsActivePattern = mb (fun m -> m.IsActivePattern)
       IsCompilerGenerated = mb (fun m -> m.IsCompilerGenerated)
       IsFunction =
        (match mfv with
         | Some m -> (try m.CurriedParameterGroups.Count > 0 with _ -> false)
         | None -> false)
       IsOverloaded = isOverloaded
       IsNamespace =
        (match ent with
         | Some e -> (try e.IsNamespace with _ -> false)
         | None -> false)
       IsModule =
        (match ent with
         | Some e -> (try e.IsFSharpModule with _ -> false)
         | None -> false)
       // Which declaration a use outside the checked file binds, so the
       // resolution sweep can grade an answer into a referenced assembly as it
       // grades one into the file.
       Identity = symbolIdentity u |}

/// Dump every symbol use FCS records for a single file, as the oracle for
/// the `sema` name resolver. Per use we emit `{ SymbolName, Range,
/// IsFromDefinition, DeclRange, Assembly, FullName }`, where `DeclRange` is the
/// symbol's declaration location (`null` when the symbol declares outside any
/// file, e.g. a compiler-intrinsic) and `Assembly`/`FullName` identify a
/// referenced-assembly symbol. The `range`s carry their `File`, so the
/// consumer can tell an in-file declaration from a referenced-assembly one.
let private dumpUses (absolute: string) =
    let text = readRegularText absolute
    let sourceText = SourceText.ofString text
    let checker = liveChecker (FSharpChecker.Create())

    // Resolve options as for a single-file script: this pulls the SDK
    // references (FSharp.Core, the runtime) without an .fsproj, so the file
    // actually type-checks and name resolution runs. The parser subset under
    // test is a subset of what scripts accept, so resolution of *in-file*
    // binders is unaffected by script mode; any use FCS resolves into an
    // implicit open or a referenced assembly is out of this slice's scope and
    // the Stage C consumer is permitted to leave it `Deferred`.
    let opts0, scriptDiags =
        scriptOptions checker absolute sourceText [||]

    // Append any fixture references (`BORZOI_FCS_EXTRA_REFS`) so a snippet
    // can reference a test assembly's types.
    let opts =
        { opts0 with
            OtherOptions = Array.append opts0.OtherOptions (extraRefArgs ()) }

    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "
        failwithf "fcs-dump uses: script resolution failed: %s" summary

    let _parseResults, checkAnswer =
        checker.ParseAndCheckFileInProject(absolute, 0, sourceText, opts, userOpName = "fcs-dump-uses")
        |> Async.RunSynchronously

    let checkResults =
        match checkAnswer with
        | FSharpCheckFileAnswer.Succeeded r -> r
        | FSharpCheckFileAnswer.Aborted -> failwith "fcs-dump uses: type-check aborted"

    let uses =
        checkResults.GetAllUsesOfAllSymbolsInFile()
        |> Seq.map projectSymbolUse
        |> Seq.toArray

    let payload = {| Uses = uses |}
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// Dump FCS's tooltip for every value, function or member use in a single file:
/// the hover-signature oracle. Each record is the use's range and the
/// `MainDescription` of each tooltip element FCS shows there — the signature
/// line an editor renders (`val map: mapping: ('T -> 'U) -> list: 'T list -> 'U
/// list`), as the concatenated text of its tagged runs. The tooltip is asked for
/// at the end of the use's range, with the use's source text as the dotted name
/// FCS looks up, which is how an editor asks for it.
let private dumpTooltips (absolute: string) =
    let text = readRegularText absolute
    let sourceText = SourceText.ofString text
    let lines = text.Split('\n')
    let checker = liveChecker (FSharpChecker.Create())

    let opts0, scriptDiags =
        scriptOptions checker absolute sourceText [||]

    let opts =
        { opts0 with
            OtherOptions = Array.append opts0.OtherOptions (extraRefArgs ()) }

    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "
        failwithf "fcs-dump tooltips: script resolution failed: %s" summary

    let _parseResults, checkAnswer =
        checker.ParseAndCheckFileInProject(absolute, 0, sourceText, opts, userOpName = "fcs-dump-tooltips")
        |> Async.RunSynchronously

    let checkResults =
        match checkAnswer with
        | FSharpCheckFileAnswer.Succeeded r -> r
        | FSharpCheckFileAnswer.Aborted -> failwith "fcs-dump tooltips: type-check aborted"

    let describe (FSharp.Compiler.EditorServices.ToolTipText elements) =
        [| for element in elements do
               match element with
               | FSharp.Compiler.EditorServices.ToolTipElement.Group items ->
                   for item in items do
                       yield item.MainDescription.Parts |> Array.map (fun t -> t.Text) |> String.concat ""
               | FSharp.Compiler.EditorServices.ToolTipElement.CompositionError message -> yield "<error> " + message
               | FSharp.Compiler.EditorServices.ToolTipElement.None -> () |]

    let tips =
        checkResults.GetAllUsesOfAllSymbolsInFile()
        |> Seq.filter (fun u -> u.Symbol :? FSharpMemberOrFunctionOrValue)
        |> Seq.filter (fun u -> u.Range.StartLine = u.Range.EndLine)
        |> Seq.map (fun u ->
            let r = u.Range
            let lineText = lines.[r.StartLine - 1].TrimEnd('\r')
            let written = lineText.Substring(r.StartColumn, r.EndColumn - r.StartColumn)
            let names = written.Split('.') |> Array.map (fun s -> s.Trim()) |> Array.toList
            let tip =
                checkResults.GetToolTip(r.EndLine, r.EndColumn, lineText, names, FSharpTokenTag.Identifier)
            {| Range = r
               IsFromDefinition = u.IsFromDefinition
               Descriptions = describe tip |})
        |> Seq.toArray

    let errors =
        checkResults.Diagnostics
        |> Array.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
        |> Array.map (fun d ->
            {| Line = d.StartLine
               Code = d.ErrorNumber
               Message = d.Message |})
    let payload = {| Tooltips = tips; Errors = errors |}
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

// ============================================================================
// Attribute-resolution dump (EX-3 §2(d) attribute-resolution oracle)
// ============================================================================

/// Chase a type-abbreviation chain to its terminal (non-abbreviation) entity.
/// `None` — never an intermediate abbreviation — when there is no terminal to
/// report: the chain is opaque to the symbols API (an abbreviation of a
/// non-nominal type, a property read that throws — including
/// `IsFSharpAbbreviation` itself, whose failure means we cannot even tell
/// whether the chain has ended) or longer than `fuel` (a bound so a
/// pathological chain cannot hang the oracle). A consumer keys decisions on
/// the terminal, so an unfinished chase must decline loudly rather than lie.
let rec private chaseAbbreviation (fuel: int) (e: FSharpEntity) : FSharpEntity option =
    let isAbbreviation =
        try
            Some e.IsFSharpAbbreviation
        with _ ->
            None

    match isAbbreviation with
    | None -> None
    | Some false -> Some e
    | Some true ->
        if fuel = 0 then
            None
        else
            let target =
                try
                    let t = e.AbbreviatedType
                    if t.HasTypeDefinition then Some t.TypeDefinition else None
                with _ ->
                    None

            match target with
            | Some t -> chaseAbbreviation (fuel - 1) t
            | None -> None

/// Every syntactic attribute-name range in the parse tree, collected by a
/// generic structural walk over the `ParsedInput` object graph (unions,
/// records, tuples, and sequences reach every `SynAttribute`; the dozens of
/// attribute-bearing syntactic positions — modules, types, members, bindings,
/// parameters, union cases, `[<assembly: …>]` targets — are enumerated by the
/// type structure itself, not by hand). The name-resolution sink alone cannot
/// identify attributes: `TcNameOfExpr` resolves a type argument of `nameof`
/// with the same `ItemOccurrence.UseInAttribute`, so `dumpAttrs` intersects
/// the sink records with these syntactic ranges.
let private collectAttributeNameRanges (parsed: ParsedInput) =
    let found = System.Collections.Generic.HashSet<range>()
    let bindings = BindingFlags.Public ||| BindingFlags.NonPublic

    let rec walk (o: objnull) =
        match o with
        // `None` is represented as `null`, as are genuinely-null fields.
        | null -> ()
        | :? SynAttribute as attr -> found.Add attr.TypeName.Range |> ignore
        // Leaves the structural walk must not descend into: a `string` is an
        // `IEnumerable` of chars, and ranges/positions carry nothing below.
        | :? string
        | :? range
        | :? pos -> ()
        | o ->
            let t = o.GetType()

            if t.IsPrimitive || t.IsEnum then
                ()
            elif FSharpType.IsUnion(t, bindings) then
                FSharpValue.GetUnionFields(o, t, bindings) |> snd |> Array.iter walk
            elif FSharpType.IsRecord(t, bindings) then
                FSharpValue.GetRecordFields(o, bindings) |> Array.iter walk
            elif FSharpType.IsTuple t then
                FSharpValue.GetTupleFields o |> Array.iter walk
            else
                match o with
                | :? System.Collections.IEnumerable as xs ->
                    for x in xs do
                        walk x
                // Any other class (an `Ident`, an `XmlDoc`) cannot contain a
                // `SynAttribute` below it.
                | _ -> ()

    walk (box parsed)
    found

/// Normalise one attribute-type resolution — an `ItemOccurrence.UseInAttribute`
/// entity use at a syntactic attribute-name range — to the JSON shape the
/// attribute differential consumes. The range is the *written* attribute name
/// (FCS's synthesized `…Attribute` suffix candidate reuses the written ident's
/// range); `Assembly`/`FullName` identify the entity the name resolved to, and
/// `TargetAssembly`/`TargetFullName` the terminal entity after chasing a
/// type-abbreviation chain — the currency for recognising
/// `type MyExt = ExtensionAttribute` aliases. The `Target*` fields equal
/// `Assembly`/`FullName` when the resolution is not an abbreviation, and are
/// `null` when no terminal is available (an opaque or over-long chain, see
/// [`chaseAbbreviation`]) — a consumer must read `null` as unknowable, never
/// as "not an attribute of interest".
let private attrUse (u: FSharpSymbolUse) (e: FSharpEntity) =
    // The resolved entity's declaration range, `null` when it declares outside
    // any file — same shape and purpose as `projectSymbolUse`'s: an *in-file*
    // attribute type (a project-declared `type MyExtAttribute = …`) has no
    // referenced-assembly identity to match on, so the differential compares
    // the declaration site instead.
    let declRange: objnull =
        match u.Symbol.DeclarationLocation with
        | Some r -> box r
        | None -> null

    let assemblyName: objnull =
        try
            box e.Assembly.SimpleName
        with _ ->
            null

    let fullName: objnull =
        try
            box e.FullName
        with _ ->
            null

    let terminal = chaseAbbreviation 1024 e

    let targetAssembly: objnull =
        match terminal with
        | Some t ->
            try
                box t.Assembly.SimpleName
            with _ ->
                null
        | None -> null

    let targetFullName: objnull =
        match terminal with
        | Some t ->
            try
                box t.FullName
            with _ ->
                null
        | None -> null

    {| SymbolName = e.DisplayName
       Range = u.Range
       DeclRange = declRange
       Assembly = assemblyName
       FullName = fullName
       TargetAssembly = targetAssembly
       TargetFullName = targetFullName
       // `true` when FCS legitimately sank DISTINCT entities at this range —
       // e.g. an attribute on a type parameter (`type R<[<Literal>] 'T>`)
       // records both the built-in special attribute and a same-named local.
       // The oracle then names neither: the record marks the range as an
       // attribute with NO claim about its target, so a differential can
       // neither confirm nor refute a commitment there.
       Ambiguous = false |}

/// The deduped, source-ordered attribute records of one checked file — the
/// shared projection behind [`dumpAttrs`] and [`dumpAttrsBatchCore`]; see
/// [`dumpAttrs`] for the full contract (the syntactic-range intersection, the
/// ctor filter, the speculative-pass collapse, the loud ambiguity failure).
let private collectAttrRecords (parsed: ParsedInput) (checkResults: FSharpCheckFileResults) =
    let attrNameRanges = collectAttributeNameRanges parsed

    checkResults.GetAllUsesOfAllSymbolsInFile()
    |> Seq.filter (fun u -> u.IsFromAttribute && attrNameRanges.Contains u.Range)
    |> Seq.choose (fun u ->
        match u.Symbol with
        | :? FSharpEntity as e -> Some(u, e)
        | _ -> None)
    |> Seq.toArray
    |> Array.groupBy (fun (u, _) -> u.Range)
    |> Array.map (fun (range, group) ->
        let rendered = group |> Array.map (fun (u, e) -> attrUse u e) |> Array.distinct

        match rendered with
        | [| one |] -> one
        | several ->
            // Distinct entities at one range is a real FCS shape: an
            // attribute on a type parameter records both the built-in
            // special attribute and a same-named local. Emit an
            // `Ambiguous` no-claim record rather than aborting the dump —
            // see the field's doc on [`attrUse`].
            {| several.[0] with
                DeclRange = (null: objnull)
                Assembly = (null: objnull)
                FullName = (null: objnull)
                TargetAssembly = (null: objnull)
                TargetFullName = (null: objnull)
                Ambiguous = true |})
    |> Array.sortBy (fun r -> r.Range.StartLine, r.Range.StartColumn)

/// Dump the type each written attribute resolved to, as the oracle for the
/// sema attribute-resolution differential (EX-3 §2(d)). FCS resolves an
/// attribute in `ResolveAttributeType` — the written last segment with the
/// `Attribute` suffix appended is tried first, then the name as written,
/// through the general `ResolveTypeLongIdent` — and records the winning
/// entity to the sink as an `ItemOccurrence.UseInAttribute` use at the
/// written name's range. This op projects exactly those records out of
/// `GetAllUsesOfAllSymbolsInFile`:
///
/// - the occurrence alone is not enough — `TcNameOfExpr` resolves a type
///   argument of `nameof` with the same occurrence — so the records are also
///   intersected with the parse tree's syntactic attribute-name ranges
///   ([`collectAttributeNameRanges`]);
/// - each attribute *also* records its constructor at the last segment's
///   range as a plain `Use`; the `IsFromAttribute` + entity filter drops it;
/// - an attribute FCS cannot resolve sinks nothing (decline by absence), so
///   `Errors` (every `Severity=Error` diagnostic) is emitted alongside to let
///   a consumer distinguish a clean "no attributes" from a failed check;
/// - the file's own module/namespace attributes are checked speculatively
///   (`TcAttributesCanFail`) before the real pass and both sink; identical
///   re-records are collapsed, and two *different* resolutions at one range
///   fail loudly — an ambiguous oracle is worse than none.
let private dumpAttrs (absolute: string) =
    let text = readRegularText absolute
    let sourceText = SourceText.ofString text
    let checker = liveChecker (FSharpChecker.Create())

    // Script-mode options, exactly as `dumpUses`: SDK references without an
    // .fsproj, plus any fixture references from `BORZOI_FCS_EXTRA_REFS`.
    let opts0, scriptDiags =
        scriptOptions checker absolute sourceText [||]

    let opts =
        { opts0 with
            OtherOptions = Array.append opts0.OtherOptions (extraRefArgs ()) }

    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)

    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "

        failwithf "fcs-dump attrs: script resolution failed: %s" summary

    let parseResults, checkAnswer =
        checker.ParseAndCheckFileInProject(absolute, 0, sourceText, opts, userOpName = "fcs-dump-attrs")
        |> Async.RunSynchronously

    let checkResults =
        match checkAnswer with
        | FSharpCheckFileAnswer.Succeeded r -> r
        | FSharpCheckFileAnswer.Aborted -> failwith "fcs-dump attrs: type-check aborted"

    let attrs = collectAttrRecords parseResults.ParseTree checkResults

    let errors =
        checkResults.Diagnostics
        |> Array.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
        |> Array.map (fun d ->
            {| Line = d.StartLine
               Code = d.ErrorNumber
               Message = d.Message |})

    let payload = {| Attrs = attrs; Errors = errors |}
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// The directory whose SDK resolution is the same as `dir`'s, chosen so that
/// unrelated project directories share one.
///
/// Script resolution (`GetProjectOptionsFromScript` with `useSdkRefs`) picks
/// its SDK by running `dotnet --version` with the script's directory as the
/// working directory, and FCS caches the answer per directory string
/// (`FxResolver`'s `desiredDotNetSdkVersionForDirectoryCache`). Each fresh
/// directory therefore costs a `dotnet` process: two-thirds of a small
/// `uses-project-batch` request, whose callers give every project its own
/// temporary directory.
///
/// `dotnet --version` reads the directory only through the SDK resolver's
/// search for `global.json`, which walks upward from the working directory,
/// that is, from the directory's *real* path. If a directory `d` holds no
/// entry named `global.json` and is not itself a link, then `d`'s real path is
/// its parent's real path plus one component, and the search from `d` reaches
/// the parent having found nothing. So `d` and its parent get the same
/// answer. Walking up while that holds ends at the first directory that holds
/// a `global.json`, or is a link, or is the root. A directory that cannot be
/// inspected stops the walk, as does one that does not exist, for which FCS
/// runs `dotnet` in the current directory instead.
let private sdkResolutionDir (dir: string) : string =
    let rec walk (d: DirectoryInfo) =
        let marker = Path.Combine(d.FullName, "global.json")
        let stops =
            try
                not d.Exists
                || File.Exists marker
                || Directory.Exists marker
                || not (isNull d.LinkTarget)
            with _ ->
                true
        match Option.ofObj d.Parent with
        | Some parent when not stops -> walk parent
        | _ -> d.FullName
    walk (DirectoryInfo(Path.GetFullPath dir))

/// Whether every hash directive `text` could hold is one that names no path:
/// each `#` must open its line (after indentation) as `#if`, `#else`,
/// `#endif`, `#nowarn`, `#warnon`, `#light` or `#indent`. A `#` anywhere else,
/// in a string or a flexible type included, answers `false`; that costs only
/// the sharing in [`projectScriptOptions`], never its answer.
let private onlyPathFreeDirectives (text: string) : bool =
    let safe = set [ "if"; "else"; "endif"; "nowarn"; "warnon"; "light"; "indent" ]
    text.Split('\n')
    |> Array.forall (fun line ->
        let trimmed = line.TrimStart()
        match line.IndexOf '#' with
        | -1 -> true
        | first when line.LastIndexOf '#' = first && trimmed.StartsWith "#" ->
            let word =
                trimmed.Substring 1
                |> Seq.takeWhile Char.IsLetter
                |> Seq.toArray
                |> String
            safe.Contains word
        | _ -> false)

/// Where [`projectScriptOptions`] resolves a project whose first file is
/// `firstPath`.
let private sharedScriptPath (firstPath: string) (firstText: string) : string =
    match Option.ofObj (Path.GetDirectoryName firstPath), Option.ofObj (Path.GetFileName firstPath) with
    | Some dir, Some name when onlyPathFreeDirectives firstText -> Path.Combine(sdkResolutionDir dir, name)
    | _ -> firstPath

/// Script resolution of `text` as though it were the file `path`
/// ([`scriptOptions`]).
let private scriptOptionsAs (checker: FSharpChecker) (path: string) (text: string) (otherFlags: string[]) =
    scriptOptions checker path (SourceText.ofString text) otherFlags

/// Script resolution for a project whose first file is `firstPath`, run where
/// it can share FCS's per-directory SDK resolution with other projects
/// ([`sdkResolutionDir`]).
///
/// The script stands in that directory under its own file name. Besides the
/// SDK, the script's directory reaches the result through the `#r`, `#I` and
/// `#load` paths it resolves, so a text with any directive that might name a
/// path ([`onlyPathFreeDirectives`]) resolves in its own directory. It reaches
/// the result through the returned options' `ProjectFileName` and
/// `SourceFiles` too, and through the text of the diagnostics. **Callers must
/// replace both fields**; the diagnostics may name the shared directory.
let private projectScriptResolution
    (checker: FSharpChecker)
    (firstPath: string)
    (firstText: string)
    (otherFlags: string[])
    : ScriptResolution
    =
    scriptResolution checker (sharedScriptPath firstPath firstText) (SourceText.ofString firstText) otherFlags

/// The [`accepted`] [`projectScriptResolution`].
let private projectScriptOptions
    (checker: FSharpChecker)
    (firstPath: string)
    (firstText: string)
    (otherFlags: string[])
    =
    projectScriptResolution checker firstPath firstText otherFlags |> accepted

/// The file name the empty script of [`singleFileOptions`] stands under.
let private sdkScriptName = "fcs-dump-sdk.fsx"

/// The options of a path batch's check of the file `absolute` alone, as the
/// project `projectFile` beside it, or why there are none: the compiler
/// switches of script resolution of an empty script named [`sdkScriptName`]
/// in `absolute`'s SDK-resolution directory ([`sdkResolutionDir`]), which are
/// the SDK's references and flags, plus `BORZOI_FCS_EXTRA_REFS`.
///
/// Made from that directory alone, reading no source, so a batch's answer for
/// one path depends on no other path it was given. `sdkOptions` holds the
/// resolutions this child made, keyed by that directory, which is the one
/// argument of the resolution that varies (the script's name and its empty
/// source are fixed). A resolution depends on the directory and on the SDK
/// pinned there (a `global.json`), never on a request. FCS itself holds the pin it read for each directory for the
/// process's life, as it does for every resident op, so an environment whose
/// pin changes under a running child is outside what any of them answers.
/// Within that, a held resolution is the one a fresh child would make. A
/// failed resolution is not held.
///
/// A check with these options reads nothing a script's `#r`, `#load` or `#I`
/// names, so each path batch refuses a source that holds one
/// ([`refuseReferenceDirectives`]). It reads a source, script or not, as fsc
/// compiles it, with the `EDITING` symbol FCS defines for every check and
/// without `INTERACTIVE`: an `#if INTERACTIVE` branch is inactive, and what it
/// alone declares is unbound.
let private singleFileOptions
    (checker: FSharpChecker)
    (sdkOptions: System.Collections.Generic.Dictionary<string, FSharpProjectOptions>)
    (absolute: string)
    (projectFile: string)
    : Result<FSharpProjectOptions, string> =
    let dir = Option.ofObj (Path.GetDirectoryName absolute) |> Option.defaultValue "."
    let resolutionDir = sdkResolutionDir dir
    let resolved =
        match sdkOptions.TryGetValue resolutionDir with
        | true, held -> Ok held
        | false, _ ->
            let scriptOpts, scriptDiags =
                scriptOptionsAs checker (Path.Combine(resolutionDir, sdkScriptName)) "" [||]
            let blocking =
                scriptDiags
                |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
            if List.isEmpty blocking then
                sdkOptions[resolutionDir] <- scriptOpts
                Ok scriptOpts
            else
                blocking
                |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
                |> String.concat "; "
                |> sprintf "reference resolution failed: %s"
                |> Error
    match resolved with
    | Error message -> Error message
    | Ok scriptOpts ->
        Ok
            { scriptOpts with
                ProjectFileName = Path.Combine(dir, projectFile)
                SourceFiles = [| absolute |]
                OtherOptions =
                    scriptOpts.OtherOptions
                    |> Array.filter (fun o -> o.StartsWith("-") || o.StartsWith("/"))
                    |> fun s -> Array.append s (extraRefArgs ())
                UseScriptResolutionRules = false }

/// The hash directives fsc acts on in a source (`ProcessMetaCommandsFromInput`):
/// in a script, those at the top of the file and at the top of each module
/// or namespace. One in a nested module is ignored (FS0236), and in a source
/// that is not a script each is an error (FS0076) the check reports too.
let private processedHashDirectives (input: ParsedInput) : ParsedHashDirective list =
    let topLevel (SynModuleOrNamespace(decls = decls)) =
        decls
        |> List.choose (fun decl ->
            match decl with
            | SynModuleDecl.HashDirective(directive, _) -> Some directive
            | _ -> None)
    match input with
    | ParsedInput.ImplFile(ParsedImplFileInput(isScript = true; hashDirectives = top; contents = modules)) ->
        top @ List.collect topLevel modules
    | _ -> []

/// The directives by which a script names other code to compile against:
/// `#r` (`#reference`), `#load`, `#I` and `#i`. FCS's project check reads the
/// references and sources its options name and no others, so a project whose
/// build reads one of these is outside what the check describes.
let private sourceReferenceDirectives = set [ "r"; "reference"; "load"; "I"; "i" ]

/// Refuse the source `path`, whose check parsed it as `input`, if it holds a
/// directive in [`sourceReferenceDirectives`] that fsc acts on
/// ([`processedHashDirectives`]): the check reads only the references and
/// sources its options name, and none of what such a directive names.
let private refuseReferenceDirectives (path: string) (input: ParsedInput) =
    match
        processedHashDirectives input
        |> List.tryFind (fun (ParsedHashDirective(ident, _, _)) -> sourceReferenceDirectives.Contains ident)
    with
    | Some(ParsedHashDirective(ident, _, _)) ->
        failwithf "%s holds #%s, which names code the check does not read" path ident
    | None -> ()

/// Tolerant batch sibling of [`dumpAttrs`], for the generative and corpus
/// attribute differentials (one resident child, many snippets — .NET startup
/// paid once). Reads source paths from stdin, one per line; for each,
/// type-checks it in isolation against the SDK reference set
/// ([`singleFileOptions`]) and emits one compact JSON line
/// `{ Path, Ok, Error, Attrs, Errors }` with
/// the same per-attribute shape as `attrs`. Never aborts on a type error —
/// `Errors` carries them, exactly as the single-file op does.
let private dumpAttrsBatchCore () =
    let options = buildOptionsCompact ()
    let checker = liveChecker (FSharpChecker.Create())
    let sdkOptions = System.Collections.Generic.Dictionary<string, FSharpProjectOptions>()

    let mutable line = Console.In.ReadLine()

    while not (isNull line) do
        let path = (Option.ofObj line |> Option.defaultValue "").Trim()

        if path <> "" then
            let absolute = Path.GetFullPath path

            let json =
                try
                    match singleFileOptions checker sdkOptions absolute "fcs-dump-attrs.fsproj" with
                    | Error message ->
                        JsonSerializer.Serialize(
                            {| Path = path
                               Ok = false
                               Error = message
                               Attrs = ([||]: obj[])
                               Errors = ([||]: obj[]) |},
                            options
                        )
                    | Ok projOpts ->
                        let sourceText = SourceText.ofString (readRegularText absolute)

                        let parseResults, checkAnswer =
                            checker.ParseAndCheckFileInProject(
                                absolute, 0, sourceText, projOpts, userOpName = "fcs-dump-attrs-batch")
                            |> Async.RunSynchronously

                        refuseReferenceDirectives absolute parseResults.ParseTree

                        match checkAnswer with
                        | FSharpCheckFileAnswer.Succeeded r ->
                            let attrs = collectAttrRecords parseResults.ParseTree r

                            let errors =
                                r.Diagnostics
                                |> Array.filter (fun d ->
                                    d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
                                |> Array.map (fun d ->
                                    {| Line = d.StartLine
                                       Code = d.ErrorNumber
                                       Message = d.Message |})

                            JsonSerializer.Serialize(
                                {| Path = path
                                   Ok = true
                                   Error = ""
                                   Attrs = attrs
                                   Errors = errors |},
                                options
                            )
                        | FSharpCheckFileAnswer.Aborted ->
                            JsonSerializer.Serialize(
                                {| Path = path
                                   Ok = false
                                   Error = "type-check aborted"
                                   Attrs = ([||]: obj[])
                                   Errors = ([||]: obj[]) |},
                                options
                            )
                with ex ->
                    JsonSerializer.Serialize(
                        {| Path = path
                           Ok = false
                           Error = ex.Message
                           Attrs = ([||]: obj[])
                           Errors = ([||]: obj[]) |},
                        options
                    )

            writeAnswer
                (fun message ->
                    JsonSerializer.Serialize(
                        {| Path = path
                           Ok = false
                           Error = message
                           Attrs = ([||]: obj[])
                           Errors = ([||]: obj[]) |},
                        options
                    ))
                json

        line <- Console.In.ReadLine()

/// Batch attrs driver on a large-stack thread, mirroring [`dumpUsesCensusBatch`]:
/// type-checking a deeply-nested corpus file can overflow the default 1 MB
/// stack and kill the whole batch, so give it 512 MB of headroom.
let private dumpAttrsBatch () =
    let mutable captured: exn option = None

    let worker =
        System.Threading.Thread(
            (fun () ->
                try
                    dumpAttrsBatchCore ()
                with ex ->
                    captured <- Some ex),
            512 * 1024 * 1024
        )

    worker.Start()
    worker.Join()

    match captured with
    | Some ex -> raise ex
    | None -> ()

/// `script-options-batch`: for each absolute path on stdin, the script
/// resolution [`projectScriptResolution`] makes and the one made in the file's own
/// directory, as `{ "ResolvedAs", "Shared", "Direct" }`, each side its
/// `OtherOptions`, its diagnostics' severities and numbers, and whether a mode
/// would answer from it (`Accepted`, [`accepted`]). The test-only oracle for the claim that sharing changes nothing a caller reads.
let private scriptOptionsBatch () =
    let checker = liveChecker (FSharpChecker.Create())
    let compact = buildOptionsCompact ()
    let side (resolution: ScriptResolution) =
        {| OtherOptions = resolution.Options.OtherOptions
           Diagnostics =
            resolution.Diagnostics |> List.map (fun d -> sprintf "%A FS%04d" d.Severity d.ErrorNumber) |> List.toArray
           Accepted = Option.isNone resolution.Refusal |}
    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let path = (Option.ofObj line |> Option.defaultValue "").Trim()
        if path <> "" then
            let path = Path.GetFullPath path
            // One path's failure (a file refused unread) is its own line's,
            // and the batch goes on.
            let response =
                try
                    let text = readRegularText path
                    JsonSerializer.Serialize(
                        {| ResolvedAs = sharedScriptPath path text
                           Shared = side (projectScriptResolution checker path text [||])
                           Direct = side (scriptResolution checker path (SourceText.ofString text) [||]) |},
                        compact
                    )
                with ex ->
                    JsonSerializer.Serialize({| Path = path; Error = ex.Message |}, compact)
            writeAnswer (fun message -> JsonSerializer.Serialize({| Path = path; Error = message |}, compact)) response
        line <- Console.In.ReadLine()

/// Which of a project's sources each file name the check reports is, if any,
/// with each distinct name resolved once: a large project reports hundreds of
/// thousands of uses over a few hundred names. A diagnostic that belongs to no
/// source names `startup`, `unknown` or nothing.
type private CheckedFiles(paths: string[]) =
    let sources = System.Collections.Generic.HashSet<string>(paths)
    let resolved = System.Collections.Generic.Dictionary<string, string option>()

    member _.Of(fileName: string) : string option =
        match resolved.TryGetValue fileName with
        | true, file -> file
        | false, _ ->
            let file =
                if String.IsNullOrEmpty fileName then
                    None
                else
                    let full = Path.GetFullPath fileName
                    if sources.Contains full then Some full else None
            resolved[fileName] <- file
            file

/// Distinguishes the options of one project-check request from every other's
/// (`FSharpProjectOptions.Stamp`).
let mutable private projectCheckRequests = 0L

/// fsc's line-directive token (`lex.fsl`): `#` and optional blanks, or `#line`
/// and blanks, then a line number, then an optional quoted file name, then
/// the end of the line. Matched without backtracking, so a long run of blanks
/// costs linear time.
let private lineDirective =
    System.Text.RegularExpressions.Regex(
        "(#[ \t]*|#line[ \t]+)\\p{Nd}+[ \t]*(@?\"[^\r\n\"]+\")?[ \t]*\r?$",
        System.Text.RegularExpressions.RegexOptions.Multiline
        ||| System.Text.RegularExpressions.RegexOptions.NonBacktracking
    )

/// Whether `text` may hold a line directive (`#line 7 "f.fs"`, `# 7`): text
/// that matches fsc's directive token ([`lineDirective`]), wherever it starts on
/// its line, since FCS honours a directive after other text. Neither FCS
/// lexer entry point reports which match is a directive, and no reading of
/// the line short of the lexer can prove a match is in a comment (`//` also
/// spells operators), so this over-approximates: a directive-shaped match in
/// a comment, a string or an inactive `#if` branch refuses too, which costs
/// only a decline.
let private mayHoldLineDirective (text: string) : bool = lineDirective.IsMatch text

/// A refusal the project-graph oracle's `referenced` op reports in its
/// answer, as `{ Refused: { Cause, Detail } }`, rather than as a
/// `BatchError`. Every other op reports it as a `BatchError` with the same
/// message, so raising it in place of `failwith` changes no other answer.
/// `Cause` is one of the names of `RefusalCause`
/// (`crates/oracle-harness/src/project_graph.rs`), which a test holds this
/// file's causes to.
type private OracleRefusal(cause: string, message: string) =
    inherit Exception(message)
    member _.Cause = cause

/// Refuse a project whose meaning the project check cannot describe as fsc
/// sees it:
///
/// - a source that may hold a line directive ([`mayHoldLineDirective`]). A
///   `#line` changes where fsc reports a range and what `__SOURCE_FILE__` and
///   `__LINE__` are, so the check must apply it, and then a record cannot say
///   which file holds what it reports.
/// - a directive in [`sourceReferenceDirectives`] that fsc acts on
///   ([`processedHashDirectives`]), read from the check's own parse
///   (`parsed`), so one under `#if EDITING` is in no branch it parsed.
let private refuseUndescribedSources (paths: string[]) (textOf: string -> string) (parsed: string -> ParsedInput) =
    for path in paths do
        if mayHoldLineDirective (textOf path) then
            raise (
                OracleRefusal(
                    "LineDirective",
                    sprintf "%s may hold a line directive, which moves the ranges the project check reports to another place than the text" path
                )
            )
        refuseReferenceDirectives path (parsed path)

/// `projOpts` with each reference (`-r:`) named by its full path, so that a
/// path is one key however a request spells it
/// ([`assertFixtureReferencesUnchanged`]).
let private withFullReferencePaths (projOpts: FSharpProjectOptions) : FSharpProjectOptions =
    { projOpts with
        OtherOptions =
            projOpts.OtherOptions
            |> Array.map (fun o ->
                match [ "-r:"; "/r:"; "--reference:" ] |> List.tryFind (fun prefix -> o.StartsWith prefix) with
                | Some prefix -> "-r:" + Path.GetFullPath(o.Substring prefix.Length)
                | None -> o) }

/// Refuse a reference `path` unless it is a regular, non-empty file
/// ([`isRegularFile`]); an assembly is never empty.
let private requireRegularFile (path: string) =
    if not (File.Exists path) then
        failwithf "reference %s is not a file" path
    if not (isRegularFile path) || FileInfo(path).Length = 0L then
        failwithf "reference %s is not a regular file" path

/// Refuse a source `path` unless it is a regular file ([`isRegularFile`]),
/// which may be empty.
let private requireRegularSource (path: string) =
    if not (isRegularFile path) then
        failwithf "source %s is not a regular file" path

/// The file system FCS reads through: every file FCS opens itself (a
/// reference, a script's `#load`, a source it reads from disk) is refused
/// unopened unless it is a regular file ([`refuseUnlessRegular`]), so no name
/// a request does not spell out can make FCS wait on a FIFO either.
type private RegularFilesOnly() =
    inherit FSharp.Compiler.IO.DefaultFileSystem()

    override _.OpenFileForReadShim(filePath: string, ?useMemoryMappedFile: bool, ?shouldShadowCopy: bool) =
        try
            refuseUnlessRegular "file" filePath
        with ex ->
            fcsRefusals.Add ex.Message
            reraise ()
        base.OpenFileForReadShim(
            filePath,
            ?useMemoryMappedFile = useMemoryMappedFile,
            ?shouldShadowCopy = shouldShadowCopy
        )

/// The suffixes of the files FCS compiles as sources (`CompilerConfig`'s
/// `FSharpSigFileSuffixes` and `FSharpImplFileSuffixes`), compared as FCS
/// compares them, ordinally and ignoring case.
let private fsharpSourceSuffixes = [ ".fs"; ".fsi"; ".fsx"; ".fsscript" ]

/// The text of the source `path` names, refused unread unless its name ends
/// in an F# source suffix and it is a regular file ([`refuseUnlessRegular`]).
/// FCS reports a source of another name in no record, only as a project-wide
/// FS0226, and fsc reads such an argument otherwise (a `.dll` as a
/// reference), so no record could describe it.
let private readSourceText (path: string) : string =
    if not (fsharpSourceSuffixes |> List.exists (fun s -> path.EndsWith(s, StringComparison.OrdinalIgnoreCase))) then
        failwithf
            "source %s is not named as an F# source (%s), so FCS would check nothing of it and fsc would read it otherwise"
            path
            (String.concat ", " fsharpSourceSuffixes)
    readRegularText path

/// Refuse a reference `path` unless it is a regular file holding an
/// assembly ([`requireRegularFile`], then its manifest): FCS drops a reference
/// it cannot read (FS0084 to fsc) and checks without it, saying nothing. Every
/// op that takes references holds each to this.
let private requireAssemblyReference (path: string) =
    requireRegularFile path
    try
        System.Reflection.AssemblyName.GetAssemblyName path |> ignore
    with ex ->
        failwithf "reference %s is not an assembly: %s" path ex.Message

/// A request's references, each held to [`requireAssemblyReference`]. A
/// function of its own because every `let` and statement in a batch loop nests
/// the rest of it one level deeper in the AST (see
/// [`dropScriptRefsNamedLike`]).
let private requestReferences (refs: string list) : string list =
    for reference in refs do
        requireAssemblyReference reference
    refs

/// The type a custom attribute's constructor belongs to, as (namespace,
/// name), or `None` when the metadata does not say in a form FCS reads. FCS
/// resolves a constructor's parent as a type reference, a type definition, a
/// generic instantiation of either, or a method definition, and so does this.
/// A generic instantiation of anything else (a malformed cycle included) says
/// nothing.
let private attributeTypeName
    (md: System.Reflection.Metadata.MetadataReader)
    (ctor: System.Reflection.Metadata.EntityHandle)
    : (string * string) option =
    let named (handle: System.Reflection.Metadata.EntityHandle) =
        match handle.Kind with
        | System.Reflection.Metadata.HandleKind.TypeReference ->
            let t = md.GetTypeReference(System.Reflection.Metadata.TypeReferenceHandle.op_Explicit handle)
            Some(md.GetString t.Namespace, md.GetString t.Name)
        | System.Reflection.Metadata.HandleKind.TypeDefinition ->
            let t = md.GetTypeDefinition(System.Reflection.Metadata.TypeDefinitionHandle.op_Explicit handle)
            Some(md.GetString t.Namespace, md.GetString t.Name)
        | _ -> None
    let ofType (handle: System.Reflection.Metadata.EntityHandle) =
        match handle.Kind with
        | System.Reflection.Metadata.HandleKind.TypeSpecification ->
            let spec = md.GetTypeSpecification(System.Reflection.Metadata.TypeSpecificationHandle.op_Explicit handle)
            let mutable blob = md.GetBlobReader spec.Signature
            if blob.ReadSignatureTypeCode() = System.Reflection.Metadata.SignatureTypeCode.GenericTypeInstance then
                blob.ReadSignatureTypeCode() |> ignore
                named (blob.ReadTypeHandle())
            else
                None
        | _ -> named handle
    let ofMethod (handle: System.Reflection.Metadata.EntityHandle) =
        let declaring =
            md.GetMethodDefinition(System.Reflection.Metadata.MethodDefinitionHandle.op_Explicit handle).GetDeclaringType()
        named (System.Reflection.Metadata.TypeDefinitionHandle.op_Implicit declaring)
    match ctor.Kind with
    | System.Reflection.Metadata.HandleKind.MemberReference ->
        let parent = md.GetMemberReference(System.Reflection.Metadata.MemberReferenceHandle.op_Explicit ctor).Parent
        if parent.Kind = System.Reflection.Metadata.HandleKind.MethodDefinition then
            ofMethod parent
        else
            ofType parent
    | System.Reflection.Metadata.HandleKind.MethodDefinition -> ofMethod ctor
    | _ -> None

/// Refuse, for a fixture request, a type provider's runtime assembly (one
/// carrying `TypeProviderAssemblyAttribute`, matched by the qualified name FCS
/// compares, namespace and name joined), and an assembly whose attributes do
/// not say, in a form FCS reads, whether it is one ([`attributeTypeName`]).
/// FCS loads a provider's design-time assembly into the process through the
/// CLR, which never unloads it, so a later request in the same child could be
/// answered from it.
let rec private refuseTypeProvider (path: string) =
    use stream = File.OpenRead path
    use pe = new System.Reflection.PortableExecutable.PEReader(stream)
    refuseTypeProviderIn path (System.Reflection.Metadata.PEReaderExtensions.GetMetadataReader pe)

/// [`refuseTypeProvider`], over `md`, the metadata of the assembly at `path`
/// a caller already holds open.
and private refuseTypeProviderIn (path: string) (md: System.Reflection.Metadata.MetadataReader) =
    for h in md.GetAssemblyDefinition().GetCustomAttributes() do
        match attributeTypeName md (md.GetCustomAttribute h).Constructor with
        | Some(ns, name) when
            (if ns = "" then name else ns + "." + name) = "Microsoft.FSharp.Core.CompilerServices.TypeProviderAssemblyAttribute"
            ->
            failwithf "reference %s is a type provider, whose design-time assembly the oracle cannot unload" path
        | Some _ -> ()
        | None -> failwithf "reference %s has an attribute whose type the oracle cannot tell, so it may be a type provider" path

/// The references `projOpts` names (`-r:`), each refused if fsc would reject
/// it: one that is not a regular file ([`requireRegularFile`]), or not an
/// assembly (FS0084). FCS's project check resolves its references without
/// reporting these, so a project with one would otherwise look clean. A
/// project reference's output (`FSharpReference`) is not read from disk, so
/// it is not a reference here.
let private readableReferences (projOpts: FSharpProjectOptions) : string list =
    let fromSource =
        projOpts.ReferencedProjects |> Array.map (fun r -> Path.GetFullPath r.OutputFile) |> set
    [ for o in projOpts.OtherOptions do
          match [ "-r:"; "/r:"; "--reference:" ] |> List.tryFind (fun prefix -> o.StartsWith prefix) with
          | Some prefix when not (fromSource.Contains(Path.GetFullPath(o.Substring prefix.Length))) ->
              let path = o.Substring prefix.Length
              requireAssemblyReference path
              yield path
          | _ -> () ]

/// The content digest each reference held when a fixture request of this
/// oracle first read it, by full path as spelled: FCS keys its caches the same
/// way (its readers by path and timestamp, its framework imports by path), so
/// a path spelled otherwise, even one naming the same file on a
/// case-insensitive volume, is a separate entry for FCS too, read fresh.
let private referenceDigests = System.Collections.Generic.Dictionary<string, string>()

/// The fixture precondition (see the module doc): refuse the request if any
/// of `references` holds other bytes than when a request of this oracle last
/// read it, naming the path. FCS could otherwise answer from what it kept of
/// the old bytes. The new bytes are not recorded, so every later request
/// naming the path is refused too. A reference seen for the first time is
/// refused if it is a type provider ([`refuseTypeProvider`]), and recorded
/// only once it passes, so bytes already recorded need no second scan.
let private assertFixtureReferencesUnchanged (references: string list) =
    for path in references do
        let digest =
            use stream = File.OpenRead path
            Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(stream))
        match referenceDigests.TryGetValue path with
        | true, seen when seen <> digest ->
            failwithf
                "reference %s holds other bytes than when this oracle last read it: a fixture reused a path, which the oracle's precondition forbids (send inputsMayChange for inputs that may change)"
                path
        | true, _ -> ()
        | false, _ ->
            refuseTypeProvider path
            referenceDigests[path] <- digest

/// The text of each source of the project-check request in progress, read
/// once when it starts ([`checkProjectNow`]). The project-check oracles'
/// checker reads its sources from here and never from disk
/// ([`projectChecker`]), so the text the oracle refuses or accepts is the text
/// FCS checks, however the file changes meanwhile.
let private requestSources = System.Collections.Generic.Dictionary<string, string>()

/// The checker of the project-check oracles: it reads each source from
/// [`requestSources`].
let private projectChecker () =
    liveChecker (
        FSharpChecker.Create(
            documentSource =
                DocumentSource.Custom(fun path ->
                    async {
                        match requestSources.TryGetValue path with
                        | true, text -> return Some(SourceText.ofString text)
                        | false, _ -> return None
                    })
        )
    )

/// Refuse a project two of whose sources FCS would take for one file. FCS
/// finds a file's results by comparing names under the current culture,
/// ignoring case, so two such names (differing in case on a case-sensitive
/// file system, or by an ignorable character such as U+00AD) would give one
/// file's uses for both and none for the other.
let private refuseConflatedSources (paths: string[]) =
    let seen = System.Collections.Generic.Dictionary<string, string>(StringComparer.CurrentCultureIgnoreCase)
    for path in paths do
        match seen.TryGetValue path with
        | true, first -> failwithf "%s and %s are one file to FCS" first path
        | false, _ -> seen[path] <- path

/// How many project-check requests this child has admitted, and whether one
/// of them was a request whose inputs may change ([`admitProjectCheck`]).
let mutable private admittedChecks = 0
let mutable private servedChangingInputs = false

/// Admit a project-check request, or refuse it (see the module doc): a
/// request whose inputs may change only as this child's first, and nothing
/// after one. Called before the request touches FCS at all, so a child that
/// served such a request answers nothing else from what it read.
let private admitProjectCheck (inputsMayChange: bool) =
    if servedChangingInputs then
        failwith "this child served a request whose inputs may change, so it serves nothing more: start a fresh child"
    if inputsMayChange && admittedChecks > 0 then
        failwith "a request whose inputs may change must be a fresh child's first: start a fresh child"
    admittedChecks <- admittedChecks + 1
    servedChangingInputs <- inputsMayChange

/// The whole-project check of `projOpts` by a [`projectChecker`], of its
/// sources as they are when the request starts, refused where it cannot
/// describe them ([`refuseConflatedSources`], [`readableReferences`],
/// [`refuseUndescribedSources`]).
///
/// The sources are read afresh into [`requestSources`], and a stamp of its
/// own gives each request a project FCS has not checked, dropped from FCS's
/// caches once read (the returned release). When `fixture`, the references
/// are held to the fixture precondition ([`assertFixtureReferencesUnchanged`])
/// and type providers refused ([`refuseTypeProvider`]); otherwise the caller
/// answers for their freshness: a fresh child ([`admitProjectCheck`]), or the
/// project-graph oracle's clearing of FCS's caches before every request.
let private checkProjectNowWith
    (fixture: bool)
    (checker: FSharpChecker)
    (projOpts: FSharpProjectOptions)
    (userOpName: string)
    =
    let opts =
        { withFullReferencePaths projOpts with
            Stamp = Some(System.Threading.Interlocked.Increment(&projectCheckRequests)) }
    let release () =
        checker.ClearCache([ opts ])
        requestSources.Clear()
    // `opts` and every project it hands FCS from source (`FSharpReference`),
    // whose sources FCS reads through the same document source.
    let projects =
        let seen = System.Collections.Generic.HashSet<string>()
        let found = ResizeArray<FSharpProjectOptions>()
        let rec visit (o: FSharpProjectOptions) =
            if seen.Add o.ProjectFileName then
                found.Add o
                for r in o.ReferencedProjects do
                    match r with
                    | FSharpReferencedProject.FSharpReference(_, q) -> visit q
                    | _ -> ()
        visit opts
        List.ofSeq found
    for o in projects do
        refuseConflatedSources o.SourceFiles
    let references = projects |> List.collect readableReferences |> List.distinct
    if fixture then
        assertFixtureReferencesUnchanged references
    try
        requestSources.Clear()
        for o in projects do
            for path in o.SourceFiles do
                requireRegularSource path
                requestSources[path] <- readSourceText path
        let results = checker.ParseAndCheckProject(opts, userOpName = userOpName) |> Async.RunSynchronously
        let parsed (path: string) =
            (checker.GetBackgroundParseResultsForFileInProject(path, opts, userOpName = userOpName)
             |> Async.RunSynchronously)
                .ParseTree
        for o in projects do
            let parsedIn (path: string) =
                (checker.GetBackgroundParseResultsForFileInProject(path, o, userOpName = userOpName)
                 |> Async.RunSynchronously)
                    .ParseTree
            refuseUndescribedSources o.SourceFiles (fun path -> requestSources[path]) (if obj.ReferenceEquals(o, opts) then parsed else parsedIn)
        results, release
    with _ ->
        release ()
        reraise ()

/// [`checkProjectNowWith`] for a request of the uses-project or xml-doc
/// oracle: a fixture request unless its inputs may change (the module doc).
let private checkProjectNow
    (checker: FSharpChecker)
    (projOpts: FSharpProjectOptions)
    (userOpName: string)
    (inputsMayChange: bool)
    =
    checkProjectNowWith (not inputsMayChange) checker projOpts userOpName

/// A project-check oracle's payload, `{ Files, Diagnostics }`, taken from
/// `results`, the whole-project check of `paths`: each file's record
/// `{ Path, Diagnostics, Uses }` holds its uses, each projected by
/// `projectUse`, and the diagnostics the check reports in it, and
/// `Diagnostics` holds those it reports in no file.
///
/// The records come from the whole-project check because it compiles what
/// fsc compiles. FCS's per-file check (`ParseAndCheckFileInProject`) does
/// not: it parses the file it checks with `EDITING` defined, which fsc does
/// not define, so its records can describe a branch the build never saw.
///
/// A diagnostic in no file is an error FCS raises without a location
/// (`range0`, file `unknown`), such as FS0708 for a computation expression
/// whose builder lacks a method, or FS0193 for an import that does not
/// resolve. The per-file check drops it, keeping only those in the file it
/// checks, so a project fsc rejects could look clean. It bears on every file,
/// so a reader that asks whether a file checked cleanly must read it too.
///
/// A use in no file cannot happen, since every use the check reports is in
/// one of its sources, so one fails the request.
let private projectCheckRecords
    (projectUse: FSharpSymbolUse[] -> FSharpSymbolUse -> 'U)
    (results: FSharpCheckProjectResults)
    (paths: string[])
    =
    let files = CheckedFiles paths
    let diagnosticsByFile =
        results.Diagnostics |> Array.groupBy (fun d -> files.Of d.FileName) |> Map.ofArray
    let diagnosticsIn (file: string option) =
        match Map.tryFind file diagnosticsByFile with
        | Some diagnostics -> diagnostics |> Array.map projectDiagnostic
        | None -> [||]
    let allUses = results.GetAllUsesOfAllSymbols()
    let projectUse = projectUse allUses
    let usesByFile =
        allUses
        |> Array.groupBy (fun u ->
            match files.Of u.FileName with
            | Some path -> path
            | None -> failwithf "the project check reported a use in %s, which is not a source file" u.FileName)
        |> dict
    let usesIn (path: string) =
        match usesByFile.TryGetValue path with
        | true, uses -> uses |> Array.map projectUse
        | false, _ -> [||]
    {| Files =
        paths
        |> Array.map (fun path ->
            {| Path = path
               Diagnostics = diagnosticsIn (Some path)
               Uses = usesIn path |})
       Diagnostics = diagnosticsIn None |}

/// What `read` makes of the project check of `projOpts` ([`checkProjectNow`]).
/// It is given the options that were checked, under which FCS still holds the
/// check of each file while `read` runs.
let private checkedProject
    (checker: FSharpChecker)
    (projOpts: FSharpProjectOptions)
    (userOpName: string)
    (inputsMayChange: bool)
    (read: FSharpProjectOptions -> FSharpCheckProjectResults -> 'R)
    : 'R =
    let results, release = checkProjectNow checker projOpts userOpName inputsMayChange
    try
        read results.ProjectContext.ProjectOptions results
    finally
        release ()

/// [`projectCheckRecords`] of the project check of `projOpts`
/// ([`checkProjectNow`]), whose sources are `paths`.
let private checkedProjectRecords
    (checker: FSharpChecker)
    (projOpts: FSharpProjectOptions)
    (userOpName: string)
    (projectUse: FSharpSymbolUse[] -> FSharpSymbolUse -> 'U)
    (paths: string[])
    (inputsMayChange: bool)
    =
    checkedProject checker projOpts userOpName inputsMayChange (fun _ results ->
        projectCheckRecords projectUse results paths)

/// Project-aware sibling of `dumpUses`: type-check an ordered set of source
/// files as a *single project* (not isolated scripts), so name resolution sees
/// cross-file declarations. Reads absolute source paths from stdin, one per
/// line, in Compile order (F# cross-file order is load-bearing). Emits, per
/// file, the same per-use shape as `uses` — but a use's `DeclRange.File` now
/// faithfully names the *declaring* file, which may differ from the use's file.
///
/// The reference set (FSharp.Core + the runtime) is harvested the way the
/// single-file `uses` path does — via script resolution on the first file —
/// then those `-r:` switches are reused for a real multi-file project so the
/// source-file set is exactly the Compile-ordered list given on stdin.
/// Shared core of the `uses-project` oracle: type-check `paths` (Compile order)
/// as ONE project against the given `checker`, folding `refArgs` / `defineArgs`
/// / `langVersionArgs` into the compiler switches, and return the
/// whole-project check's [`projectCheckRecords`]. Fails hard on a
/// reference-resolution error — the one-shot
/// [`dumpUsesProject`] lets that exit the process nonzero; the resident
/// [`usesProjectBatchCore`] catches it into a `BatchError` line so one bad
/// project cannot wedge the resident child.
///
/// The switch handling (verbatim from the pre-refactor one-shot): keep only
/// compiler switches from the script options (the `-r:` references and flags such
/// as `--targetprofile`); drop any source-file entries so the explicit,
/// Compile-ordered `SourceFiles` is the sole file set. Append the fixture refs,
/// the caller's `#if` symbols (`defineArgs`) so FCS parses the same conditional
/// branches the caller's own parser did, and the pinned `--langversion`
/// (`langVersionArgs`) so both sides take the same version-gated syntax branches.
/// `--define`/`--langversion` are additive to FCS's implicit symbols (e.g.
/// `COMPILED`); any `--langversion` script resolution injected is filtered out
/// first so the pinned one is the sole (last-wins-safe) version switch.
///
/// `exclusiveRefs` makes `refArgs` the **whole** reference set: the script's own
/// `-r:` switches — the *running SDK's* framework, which is not the project's —
/// are dropped. A caller whose set is complete wants this, because otherwise the
/// oracle can resolve a name in an assembly the caller never read: measured on
/// `WoofWare.Incremental` (net5.0), FCS bound `System.IO.File` in the SDK's
/// `System.Runtime` while the project's own references declare it in
/// `System.IO.FileSystem`, and the differential recorded a divergence for a
/// resolution both sides had right. A caller whose refs merely *supplement* the
/// SDK's (the fixture harnesses) must leave it off.
///
/// `read` is given that check, for an oracle that prints more of it than the
/// records ([`checkedProject`]); [`usesProjectFilesAs`] prints the records alone.
let private usesProjectThen
    (checker: FSharpChecker)
    (paths: string[])
    (refArgs: string[])
    (exclusiveRefs: bool)
    (defineArgs: string[])
    (langVersionArgs: string[])
    (assemblyName: string option)
    (inputsMayChange: bool)
    (read: FSharpProjectOptions -> FSharpCheckProjectResults -> 'R)
    : 'R =
    // Script resolution supplies the SDK's references and nothing else, so it
    // reads no source: a script's directives (`#r`, `#load`, `#I`) are read
    // with `EDITING` defined, and the project check reads each source's own
    // directives as fsc does.
    admitProjectCheck inputsMayChange
    let scriptOpts, scriptDiags =
        projectScriptOptions checker paths.[0] "" (Array.append defineArgs langVersionArgs)

    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "
        failwithf "fcs-dump uses-project: reference resolution failed: %s" summary

    let dir = Option.ofObj (Path.GetDirectoryName(paths.[0])) |> Option.defaultValue "."
    let otherOptions =
        scriptOpts.OtherOptions
        |> Array.filter (fun o -> o.StartsWith("-") || o.StartsWith("/"))
        |> Array.filter (fun o ->
            not (o.StartsWith("--langversion:") || o.StartsWith("/langversion:") || isOutputSwitch o))
        |> Array.filter (fun o ->
            not exclusiveRefs
            || not (
                o.StartsWith("-r:")
                || o.StartsWith("/r:")
                || o.StartsWith("--reference:")
            ))
        |> fun switches ->
            // With the script's references dropped, nothing else tells FCS the
            // framework is already accounted for, and it goes looking for one.
            let framework =
                if exclusiveRefs && not (switches |> Array.exists (fun o -> o = "--noframework")) then
                    [| "--noframework" |]
                else
                    [||]
            Array.concat
                [ switches
                  framework
                  refArgs
                  defineArgs
                  langVersionArgs
                  assemblyNameArgs dir assemblyName ]

    let projOpts =
        { scriptOpts with
            ProjectFileName = Path.Combine(dir, "fcs-dump-uses-project.fsproj")
            SourceFiles = paths
            OtherOptions = otherOptions
            UseScriptResolutionRules = false }

    checkedProject checker projOpts "fcs-dump-uses-project" inputsMayChange read

let private usesProjectFilesAs
    (projectUse: FSharpSymbolUse[] -> FSharpSymbolUse -> 'U)
    checker
    paths
    refArgs
    exclusiveRefs
    defineArgs
    langVersionArgs
    assemblyName
    inputsMayChange
    =
    usesProjectThen
        checker
        paths
        refArgs
        exclusiveRefs
        defineArgs
        langVersionArgs
        assemblyName
        inputsMayChange
        (fun _ results -> projectCheckRecords projectUse results paths)

/// [`usesProjectFilesAs`] with each record as `uses-project` gives it.
let private usesProjectFiles =
    usesProjectFilesAs (fun _ -> projectSymbolUse)

/// [`projectSymbolUse`] with the numbers [`symbolNumbering`] gives each
/// record's symbol (`SymbolNumbers`), for a request that asks for them
/// (`symbolNumbers`): numbering a large project costs about as long again as
/// checking it, so only the whole-list check asks.
let private numberedSymbolUse (uses: FSharpSymbolUse[]) =
    let number = symbolNumbering uses
    fun (u: FSharpSymbolUse) -> {| projectSymbolUse u with SymbolNumbers = number u.Symbol |}

/// `symbol-numbers-check`: read absolute source paths from stdin, one per
/// line, in Compile order, check them as one project against the SDK's
/// references, and print every use with the numbers [`symbolNumbering`]
/// gives its symbol and those [`pairwiseSymbolNumbering`] gives it.
let private dumpSymbolNumbersCheck () =
    let paths =
        let acc = ResizeArray<string>()
        let mutable line = Console.In.ReadLine()
        while not (isNull line) do
            let p = (Option.ofObj line |> Option.defaultValue "").Trim()
            if p <> "" then acc.Add(Path.GetFullPath p)
            line <- Console.In.ReadLine()
        acc.ToArray()
    if Array.isEmpty paths then
        failwith "fcs-dump symbol-numbers-check: no source files on stdin"
    let checker = projectChecker ()
    let payload = usesProjectFilesAs symbolNumbersCheckUse checker paths [||] false [||] [||] None true
    Console.Out.Write(JsonSerializer.Serialize(payload, buildOptions ()))

let private dumpUsesProject () =
    let paths =
        let acc = ResizeArray<string>()
        let mutable line = Console.In.ReadLine()
        while not (isNull line) do
            let p = (Option.ofObj line |> Option.defaultValue "").Trim()
            if p <> "" then acc.Add(Path.GetFullPath p)
            line <- Console.In.ReadLine()
        acc.ToArray()

    if Array.isEmpty paths then
        failwith "fcs-dump uses-project: no source files on stdin"

    // `#if` symbols the caller wants defined (`BORZOI_FCS_DEFINES`,
    // `;`/newline-separated) as `--define:` flags; the pinned `<LangVersion>`
    // (`BORZOI_FCS_LANGVERSION`) as a `--langversion:` flag. Both are threaded
    // through [`usesProjectFiles`] to *both* script-option discovery and the
    // whole-project check — see its doc-comment. (Unset langversion means the SDK
    // default, which FCS already agrees with, so no flag.)
    let defineArgs : string[] =
        match Option.ofObj (Environment.GetEnvironmentVariable "BORZOI_FCS_DEFINES") with
        | None -> [||]
        | Some s ->
            s.Split([| ';'; '\n' |], StringSplitOptions.RemoveEmptyEntries)
            |> Array.map (fun d -> "--define:" + d.Trim())

    let langVersionArgs = pinnedLangVersionArgs (langVersionEnv ())

    // `BORZOI_FCS_EXCLUSIVE_REFS=1`: the caller's refs are the whole set. The
    // resident sibling takes it per request instead (`exclusiveRefs`).
    let exclusiveRefs =
        match Option.ofObj (Environment.GetEnvironmentVariable "BORZOI_FCS_EXCLUSIVE_REFS") with
        | Some "1" -> true
        | Some _
        | None -> false

    // `BORZOI_FCS_ASSEMBLY_NAME`: the project's assembly name, as the resident
    // sibling's `assemblyName` field.
    let assemblyName =
        Option.ofObj (Environment.GetEnvironmentVariable "BORZOI_FCS_ASSEMBLY_NAME")

    let checker = projectChecker ()
    // One request in a fresh process: a request whose inputs may change.
    let payload =
        usesProjectFiles checker paths (extraRefArgs ()) exclusiveRefs defineArgs langVersionArgs assemblyName true
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// Resident sibling of [`dumpUsesProject`]: the multi-file `uses-project`
/// projection driven as a [`fileBatchCore`]-style oracle for `sema`'s per-project
/// differential loops (`resolve_project_diff`, `resolve_straddle_gen_diff`,
/// `resolve_project_assembly_diff`, the fold matrices), which otherwise spawn one
/// `dotnet fcs-dump uses-project` per project and pay the .NET + FCS cold-start
/// every time. One JSON request per stdin line —
/// `{ "paths": [<abs .fs>…], "refs": [<dll>…], "defines": [<sym>…],
/// "langversion": <token|null>, "assemblyName": <name>?, "exclusiveRefs": <bool> }`,
/// Compile order
/// preserved — and one compact
/// `{ "Files": [ { Path, Diagnostics, Uses } … ], "Diagnostics": […] }`
/// response line ([`projectCheckRecords`]): the SAME
/// payload the one-shot emits (compact rather than indented; the `serde_json`
/// consumer is whitespace-insensitive). Per-request failures become
/// `{ "BatchError": <msg> }`, exactly as in `file-batch`.
/// A project request of an op that doesn't number symbols.
let private projectRequest = projectRequestOf false

let private usesProjectBatchCore () =
    let checker = projectChecker ()
    let compact = buildOptionsCompact ()

    let respond (line: string) : string =
        try
            let request = projectRequestOf true line
            let paths = request.Paths |> Array.map Path.GetFullPath
            let defineArgs = request.Defines |> Array.map (fun d -> "--define:" + d)
            let answer projectUse =
                usesProjectFilesAs
                    projectUse
                    checker
                    paths
                    (requestRefArgs request.Refs)
                    request.ExclusiveRefs
                    defineArgs
                    (pinnedLangVersionArgs request.LangVersion)
                    request.AssemblyName
                    request.InputsMayChange
            if request.SymbolNumbers then
                JsonSerializer.Serialize(answer numberedSymbolUse, compact)
            else
                JsonSerializer.Serialize(answer (fun _ -> projectSymbolUse), compact)
        with ex ->
            JsonSerializer.Serialize({| BatchError = ex.Message |}, compact)

    answerEachLine respond

/// Run a resident op on a large-stack thread, mirroring [`fileBatch`]:
/// a deeply-nested project's typed tree can recurse past the default 1 MB stack
/// and take the resident child down with an uncatchable `StackOverflowException`.
let private onLargeStack (answer: unit -> unit) =
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try answer ()
                with ex -> captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

let private usesProjectBatch () = onLargeStack usesProjectBatchCore

// ---------------------------------------------------------------------------
// `name-tables-batch`: F#'s own name tables
// ---------------------------------------------------------------------------
//
// F# looks a name up in one environment (`NameResolutionEnv`,
// `NameResolution.fs`): a dozen tables, one for each kind of place that a name
// can stand in. This op prints the tables as they were when F# looked up a
// name of the project, so that a model of them can be compared with F#'s own,
// entry by entry, for every name in scope and not only for the one looked up.
//
// The environment is internal to FCS, and is read by reflection. Whatever isn't
// where this code expects it is an error, and so is a field of the environment
// ([`nameTables`]) or a kind of entry ([`TableEntries.Item`]) that isn't
// known here: a new FCS can't have something left out without anybody noticing.

/// The value of a property or field of `o`, wherever in its class's bases it is
/// declared.
let private peek (o: obj) (name: string) : objnull =
    let anywhere =
        BindingFlags.Instance ||| BindingFlags.Public ||| BindingFlags.NonPublic ||| BindingFlags.DeclaredOnly
    let rec find (t: Type) =
        match Option.ofObj (t.GetProperty(name, anywhere)) with
        | Some p -> p.GetValue o
        | None ->
            match Option.ofObj (t.GetField(name, anywhere)), Option.ofObj t.BaseType with
            | Some f, _ -> f.GetValue o
            | None, Some b -> find b
            | None, None -> failwithf "name-tables: FCS's %O has no %s" (o.GetType()) name
    find (o.GetType())

/// [`peek`], where there must be a value.
let private peekObj (o: obj) (name: string) : obj =
    match peek o name with
    | null -> failwithf "name-tables: %s of FCS's %O is null" name (o.GetType())
    | v -> v

let private peekItems (o: obj) (name: string) : seq<obj> =
    Seq.cast<obj> (peekObj o name :?> System.Collections.IEnumerable)

/// Where a declaration is.
type private TablePlace =
    /// The project declares it: the place of its name.
    | InProject of file: string * line: int * col: int
    /// A reference does: its path of logical names.
    | InReference of assembly: string * path: string[]

/// What a table holds, or part of it: a declaration, or a kind of entry made of
/// others (`Of`, by their place in the response's `Entries`).
type private TableEntry =
    { Kind: string
      Place: TablePlace option
      Of: int[] }

/// The entries and names that a response's tables are made of, each printed once
/// however many tables it is in.
type private TableEntries() =
    let names = System.Collections.Generic.Dictionary<string, int>()
    let entries = System.Collections.Generic.Dictionary<TableEntry, int>(HashIdentity.Structural)
    let namesInOrder = ResizeArray<string>()
    let entriesInOrder = ResizeArray<TableEntry>()

    let intern (seen: System.Collections.Generic.Dictionary<'T, int>) (all: ResizeArray<'T>) (value: 'T) =
        match seen.TryGetValue value with
        | true, i -> i
        | false, _ ->
            all.Add value
            seen[value] <- all.Count - 1
            all.Count - 1

    let entry kind place (parts: int[]) =
        intern entries entriesInOrder { Kind = kind; Place = place; Of = parts }

    let made kind parts = entry kind None parts

    let declared kind (range: range) =
        entry kind (Some(InProject(range.FileName, range.StartLine, range.StartColumn))) [||]

    let referenced kind assembly path = entry kind (Some(InReference(assembly, path))) [||]

    let rangeOf (declaration: obj) = peekObj declaration "Range" :?> range

    let referencedPath (nonLocal: obj) =
        string (peekObj (peekObj nonLocal "Ccu") "AssemblyName"), peekObj nonLocal "Path" :?> string[]

    member _.Names = namesInOrder.ToArray()

    member _.Entries =
        entriesInOrder.ToArray()
        |> Array.map (fun e ->
            {| Kind = e.Kind
               Declared =
                match e.Place with
                | Some(InProject(file, line, col)) -> box {| File = file; Line = line; Col = col |}
                | _ -> null
               Referenced =
                match e.Place with
                | Some(InReference(assembly, path)) -> box {| Assembly = assembly; Path = path |}
                | _ -> null
               Of = e.Of |})

    member _.Name(name: string) = intern names namesInOrder name

    /// A type, exception, module or namespace. FCS's reference to one is
    /// non-local (`nlr`) where another assembly declares it.
    member _.Entity(reference: obj) =
        match peek reference "nlr" with
        | null -> declared "entity" (rangeOf (peekObj reference "Deref"))
        | nonLocal -> referencedPath nonLocal ||> referenced "entity"

    /// A value, function or active pattern.
    member _.Value(reference: obj) =
        let value = peekObj reference "Deref"
        match peek reference "nlr" with
        | null -> declared "value" (rangeOf value)
        | nonLocal ->
            let assembly, path = referencedPath (peekObj (peekObj nonLocal "EnclosingEntity") "nlr")
            referenced "value" assembly (Array.append path [| string (peekObj value "LogicalName") |])

    /// F# makes some type parameters itself, and gives those no place (`range0`):
    /// `'a` of `abstract M: 'a -> 'a`, in a member that implements it.
    member _.TypeParameter(typar: obj) =
        match rangeOf typar with
        | nowhere when Range.equals nowhere Range.range0 -> made "typeParameter" [||]
        | range -> declared "typeParameter" range

    /// An `Item`, as the tables of expressions and of patterns hold one.
    member this.Item(item: obj) =
        /// Members of one name: what declares each, which for an extension member
        /// is a module.
        let members kind (declarerOf: string) (infos: seq<obj>) =
            infos |> Seq.map (fun i -> this.Entity(peekObj i declarerOf)) |> Seq.toArray |> made kind
        match item.GetType().Name with
        | "Value" -> this.Value(peekObj item "Item")
        | "UnionCase" -> made "unionCase" [| this.Entity(peekObj (peekObj item "Item1") "TyconRef") |]
        | "ExnCase" -> made "exception" [| this.Entity(peekObj item "Item") |]
        | "ActivePatternCase" ->
            made "activePatternCase" [| this.Value(peekObj (peekObj item "Item") "ActivePatternVal") |]
        // A case of the active pattern whose body this is.
        | "ActivePatternResult" -> made "activePatternResult" [||]
        | "UnqualifiedType" -> peekItems item "Item" |> Seq.map this.Entity |> Seq.toArray |> made "types"
        // What `open type` brings in.
        | "MethodGroup" -> members "methods" "DeclaringTyconRef" (peekItems item "methods")
        | "Property" -> members "property" "DeclaringTyconRef" (peekItems item "info")
        | "Event" -> members "event" "DeclaringTyconRef" [ peekObj item "Item" ]
        | "ILField" -> members "field" "DeclaringTyconRef" [ peekObj item "Item" ]
        | "RecdField" -> members "field" "TyconRef" [ peekObj item "Item" ]
        // An operation of the computation expression around.
        | "CustomOperation" -> made "customOperation" [||]
        | other -> failwithf "name-tables: %s is no kind of entry that this op knows" other

/// What of F#'s environment [`nameTables`] doesn't print, and why.
let private nameTablesLeftOut =
    [ "eDisplayEnv", "how a type is printed"
      "eUnqualifiedEnclosingTypeInsts", "the type arguments that come with a type that `open type` brought in"
      "eUnqualifiedRecordOrUnionTypeInsts", "the type arguments that come with a label or case that `open type` brought in"
      "eIndexedExtensionMembers", "members, which are looked up in a type and not by name alone"
      "eUnindexedExtensionMembers", "the same, for extensions of a type variable"
      "eOpenedTypeOperators", "operators, which type inference looks for" ]

/// The tables of `environment`, a `NameResolutionEnv`: for each name (with its
/// number of type parameters, in the two tables that go by it) what it is an
/// entry for, newest first where the table keeps more than one. Each row is the
/// name's place in [`TableEntries.Names`], then those of what it has.
let private nameTables (entries: TableEntries) (names: Set<string> option) (environment: obj) =
    let printed = System.Collections.Generic.HashSet<string>()
    let wanted (name: string) = names |> Option.forall (Set.contains name)
    let rows (field: string) (keyOf: obj -> string) (nameOf: obj -> string) (render: obj -> seq<int>) =
        printed.Add field |> ignore
        // A `LayeredMultiMap` isn't enumerable itself, and wraps a map of lists.
        let table =
            match peekObj environment field with
            | :? System.Collections.IEnumerable as t -> t
            | t -> peekObj t "contents" :?> System.Collections.IEnumerable
        [| for pair in Seq.cast<obj> table do
               let key = peekObj pair "Key"
               if wanted (nameOf key) then
                   Array.append [| entries.Name(keyOf key) |] (Seq.toArray (render (peekObj pair "Value"))) |]
    let text (key: obj) = key :?> string
    let byName field render = rows field text text render
    let byArity field render =
        let name (key: obj) = string (peekObj key "Item1")
        rows field (fun key -> sprintf "%s`%O" (name key) (peekObj key "Item2")) name render
    let one (render: obj -> int) (value: obj) = Seq.singleton (render value)
    let many (render: obj -> int) (values: obj) =
        Seq.cast<obj> (values :?> System.Collections.IEnumerable) |> Seq.map render
    let tables =
        {| Unqualified = byName "eUnqualifiedItems" (one entries.Item)
           Pattern = byName "ePatItems" (one entries.Item)
           Modules = byName "eModulesAndNamespaces" (many entries.Entity)
           RootModules = byName "eFullyQualifiedModulesAndNamespaces" (many entries.Entity)
           Types = byName "eTyconsByAccessNames" (many entries.Entity)
           RootTypes = byName "eFullyQualifiedTyconsByAccessNames" (many entries.Entity)
           TypesByArity = byArity "eTyconsByDemangledNameAndArity" (one entries.Entity)
           RootTypesByArity = byArity "eFullyQualifiedTyconsByDemangledNameAndArity" (one entries.Entity)
           Labels = byName "eFieldLabels" (many (fun field -> entries.Entity(peekObj field "TyconRef")))
           TypeParameters = byName "eTypars" (one entries.TypeParameter) |}
    let known = Set.union (Set.ofSeq printed) (nameTablesLeftOut |> List.map fst |> Set.ofList)
    let fields =
        FSharpType.GetRecordFields(
            environment.GetType(),
            BindingFlags.Public ||| BindingFlags.NonPublic
        )
        |> Seq.map _.Name
        |> Set.ofSeq
    if fields <> known then
        failwithf
            "name-tables: FCS's environment has %A, which this op neither prints nor leaves out by name; and it lacks %A"
            (Set.toList (fields - known))
            (Set.toList (known - fields))
    tables

/// The tables at the names that FCS looked up in each of `paths` while it
/// checked the project, in the order it did so, and the pools they refer to.
///
/// FCS keeps the environment of each name it records (`CapturedNameResolution`,
/// for tooltips and completion). Its records of names being declared (`Binding`)
/// aren't printed, which leaves out one kind of lookup: a name in a pattern that
/// turned out to be new. Nor is a record printed that names no text of its file.
/// FCS has none for a name that means nothing, nor for a case of an active
/// pattern in that pattern's own body.
let private capturedNameTables
    (checker: FSharpChecker)
    (options: FSharpProjectOptions)
    (paths: string[])
    (request: NameTablesRequest)
    =
    let entries = TableEntries()
    let lookups =
        [| for path in paths do
               let _, check =
                   checker.GetBackgroundCheckResultsForFileInProject(path, options)
                   |> Async.RunSynchronously
               let details = peekObj (peekObj check "details") "Value"
               let captured =
                   peekItems (peekObj (peekObj details "Item1") "ScopeResolutions") "CapturedNameResolutions"
                   |> Seq.filter (fun c ->
                       (peekObj c "Range" :?> range).FileName = path
                       && string (peekObj c "ItemOccurrence") <> "Binding")
                   |> Seq.toArray
               let count = captured.Length
               let printed = request.UsesPerFile |> Option.fold min count
               for i in 0 .. printed - 1 do
                   let c = captured[int ((int64 i * int64 count + int64 count / 2L) / int64 printed)]
                   {| File = path
                      Range = peekObj c "Range" :?> range
                      Occurrence = string (peekObj c "ItemOccurrence")
                      Tables = nameTables entries request.Names (peekObj c "NameResolutionEnv") |} |]
    lookups, entries

/// Resident oracle of F#'s name tables. One [`NameTablesRequest`] per stdin line,
/// and one response line: what `uses-project-batch` answers for the project
/// ([`projectCheckRecords`]), with `Lookups` ([`capturedNameTables`]), the
/// `Names` and `Entries` that their tables' rows refer to, and `References`, the
/// files of the project's references in the order that FCS imported them.
let private nameTablesBatchCore () =
    let checker = projectChecker ()
    let compact = buildOptionsCompact ()

    let respond (line: string) : string =
        try
            let request = nameTablesRequest line
            let project = request.Project
            let paths = project.Paths |> Array.map Path.GetFullPath
            let payload =
                usesProjectThen
                    checker
                    paths
                    (requestRefArgs project.Refs)
                    project.ExclusiveRefs
                    (project.Defines |> Array.map (fun d -> "--define:" + d))
                    (pinnedLangVersionArgs project.LangVersion)
                    project.AssemblyName
                    project.InputsMayChange
                    (fun options results ->
                        let records = projectCheckRecords (fun _ -> projectSymbolUse) results paths
                        let lookups, entries = capturedNameTables checker options paths request
                        {| Files = records.Files
                           Diagnostics = records.Diagnostics
                           References =
                            results.ProjectContext.GetReferencedAssemblies()
                            |> List.map (fun a -> a.FileName |> Option.defaultWith (fun () -> failwithf "name-tables: %s has no file" a.SimpleName))
                           Lookups = lookups
                           Names = entries.Names
                           Entries = entries.Entries |})
            JsonSerializer.Serialize(payload, compact)
        with ex ->
            JsonSerializer.Serialize({| BatchError = ex.Message |}, compact)

    answerEachLine respond

let private required (where: string) (name: string) (fields: System.Collections.Generic.Dictionary<string, JsonElement>) =
    match fields.TryGetValue name with
    | true, v -> v
    | _ -> failwithf "%s: missing field %s" where name

/// Whether `s` is a non-empty run of ASCII letters, digits, `.`, `_` and `-`,
/// other than `.` and `..`: a project id, or an assembly name that is a
/// simple name rather than a path or a display name.
let private isPlainName (s: string) =
    s <> ""
    && s <> "."
    && s <> ".."
    && s |> Seq.forall (fun c -> Char.IsAsciiLetterOrDigit c || c = '.' || c = '_' || c = '-')

/// FCS's own verdict on whether a dependant gets `opts`' project from source:
/// `Ok(Some data)` when its assembly data is
/// `ProjectAssemblyDataResult.Available` (the in-memory signature, `data`),
/// `Ok None` when it is `Unavailable` and `TcImports` would read the
/// project's output DLL from disk instead (`CompilerImports.fs`,
/// `OpenILBinaryModule`). FCS decides `Unavailable` for a type provider
/// assembly, for a project that creates generated provided types, and when
/// building the data fails (`IncrementalBuild.fs`, `tcAssemblyDataOpt`); the
/// oracle reads the decision rather than guessing its causes. Read by
/// reflection, since FCS exposes it only internally
/// (`IBackgroundCompiler.GetAssemblyData`, the method a dependant's
/// `FSharpReference` is evaluated through); `Error` when the reflection
/// target is not there to read.
let private assemblyData
    (checker: FSharpChecker)
    (opts: FSharpProjectOptions)
    (outputPath: string)
    : Result<obj option, string> =
    try
        let instance = BindingFlags.Instance ||| BindingFlags.NonPublic ||| BindingFlags.Public
        match checker.GetType().GetField("backgroundCompiler", instance) with
        | null -> Error "FSharpChecker has no backgroundCompiler field"
        | field ->
            match field.GetValue checker with
            | null -> Error "FSharpChecker's backgroundCompiler is null"
            | background ->
            let getAssemblyData =
                background.GetType().GetInterfaces()
                |> Array.filter (fun i -> i.Name = "IBackgroundCompiler")
                |> Array.collect (fun i -> i.GetMethods())
                |> Array.tryFind (fun m ->
                    let ps = m.GetParameters()
                    m.Name = "GetAssemblyData"
                    && ps.Length = 3
                    && ps.[0].ParameterType = typeof<FSharpProjectOptions>)
            match getAssemblyData, typeof<Async>.GetMethod("RunSynchronously") with
            | None, _ -> Error "IBackgroundCompiler.GetAssemblyData(options, outputFileName, userOpName) not found"
            | _, null -> Error "Async.RunSynchronously not found"
            | Some m, runSynchronously ->
                let computation =
                    m.Invoke(background, [| box opts; box outputPath; box "fcs-dump-uses-project-graph" |])
                let resultType = m.ReturnType.GetGenericArguments().[0]
                let run = runSynchronously.MakeGenericMethod([| resultType |])
                let result = run.Invoke(null, [| computation; null; null |])
                let case, fields = FSharpValue.GetUnionFields(result, resultType, true)
                match case.Name, fields with
                | "Available", [| data |] -> Ok(Some(nonNullObj data))
                | "Unavailable", _ -> Ok None
                | other, _ -> Error(sprintf "unknown ProjectAssemblyDataResult case %s" other)
    with ex ->
        Error ex.Message

/// Whether FCS reads the project `opts` describes from source
/// ([`assemblyData`] is `Available`).
let private assemblyDataAvailable
    (checker: FSharpChecker)
    (opts: FSharpProjectOptions)
    (outputPath: string)
    : Result<bool, string> =
    assemblyData checker opts outputPath |> Result.map Option.isSome

/// What crosses the `FSharpReference` boundary for one project read from
/// source, taken from its `IRawFSharpAssemblyData` (FCS's
/// `RawFSharpAssemblyDataBackedByLanguageService`): each CCU's raw signature
/// streams (`GetRawFSharpSignatureData`, which the in-memory implementation
/// answers without reading its arguments, uncompressed), and the
/// assembly-level `InternalsVisibleTo` and `AutoOpen` strings, which travel
/// beside the pickle rather than in it. Read by reflection: the interface is
/// internal to FCS.
let private rawSignatureOf (data: obj) =
    let flags = BindingFlags.Instance ||| BindingFlags.Public ||| BindingFlags.NonPublic
    let iface =
        data.GetType().GetInterfaces()
        |> Array.tryFind (fun i -> i.Name = "IRawFSharpAssemblyData")
        |> Option.defaultWith (fun () -> failwith "the assembly data is no IRawFSharpAssemblyData")
    let call (name: string) (args: objnull[]) : obj =
        match iface.GetMethod(name, flags) with
        | null -> failwithf "IRawFSharpAssemblyData.%s not found" name
        | m ->
            match m.Invoke(data, args) with
            | null -> failwithf "IRawFSharpAssemblyData.%s returned null" name
            | r -> r
    let strings (name: string) : string[] =
        call name [||] :?> System.Collections.IEnumerable |> Seq.cast<string> |> Seq.toArray
    let invoke (o: obj) (name: string) (args: objnull[]) : objnull =
        match o.GetType().GetMethod(name, flags, null, Array.map (fun (a: objnull) -> match a with null -> typeof<unit> | a -> a.GetType()) args, null) with
        | null ->
            match o.GetType().GetMethod(name, flags) with
            | null -> failwithf "%s has no method %s" (o.GetType().FullName) name
            | m -> m.Invoke(o, args)
        | m -> m.Invoke(o, args)
    let bytesOf (reader: obj) : byte[] =
        let memory =
            match invoke reader "Invoke" [| null |] with
            | null -> failwith "a signature reader returned null"
            | m -> m
        match invoke memory "ToArray" [||] with
        | :? (byte[]) as b -> b
        | _ -> failwith "ReadOnlyByteMemory.ToArray did not return bytes"
    let streams =
        call "GetRawFSharpSignatureData" [| box Range.range0; box "x"; box "x" |]
        :?> System.Collections.IEnumerable
        |> Seq.cast<obj>
        |> Seq.map (fun item ->
            let fields = FSharpValue.GetTupleFields item
            let ccu, primary, b =
                match fields with
                | [| ccu; pair |] ->
                    match pair with
                    | null -> failwith "a CCU has no signature readers"
                    | pair ->
                    match FSharpValue.GetTupleFields pair with
                    | [| p; b |] -> ccu, p, b
                    | _ -> failwith "unexpected signature reader pair"
                | [| ccu; p; b |] -> ccu, p, b
                | _ -> failwithf "unexpected signature data shape (%d fields)" fields.Length
            let primary =
                match primary with
                | null -> failwith "a CCU has no primary signature reader"
                | p -> bytesOf p
            let b =
                match b with
                | null -> null
                | opt ->
                    match opt.GetType().GetProperty("Value") with
                    | null -> failwith "the B-stream option has no Value"
                    | v ->
                        match v.GetValue opt with
                        | null -> null
                        | reader -> Convert.ToHexString(bytesOf reader)
            {| Ccu = (match ccu with :? string as s -> s | _ -> failwith "a CCU name is not a string")
               Primary = Convert.ToHexString primary
               B = (b: string | null) |})
        |> Seq.toArray
    {| Streams = streams
       InternalsVisibleTo = strings "GetInternalsVisibleToAttributes"
       AutoOpens = strings "GetAutoOpenAttributes" |}

// ---------------------------------------------------------------------------
// The project-graph oracle (`uses-project-graph-batch`).
//
// A request describes each project as a value (sources, defines, references,
// assembly name, target, language version); the fsc argument vector is built
// here from one template ([`graphArgv`]), so no raw switch crosses the wire.
// FCS checks a project with each project reference handed to it as an
// `FSharpReference`, the way an IDE does, `compile` builds a project's DLL
// with FCS's own compiler on the same argument vector, and `referenced`
// reports what a dependant reads of a project from source.
//
// Each request is answered from fresh state ([`usesProjectGraphBatchCore`]):
// the checker's caches are dropped before it, and a type provider, whose
// design-time assembly the CLR never unloads, is refused as a reference
// ([`dllAssembly`]). No request reads XML documentation, so FCS's
// path-keyed documentation cache, which nothing clears, reaches no answer;
// and every framework reference is named (`--noframework`), so the
// framework resolver's per-directory choice reaches none either.
// ---------------------------------------------------------------------------

/// One reference of a graph project, in its place in the reference order.
type private GraphReference =
    /// A compiled assembly, by absolute path.
    | Dll of string
    /// A project of the same request, which FCS is handed from source.
    | ProjectRef of string

/// One project of a graph request.
type private GraphProject =
    { Id: string
      AssemblyName: string
      /// `library` or `exe`.
      Target: string
      /// `<major>.<minor>`, passed to `--langversion`.
      LangVersion: string
      /// Absolute, normalised, in Compile order.
      Sources: string[]
      Defines: string[]
      References: GraphReference list }

/// A check request [`parseGraphCheck`] accepted: ids and assembly names
/// unique, every project reference naming a project of the request, no
/// cycle. `Order` is `Check` and every project it reaches, each after the
/// projects it references.
type private ValidGraph =
    { ById: Map<string, GraphProject>
      Order: GraphProject list
      Check: GraphProject }

/// The lowest language version this compiler checks as that version did:
/// FCS's `IsVersionSupported` floor (`languageVersion80`,
/// `LanguageFeatures.fs`), which cannot be asked of FCS itself once
/// [`pinnedLangVersionArgs`] has set `SKIP_VERSION_SUPPORTED_CHECK`.
/// `borzoi_oracle_harness::FCS_SUPPORT_FLOOR` is the same floor, and
/// `referenced_oracle`'s version test holds the two together.
let private graphSupportFloor = "8.0"

/// `<major>.<minor>` as a pair of numbers, for ordering versions.
let private versionKey (version: string) : int * int =
    match version.Split '.' with
    | [| major; minor |] -> int major, int minor
    | _ -> failwithf "invariant: %s is not <major>.<minor>" version

/// Whether `s` is a conditional-compilation symbol: an ASCII letter or `_`,
/// then letters, digits and `_`.
let private isSymbol (s: string) =
    s <> ""
    && (Char.IsAsciiLetter s.[0] || s.[0] = '_')
    && s |> Seq.forall (fun c -> Char.IsAsciiLetterOrDigit c || c = '_')

/// An absolute path, as given: refused unless fully qualified and already
/// normalised, so the path FCS reads is the path the caller wrote.
let private absolutePath (where: string) (e: JsonElement) =
    let path = strictString where e
    if not (Path.IsPathFullyQualified path) || Path.GetFullPath path <> path then
        failwithf "%s: %s is not an absolute, normalised path" where path
    path

/// The assembly a DLL reference is, read from its manifest: a reference is
/// an assembly, not a path, so a file that is not an assembly is refused, and
/// so is one whose manifest name differs from its file's stem (FCS identifies
/// it by the manifest, the request type by the stem). A type provider is
/// refused ([`refuseTypeProvider`]): the CLR never unloads its design-time
/// assembly, so a later request could be answered from it.
let private dllAssembly (where: string) (path: string) : string =
    if not (File.Exists path) then
        failwithf "%s: %s does not exist" where path
    requireRegularFile path
    let notAnAssembly () = failwithf "%s: %s is not an assembly" where path
    // One open and one metadata reader for both the identity and the
    // provider check.
    use stream =
        try File.OpenRead path with _ -> notAnAssembly ()
    use pe = new System.Reflection.PortableExecutable.PEReader(stream)
    let read =
        try
            let md = System.Reflection.Metadata.PEReaderExtensions.GetMetadataReader pe
            if md.IsAssembly then Some(md, md.GetString(md.GetAssemblyDefinition().Name)) else None
        with _ ->
            None
    match read with
    | None -> notAnAssembly ()
    | Some(_, name) when name <> (Path.GetFileNameWithoutExtension path |> Option.ofObj |> Option.defaultValue "") ->
        failwithf "%s: %s is assembly %s, not the one its file name says" where path name
    | Some(md, name) ->
        refuseTypeProviderIn path md
        name

/// Parse one graph project.
let private parseGraphProject (e: JsonElement) : GraphProject =
    let fields =
        strictObject "project" [ "id"; "assemblyName"; "target"; "langVersion"; "sources"; "defines"; "references" ] e
    let id = strictString "id" (required "project" "id" fields)
    if not (isPlainName id) then
        failwithf "project id %A is not a plain name" id
    let where = sprintf "project %s" id
    let assemblyName = strictString (where + " assemblyName") (required where "assemblyName" fields)
    if not (isPlainName assemblyName) then
        failwithf "%s: assembly name %A is not a plain name" where assemblyName
    // FCS hands a project named like FSharp.Core to a dependant from disk
    // (`BackgroundCompiler.getProjectReferences`).
    if String.Equals(assemblyName, "FSharp.Core", StringComparison.OrdinalIgnoreCase) then
        failwithf "%s: a project may not be named FSharp.Core" where
    let target = strictString (where + " target") (required where "target" fields)
    if target <> "library" && target <> "exe" then
        failwithf "%s: target %s is not library or exe" where target
    // A number, never an alias (`latest`, `preview`), whose meaning is this
    // compiler's: the caller parses the same value as the version it names.
    let langVersion = strictString (where + " langVersion") (required where "langVersion" fields)
    match langVersion.Split '.' with
    | [| major; minor |] when
        major <> "" && minor <> "" && Seq.forall Char.IsAsciiDigit major && Seq.forall Char.IsAsciiDigit minor
        ->
        ()
    | _ -> failwithf "%s: language version %A is not <major>.<minor>" where langVersion
    // A number this compiler does not know would be checked under options FCS
    // rewrites, and the answer misattributed to the request's other fields.
    if not (fcsRecognisesLanguageVersion langVersion) then
        failwithf "%s: language version %s is not one this compiler knows" where langVersion
    // Below the support floor this compiler has deleted the version's
    // features and no longer checks as that version did
    // (`docs/ast-versioning-plan.md`, D12).
    if versionKey langVersion < versionKey graphSupportFloor then
        failwithf
            "%s: language version %s is below %s, the lowest this compiler checks as that version did"
            where
            langVersion
            graphSupportFloor
    let sources =
        strictArray (where + " sources") (required where "sources" fields)
        |> List.map (absolutePath (where + " source"))
    if List.isEmpty sources then
        failwithf "%s has no sources" where
    for s in sources do
        if not (s.EndsWith ".fs" || s.EndsWith ".fsi") then
            failwithf "%s: source %s is not a .fs or .fsi file" where s
        // fsc reads an argument that starts `/` with no other `/` as a switch.
        // fsc reads an argument as a switch when it starts `/` with no other
        // `/`, or has a `:` third (a short option, `-r:`, `/r:`).
        if (s.StartsWith "/" && not (s.Substring(1).Contains '/')) || (s.Length > 2 && s.[2] = ':') then
            failwithf "%s: source %s has the shape of a switch" where s
        requireRegularSource s
    if List.length (List.distinct sources) <> List.length sources then
        failwithf "%s: a source is given twice" where
    let defines =
        strictArray (where + " defines") (required where "defines" fields)
        |> List.map (strictString (where + " define"))
    for d in defines do
        if not (isSymbol d) then
            failwithf "%s: define %A is not a symbol" where d
    let references =
        strictArray (where + " references") (required where "references" fields)
        |> List.map (fun r ->
            let rf = strictObject (where + " reference") [ "dll"; "project" ] r
            match List.ofSeq rf.Keys with
            | [ "dll" ] ->
                let path = absolutePath (where + " dll") rf.["dll"]
                dllAssembly (where + " dll") path |> ignore
                Dll path
            | [ "project" ] ->
                let q = strictString (where + " project") rf.["project"]
                if not (isPlainName q) then
                    failwithf "%s: project reference %A is not a plain name" where q
                ProjectRef q
            | _ -> failwithf "%s: a reference is exactly one of dll or project" where)
    if List.length (List.distinct references) <> List.length references then
        failwithf "%s: a reference is given twice" where
    // A DLL's identity is its file's stem; two references (or a reference and
    // the project itself) of one assembly name leave FCS to choose one.
    let dllNames =
        references
        |> List.choose (function
            | Dll path -> Some(Path.GetFileNameWithoutExtension path |> Option.ofObj |> Option.defaultValue "")
            | ProjectRef _ -> None)
    (assemblyName :: dllNames)
    |> List.countBy (fun n -> n.ToLowerInvariant())
    |> List.tryFind (fun (_, n) -> n > 1)
    |> Option.iter (fun (n, _) -> failwithf "%s: two references, or a reference and the project, are assembly %s" where n)
    let cores =
        references
        |> List.filter (function
            | Dll path -> Path.GetFileName path = "FSharp.Core.dll"
            | ProjectRef _ -> false)
    if List.length cores <> 1 then
        failwithf "%s: expected exactly one dll reference to FSharp.Core.dll" where
    { Id = id
      AssemblyName = assemblyName
      Target = target
      LangVersion = langVersion
      Sources = List.toArray sources
      Defines = List.toArray defines
      References = references }

/// Parse a `check` request: `{ op, projects, check }`.
let rec private parseGraphCheck (root: JsonElement) : ValidGraph = parseGraphCheckWith [] root

/// [`parseGraphCheck`], admitting the request fields `extra` too (read by the
/// caller).
and private parseGraphCheckWith (extra: string list) (root: JsonElement) : ValidGraph =
    let fields = strictObject "request" ([ "op"; "projects"; "check" ] @ extra) root
    let projects =
        strictArray "projects" (required "request" "projects" fields) |> List.map parseGraphProject
    let check = strictString "check" (required "request" "check" fields)
    let unique (what: string) (key: GraphProject -> string) =
        projects
        |> List.countBy key
        |> List.tryFind (fun (_, n) -> n > 1)
        |> Option.iter (fun (k, _) -> failwithf "two projects have the %s %s" what k)
    unique "id" (fun p -> p.Id)
    unique "assembly name" (fun p -> p.AssemblyName.ToLowerInvariant())
    let byId = projects |> List.map (fun p -> p.Id, p) |> Map.ofList
    let projectRefs (p: GraphProject) =
        p.References
        |> List.choose (function
            | ProjectRef q -> Some q
            | Dll _ -> None)
    for p in projects do
        for q in projectRefs p do
            if not (byId.ContainsKey q) then
                failwithf "project %s references unknown project %s" p.Id q
        // Unique by assembly identity across DLLs and projects too.
        p.References
        |> List.map (function
            | Dll path -> Path.GetFileNameWithoutExtension path |> Option.ofObj |> Option.defaultValue ""
            | ProjectRef q -> byId.[q].AssemblyName)
        |> List.append [ p.AssemblyName ]
        |> List.countBy (fun n -> n.ToLowerInvariant())
        |> List.tryFind (fun (_, n) -> n > 1)
        |> Option.iter (fun (n, _) ->
            failwithf "project %s: two references, or a reference and the project, are assembly %s" p.Id n)
    let finished = System.Collections.Generic.HashSet<string>()
    let rec visit (onPath: Set<string>) (p: GraphProject) =
        if onPath.Contains p.Id then
            failwithf "project reference cycle through %s" p.Id
        if finished.Add p.Id then
            for q in projectRefs p do
                visit (onPath.Add p.Id) byId.[q]
    for p in projects do
        visit Set.empty p
    let checkedProject =
        match Map.tryFind check byId with
        | Some p -> p
        | None -> failwithf "check names no project of the request: %s" check
    let order = ResizeArray<GraphProject>()
    let placed = System.Collections.Generic.HashSet<string>()
    let rec place (p: GraphProject) =
        if placed.Add p.Id then
            for q in projectRefs p do
                place byId.[q]
            order.Add p
    place checkedProject
    { ById = byId; Order = List.ofSeq order; Check = checkedProject }

/// The directory a checked project's output is named under. Nothing is ever
/// written there, so a dependant's `-r:` to it names no file: FCS can only
/// read the project from source.
let private unwrittenRoot =
    Path.Combine(Path.GetTempPath(), "fcs-dump-graph-unwritten-" + Guid.NewGuid().ToString("N"))

/// The argument vector of `p`, from the one template every graph project is
/// checked and compiled under: no framework but the references, `p`'s
/// language version, target and assembly name (`-o:` under `outDir`), its
/// defines, its references in order (each project reference as the `-r:` of
/// `outputOf` that project), then its sources.
let private graphArgv (p: GraphProject) (outDir: string) (outputOf: string -> string) : string[] =
    [| "--noframework"
       "--targetprofile:netcore"
       // An executable would otherwise embed `default.win32manifest`, which
       // a framework-dependent runtime does not ship.
       "--nowin32manifest"
       yield! pinnedLangVersionArgs (Some p.LangVersion)
       "--target:" + p.Target
       "-o:" + Path.Combine(outDir, p.AssemblyName + ".dll")
       for d in p.Defines do
           "--define:" + d
       for r in p.References do
           match r with
           | Dll path -> "-r:" + path
           | ProjectRef q -> "-r:" + outputOf q
       yield! p.Sources |]

/// FCS options for every project of `graph` that `Check` reaches, each with
/// its project references as `FSharpReference`s whose output is under
/// [`unwrittenRoot`].
let private graphOptions (graph: ValidGraph) =
    let dirOf id = Path.Combine(unwrittenRoot, id)
    let outputOf id =
        Path.Combine(dirOf id, graph.ById.[id].AssemblyName + ".dll")
    let built = System.Collections.Generic.Dictionary<string, FSharpProjectOptions>()
    for p in graph.Order do
        let argv = graphArgv p (dirOf p.Id) outputOf
        built.[p.Id] <-
            { ProjectFileName = Path.Combine(dirOf p.Id, p.Id + ".fsproj")
              ProjectId = None
              SourceFiles = p.Sources
              OtherOptions = argv |> Array.filter (fun a -> not (Array.contains a p.Sources))
              ReferencedProjects =
                p.References
                |> List.choose (function
                    | ProjectRef q -> Some(FSharpReferencedProject.FSharpReference(outputOf q, built.[q]))
                    | Dll _ -> None)
                |> List.toArray
              IsIncompleteTypeCheckEnvironment = false
              UseScriptResolutionRules = false
              LoadTime = DateTime(2000, 1, 1)
              UnresolvedReferences = None
              OriginalLoadReferences = []
              Stamp = None }
    built, outputOf

// FCS resolves exactly the references the request names: an assembly it
// found by itself (one the request left out) would make an incomplete
// reference set look complete, on both sides of a comparison.
let private requireResolvedSet (graph: ValidGraph) (p: GraphProject) (results: FSharpCheckProjectResults) =
    let dlls =
        p.References
        |> List.choose (function
            | Dll path -> Some(Path.GetFullPath path)
            | ProjectRef _ -> None)
        |> set
    let fromSource =
        p.References
        |> List.choose (function
            | ProjectRef q -> Some graph.ById.[q].AssemblyName
            | Dll _ -> None)
        |> set
    let mutable seenDlls = Set.empty
    let mutable seenProjects = Set.empty
    let unnamed (message: string) =
        raise (OracleRefusal("UnnamedReference", message))
    for a in results.ProjectContext.GetReferencedAssemblies() do
        match a.FileName with
        | Some file when dlls.Contains(Path.GetFullPath file) -> seenDlls <- seenDlls.Add(Path.GetFullPath file)
        | Some file when File.Exists file ->
            unnamed (sprintf "project %s: FCS resolved assembly %s (%s), which the request does not name" p.Id a.SimpleName file)
        | _ when fromSource.Contains a.SimpleName -> seenProjects <- seenProjects.Add a.SimpleName
        | _ ->
            unnamed (sprintf "project %s: FCS resolved assembly %s (%A), which the request does not name" p.Id a.SimpleName a.FileName)
    // And every reference the request names is one FCS imported: a
    // project reference as the in-memory assembly it reads from source,
    // a DLL by its file.
    let missing = Set.union (dlls - seenDlls) (fromSource - seenProjects)
    if not missing.IsEmpty then
        failwithf "invariant: project %s: FCS did not import %A" p.Id (Set.toList missing)

/// A `check` request's response.
let private respondGraphCheck (checker: FSharpChecker) (root: JsonElement) =
    let graph = parseGraphCheck root
    if Directory.Exists unwrittenRoot then
        failwithf "invariant: %s exists, so a project reference could be read from disk" unwrittenRoot
    let built, outputOf = graphOptions graph
    // Through the guarded project check every project-check oracle uses
    // ([`checkProjectNow`]): its source text read once, sources FCS would
    // conflate and line directives refused, unreadable references refused,
    // for the checked project and every project it reaches from source.
    let checkedResults, release =
        // The dispatcher already cleared FCS's caches for this request, so
        // no reference digest is needed to decide it.
        checkProjectNowWith false checker built.[graph.Check.Id] "fcs-dump-uses-project-graph"
    try
    let projectResults (opts: FSharpProjectOptions) =
        checker.ParseAndCheckProject(opts, userOpName = "fcs-dump-uses-project-graph")
        |> Async.RunSynchronously
    let referenced = graph.Order |> List.filter (fun p -> p.Id <> graph.Check.Id)
    // Every producer is read from source: a reference FCS read from its DLL
    // instead finds no file, and the answer would look clean. The request
    // type cannot ask for a type provider, so anything else is an invariant
    // violation, not a refusal.
    for p in referenced do
        match assemblyDataAvailable checker built.[p.Id] (outputOf p.Id) with
        | Ok true -> ()
        | Ok false -> failwithf "invariant: FCS reads project %s from its DLL, not from source" p.Id
        | Error why -> failwithf "invariant: cannot tell whether FCS reads project %s from source: %s" p.Id why
    let referenced =
        referenced
        |> List.map (fun p ->
            {| Id = p.Id
               AssemblyName = p.AssemblyName
               Diagnostics =
                let results = projectResults built.[p.Id]
                requireResolvedSet graph p results
                results.Diagnostics |> Array.map projectDiagnostic |})
        |> List.toArray
    requireResolvedSet graph graph.Check checkedResults
    // The records come from the whole-project check ([`projectCheckRecords`]),
    // the check FCS's compile agrees with; `Diagnostics` is every diagnostic
    // of that check, those in no file included.
    let records = projectCheckRecords (fun _ -> projectSymbolUse) checkedResults graph.Check.Sources
    {| Files = records.Files
       Diagnostics = checkedResults.Diagnostics |> Array.map projectDiagnostic
       Referenced = referenced |}
    finally
        release ()

/// A defect a test plants to show it would catch one
/// (`crates/sema/tests/all/referenced_oracle.rs`), named by
/// `BORZOI_FCS_DUMP_PLANT` when `uses-project-graph-batch` starts. Nothing
/// else sets it.
type private PlantedDefect =
    /// Unset or empty: none.
    | NoPlant
    /// `referenced-cache`: the `referenced` op answers a target id it
    /// answered before from that earlier answer, a cache that crosses
    /// requests.
    | ReferencedCache
    /// `compile-refusal`: the `compile` op records a refusal
    /// ([`fcsRefusals`]) once the compiler returns, as one FCS swallowed and
    /// went on from would be.
    | CompileRefusal

/// The [`PlantedDefect`] `BORZOI_FCS_DUMP_PLANT` names; any other value
/// fails.
let private plantedDefect () : PlantedDefect =
    match Environment.GetEnvironmentVariable "BORZOI_FCS_DUMP_PLANT" with
    | null
    | "" -> NoPlant
    | "referenced-cache" -> ReferencedCache
    | "compile-refusal" -> CompileRefusal
    | other -> failwithf "BORZOI_FCS_DUMP_PLANT=%s names no defect this oracle plants" other

/// A `compile` request's response: `{ op, project, outDir }`. The project's
/// references must all be DLLs; FCS's compiler builds it on [`graphArgv`]'s
/// argument vector, writing `<outDir>/<assemblyName>.dll`.
let private respondGraphCompile (planted: PlantedDefect) (checker: FSharpChecker) (root: JsonElement) =
    let fields = strictObject "request" [ "op"; "project"; "outDir" ] root
    let p = parseGraphProject (required "request" "project" fields)
    let outDir = absolutePath "outDir" (required "request" "outDir" fields)
    if p.References |> List.exists (function ProjectRef _ -> true | Dll _ -> false) then
        failwithf "project %s: a compiled project references DLLs only" p.Id
    // The bytes of each source as the check reads them: a source saved
    // between the check and the compile would give a DLL of text the check
    // never saw, so the compile's result is refused then. A source edited and
    // restored while the compiler runs is not seen: the oracle requires its
    // inputs to hold still during a request.
    let digestOf (path: string) =
        Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(File.ReadAllBytes path))
    let checkedText = p.Sources |> Array.map digestOf
    // The check's verdict first: the project as a check request is refused
    // exactly where a compile must be (an assembly the request does not
    // name, a source the project check cannot describe), whether or not the
    // compile would have written a DLL.
    let alone = { ById = Map.ofList [ p.Id, p ]; Order = [ p ]; Check = p }
    let built, _ = graphOptions alone
    let results, release = checkProjectNowWith false checker built.[p.Id] "fcs-dump-graph-compile"
    try
        requireResolvedSet alone p results
    finally
        release ()
    Directory.CreateDirectory outDir |> ignore
    // Compiled into a staging directory and moved into place only once
    // validated, so a refused compile never replaces an earlier good DLL.
    let staging = Path.Combine(outDir, ".staging-" + Guid.NewGuid().ToString("N"))
    Directory.CreateDirectory staging |> ignore
    try
    let argv = graphArgv p staging (fun q -> failwithf "unreachable project reference %s" q)
    let diagnostics, failure =
        checker.Compile(Array.append [| "fsc.exe" |] argv, userOpName = "fcs-dump-graph-compile")
        |> Async.RunSynchronously
    if planted = CompileRefusal then
        fcsRefusals.Add "a refusal planted after the compile (BORZOI_FCS_DUMP_PLANT=compile-refusal)"
    if p.Sources |> Array.map digestOf <> checkedText then
        failwithf "project %s: a source changed between the check and the compile" p.Id
    // A source error comes back as diagnostics *and* an exception; only an
    // exception with no error diagnostic is a compiler failure.
    let errors =
        diagnostics |> Array.exists (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    match failure with
    | Some ex when not errors -> failwithf "project %s: the compiler failed: %s" p.Id ex.Message
    | _ -> ()
    // The DLL only when this compile wrote it: a failed compile leaves any
    // earlier one in place, which is not this request's artefact.
    let staged: string | null =
        if errors || failure.IsSome then null else Path.Combine(staging, p.AssemblyName + ".dll")
    // The DLL references exactly assemblies the request names: one the
    // compiler found by itself would make an incomplete reference set look
    // complete. Read from the DLL it wrote.
    match staged with
    | null -> ()
    | dll ->
        // Each DLL reference's assembly name is its file's stem: the request's
        // parse held its manifest to that ([`dllAssembly`]).
        let named =
            p.References
            |> List.choose (function
                | Dll path -> Path.GetFileNameWithoutExtension path |> Option.ofObj
                | ProjectRef _ -> None)
            |> set
        use stream = File.OpenRead dll
        use pe = new System.Reflection.PortableExecutable.PEReader(stream)
        let md = System.Reflection.Metadata.PEReaderExtensions.GetMetadataReader pe
        for h in md.AssemblyReferences do
            let name = md.GetString(md.GetAssemblyReference(h).Name)
            if not (named.Contains name) then
                failwithf "project %s: the compile referenced assembly %s, which the request does not name" p.Id name
    let output: string | null =
        match staged with
        | null -> null
        | dll ->
            // A compile during which FCS was refused a file is not the
            // compile asked for, so it replaces nothing; [`writeAnswer`]
            // refuses the answer too, and clears the checkers.
            match fcsRefusal () with
            | Some message -> failwith message
            | None -> ()
            let final = Path.Combine(outDir, p.AssemblyName + ".dll")
            File.Move(dll, final, true)
            final
    {| Diagnostics = diagnostics |> Array.map projectDiagnostic
       Output = output |}
    finally
        Directory.Delete(staging, true)

/// Tolerant, per-file census driver for the Phase-3 scoping measurement
/// (`crates/sema/tests/uses_census.rs`). Reads source paths from stdin, one per
/// line, and for each type-checks it *in isolation* as a single-file project
/// against the SDK reference set ([`singleFileOptions`]), then emits one
/// compact JSON line
/// `{ Path, Ok, Error, HasCheckErrors, References, Uses: [classified-use] }`.
///
/// `References` is every assembly the file was checked against (the `-r:`
/// switches, `BORZOI_FCS_EXTRA_REFS` included; empty where no check ran), so
/// a consumer can resolve under exactly the reference set the oracle used
/// rather than a set it assembled by hand and hopes agrees.
///
/// Unlike `uses` / `uses-project`, this NEVER aborts on a type error. A corpus
/// file checked without its siblings cannot resolve cross-file names, but
/// `GetAllUsesOfAllSymbolsInFile` still returns every use FCS *could* resolve
/// (locals, parameters, same-file definitions, FSharp.Core / BCL members) —
/// exactly the population the census measures. The member-needing fraction is
/// therefore a *lower bound* (cross-file member targets on unresolved sibling
/// types drop out), but the hardness split *among resolved members* (overloaded
/// / extension vs simple) is intrinsic to each symbol and so unbiased.
let private dumpUsesCensusBatchCore () =
    let options = buildOptionsCompact ()
    let checker = liveChecker (FSharpChecker.Create())
    let sdkOptions = System.Collections.Generic.Dictionary<string, FSharpProjectOptions>()

    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let path = (Option.ofObj line |> Option.defaultValue "").Trim()
        if path <> "" then
            let absolute = Path.GetFullPath path
            let json =
                try
                    match singleFileOptions checker sdkOptions absolute "fcs-dump-census.fsproj" with
                    | Error message ->
                        JsonSerializer.Serialize(
                            {| Path = path
                               Ok = false
                               Error = message
                               HasCheckErrors = false
                               References = ([||]: string[])
                               Uses = ([||]: obj[]) |}, options)
                    | Ok projOpts ->
                        let references =
                            projOpts.OtherOptions
                            |> Array.filter (fun o -> o.StartsWith "-r:")
                            |> Array.map (fun o -> o.Substring 3)
                        let sourceText = SourceText.ofString (readRegularText absolute)
                        let parseResults, checkAnswer =
                            checker.ParseAndCheckFileInProject(
                                absolute, 0, sourceText, projOpts, userOpName = "fcs-dump-census")
                            |> Async.RunSynchronously
                        refuseReferenceDirectives absolute parseResults.ParseTree
                        match checkAnswer with
                        | FSharpCheckFileAnswer.Succeeded r ->
                            let hasCheckErrors =
                                r.Diagnostics
                                |> Array.exists (fun d ->
                                    d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
                            let uses =
                                r.GetAllUsesOfAllSymbolsInFile()
                                |> Seq.map projectSymbolUseCensus
                                |> Seq.toArray
                            JsonSerializer.Serialize(
                                {| Path = path
                                   Ok = true
                                   Error = ""
                                   HasCheckErrors = hasCheckErrors
                                   References = references
                                   Uses = uses |}, options)
                        | FSharpCheckFileAnswer.Aborted ->
                            JsonSerializer.Serialize(
                                {| Path = path
                                   Ok = false
                                   Error = "type-check aborted"
                                   HasCheckErrors = false
                                   References = ([||]: string[])
                                   Uses = ([||]: obj[]) |}, options)
                with ex ->
                    JsonSerializer.Serialize(
                        {| Path = path
                           Ok = false
                           Error = ex.Message
                           HasCheckErrors = false
                           References = ([||]: string[])
                           Uses = ([||]: obj[]) |}, options)
            writeAnswer
                (fun message ->
                    JsonSerializer.Serialize(
                        {| Path = path
                           Ok = false
                           Error = message
                           HasCheckErrors = false
                           References = ([||]: string[])
                           Uses = ([||]: obj[]) |}, options))
                json
        line <- Console.In.ReadLine()

/// Batch census driver on a large-stack thread, mirroring [`dumpAstBatch`]:
/// type-checking a deeply-nested file can recurse far enough to overflow the
/// default 1 MB stack and kill the whole batch, so give it 512 MB of headroom.
let private dumpUsesCensusBatch () =
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try
                    dumpUsesCensusBatchCore ()
                with ex ->
                    captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

/// Project-mode sibling of [`dumpUsesCensusBatchCore`]: type-check the
/// Compile-ordered paths from stdin as a *single project* (cross-file names
/// resolve), then emit one `{ Path, Ok, HasCheckErrors, Uses }` JSON line per
/// file with the same classified-use shape. The unbiased counterpart for the
/// Phase-3 census's
/// isolation-bias probe (`crates/sema/tests/uses_census_project.rs`): running a
/// real project's files this way *and* standalone, on the same set, exposes how
/// many member accesses the standalone batch loses to unresolved siblings.
///
/// References come from script resolution on the first file (FSharp.Core + the
/// runtime ref pack) plus `BORZOI_FCS_EXTRA_REFS`, exactly as
/// [`dumpUsesProject`]. A genuinely missing dependency only *depresses* the
/// in-project count, so the measured bias stays a conservative lower bound.
let private dumpUsesCensusProjectCore () =
    let options = buildOptionsCompact ()

    let paths =
        let acc = ResizeArray<string>()
        let mutable line = Console.In.ReadLine()
        while not (isNull line) do
            let p = (Option.ofObj line |> Option.defaultValue "").Trim()
            if p <> "" then acc.Add(Path.GetFullPath p)
            line <- Console.In.ReadLine()
        acc.ToArray()

    if Array.isEmpty paths then
        failwith "fcs-dump uses-census-project: no source files on stdin"

    let checker = liveChecker (FSharpChecker.Create())

    let scriptOpts, _scriptDiags =
        projectScriptOptions checker paths.[0] (readRegularText paths.[0]) [||]

    let otherOptions =
        scriptOpts.OtherOptions
        |> Array.filter (fun o -> o.StartsWith("-") || o.StartsWith("/"))
        |> fun switches -> Array.append switches (extraRefArgs ())

    let projOpts =
        { scriptOpts with
            ProjectFileName =
                let dir = Option.ofObj (Path.GetDirectoryName(paths.[0])) |> Option.defaultValue "."
                Path.Combine(dir, "fcs-dump-census-project.fsproj")
            SourceFiles = paths
            OtherOptions = otherOptions
            UseScriptResolutionRules = false }

    for absolute in paths do
        let json =
            try
                let sourceText = SourceText.ofString (readRegularText absolute)
                let _parse, checkAnswer =
                    checker.ParseAndCheckFileInProject(
                        absolute, 0, sourceText, projOpts, userOpName = "fcs-dump-census-project")
                    |> Async.RunSynchronously
                match checkAnswer with
                | FSharpCheckFileAnswer.Succeeded r ->
                    let hasCheckErrors =
                        r.Diagnostics
                        |> Array.exists (fun d ->
                            d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
                    let uses =
                        r.GetAllUsesOfAllSymbolsInFile()
                        |> Seq.map projectSymbolUseCensus
                        |> Seq.toArray
                    JsonSerializer.Serialize(
                        {| Path = absolute
                           Ok = true
                           Error = ""
                           HasCheckErrors = hasCheckErrors
                           Uses = uses |}, options)
                | FSharpCheckFileAnswer.Aborted ->
                    JsonSerializer.Serialize(
                        {| Path = absolute
                           Ok = false
                           Error = "type-check aborted"
                           HasCheckErrors = false
                           Uses = ([||]: obj[]) |}, options)
            with ex ->
                JsonSerializer.Serialize(
                    {| Path = absolute
                       Ok = false
                       Error = ex.Message
                       HasCheckErrors = false
                       Uses = ([||]: obj[]) |}, options)
        Console.Out.WriteLine(json)
        Console.Out.Flush()

let private dumpUsesCensusProject () =
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try
                    dumpUsesCensusProjectCore ()
                with ex ->
                    captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

// ============================================================================
// Expression-type dump (sema type-inference oracle / Phase-3 type census)
// ============================================================================

/// Whether a member is overloaded: its declaring entity holds more than one
/// member of the same logical name. Computed structurally — mirroring
/// `projectSymbolUseCensus`'s `isOverloaded` — so it reflects the *symbol*, not
/// the use site, and stays meaningful when a corpus file is checked without its
/// siblings.
let private isOverloadedMember (m: FSharpMemberOrFunctionOrValue) : bool =
    try
        match m.DeclaringEntity with
        | Some e ->
            let nm = m.LogicalName
            (e.MembersFunctionsAndValues
             |> Seq.filter (fun x -> (try x.LogicalName = nm with _ -> false))
             |> Seq.length) > 1
        | None -> false
    with _ -> false

/// Classify one *elaborated* expression node by the machinery a resolver needs
/// to assign it a type — the type-side analogue of `projectSymbolUseCensus`'s
/// name-resolution taxonomy. The Rust census (`crates/sema/tests/types_census.rs`)
/// folds these tags into literal / HM-spine / member-lookup / hard-pile buckets.
///
/// The tree is FCS's *reduced* typed tree (pattern matches lowered to decision
/// trees, pipelines/CEs/optional-args desugared), so the population is the
/// elaborated-node set, not the source-syntax set — stated as a bias on the
/// census, exactly as the uses census states its isolation/corpus biases.
let private classifyExpr (e: FSharpExpr) : string =
    let g (m: FSharpMemberOrFunctionOrValue) f = try f m with _ -> false
    let callTag (m: FSharpMemberOrFunctionOrValue) =
        if not (g m (fun m -> m.IsMember)) then
            // A module-bound `let` value compiles to a property getter, so a
            // *reference* to one is reified as `Call(None, getter, …)` with no
            // parameter groups — a lexical leaf, not a function application.
            // Split it out so `call:function` means a genuine call.
            let isFunc = try m.CurriedParameterGroups.Count > 0 with _ -> false
            if isFunc then "call:function" else "value:module"
        elif g m (fun m -> m.IsExtensionMember) then "call:extension"
        elif g m (fun m -> m.IsInstanceMember) then
            if isOverloadedMember m then "call:instance-overloaded" else "call:instance"
        elif isOverloadedMember m then "call:static-overloaded"
        else "call:static"
    match e with
    | Const _ -> "const"
    | Value _ -> "value"
    | TraitCall _ -> "trait-call"
    | Call(_, m, _, _, _) -> callTag m
    | NewObject(m, _, _) -> if isOverloadedMember m then "new-object-overloaded" else "new-object"
    | Application _ -> "application"
    | Lambda _ -> "lambda"
    | TypeLambda _ -> "type-lambda"
    | FSharpFieldGet(objOpt, _, _) ->
        match objOpt with
        | Some _ -> "field-get:instance"
        | None -> "field-get:static"
    | AnonRecordGet _ -> "anon-record-get"
    | UnionCaseGet _ -> "union-case-get"
    | IfThenElse _ -> "if"
    | Let _ -> "let"
    | LetRec _ -> "let-rec"
    | NewTuple _ -> "new-tuple"
    | NewRecord _ -> "new-record"
    | NewAnonRecord _ -> "new-anon-record"
    | NewUnionCase _ -> "new-union-case"
    | NewArray _ -> "new-array"
    | NewDelegate _ -> "new-delegate"
    | Coerce _ -> "coerce"
    | TypeTest _ -> "type-test"
    | Sequential _ -> "sequential"
    | TupleGet _ -> "tuple-get"
    | DecisionTree _ -> "decision-tree"
    | DecisionTreeSuccess _ -> "decision-tree-success"
    | TryWith _ -> "try-with"
    | TryFinally _ -> "try-finally"
    | WhileLoop _ -> "while"
    | FastIntegerForLoop _ -> "for"
    | ObjectExpr _ -> "object-expr"
    | Quote _ -> "quote"
    | ThisValue _ -> "this-value"
    | BaseValue _ -> "base-value"
    | DefaultValue _ -> "default-value"
    | ValueSet _ -> "value-set"
    | AddressOf _ -> "address-of"
    | AddressSet _ -> "address-set"
    | FSharpFieldSet _ -> "field-set"
    | UnionCaseTag _ -> "union-case-tag"
    | UnionCaseTest _ -> "union-case-test"
    | UnionCaseSet _ -> "union-case-set"
    | WitnessArg _ -> "witness-arg"
    | ILFieldGet(objOpt, _, _) ->
        // A .NET field read: an *instance* read needs the receiver type to find
        // the field (member lookup), exactly like `FSharpFieldGet`.
        match objOpt with
        | Some _ -> "il-field-get:instance"
        | None -> "il-field-get:static"
    | ILFieldSet _ -> "il-field-set"
    | ILAsm _ -> "il-asm"
    | _ -> "other"

/// A leaf declaration whose typed tree FCS could not convert to the public
/// [`FSharpExpr`] view, reported alongside a per-declaration dump instead of
/// sinking the whole file.
///
/// The conversion is not total over a file that checked with errors. It
/// re-solves each call's witness arguments (`GetWitnessArgs`), and a call whose
/// type arguments violate a constraint — `g = g` with `g : int -> int`, a
/// `[<NoEquality>]` record compared — throws the solver's error again as a
/// `ReportedError`; a pattern match FCS recovered from throws `"error
/// recovery"`. Either aborts every node of that declaration, and only that one:
/// conversion runs per binding body.
///
/// `Range` spans the binder's declaration location through its body's range (an
/// `InitAction`, its own range): a span inside the source declaration, not its
/// extent — what precedes the name lies outside it, and a body opening with a
/// local `let` reports only that binding — from which a consumer finds the
/// declaration. `InFile` is `false` when no part of that range is a real
/// location in this file; such a declaration cannot be localised, and a
/// consumer must treat the whole file as ungraded.
type private UnconvertedDeclaration =
    { Range: range
      InFile: bool
      Name: string
      Message: string }

/// Run `convert` over each leaf declaration of `impl` — a value, function or
/// member binding, or a module-level `do`, with nested modules flattened — in
/// source order, keeping what each converted declaration produced and recording
/// each one whose conversion threw as an [`UnconvertedDeclaration`].
///
/// A declaration's output is kept whole or not at all: `convert` must return
/// everything it found rather than emit as it walks, or a declaration that
/// throws half-way through would leave a partial set of records indistinguishable
/// from a complete one.
let private convertPerDeclaration
    (impl: FSharpImplementationFileContents)
    (convert: FSharpImplementationFileDeclaration -> 'T list)
    : 'T list * UnconvertedDeclaration list =
    let inThisFile (r: range) =
        r.FileName = impl.FileName
        && not (r.StartLine = r.EndLine && r.StartColumn = r.EndColumn)
    let unconverted (d: FSharpImplementationFileDeclaration) (ex: exn) =
        let candidates, name =
            match d with
            | FSharpImplementationFileDeclaration.MemberOrFunctionOrValue(mfv, _, body) ->
                let decl = try [ mfv.DeclarationLocation ] with _ -> []
                decl @ [ body.Range ], (try mfv.LogicalName with _ -> "")
            | FSharpImplementationFileDeclaration.InitAction e -> [ e.Range ], ""
            | FSharpImplementationFileDeclaration.Entity(e, _) -> [ e.DeclarationLocation ], e.DisplayName
        let located = candidates |> List.filter inThisFile
        match located with
        | [] ->
            { Range = List.head candidates; InFile = false; Name = name; Message = ex.Message }
        | r :: rest ->
            { Range = List.fold Range.unionRanges r rest; InFile = true; Name = name; Message = ex.Message }
    let rec walk (d: FSharpImplementationFileDeclaration) : 'T list * UnconvertedDeclaration list =
        match d with
        | FSharpImplementationFileDeclaration.Entity(_, sub) ->
            let parts = List.map walk sub
            List.collect fst parts, List.collect snd parts
        | _ ->
            match (try Ok(convert d) with ex -> Error ex) with
            | Ok xs -> xs, []
            | Error ex -> [], [ unconverted d ex ]
    let parts = List.map walk impl.Declarations
    List.collect fst parts, List.collect snd parts

/// The `types` dump's warnings, `{ Line, Code }` each, for a consumer that
/// grades a cell by what FCS said about it: FS0064 ("less generic than
/// indicated by the type annotations") marks a written type variable the body
/// fixed.
let private warningRecords (diags: FSharp.Compiler.Diagnostics.FSharpDiagnostic[]) =
    diags
    |> Array.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Warning)
    |> Array.map (fun d -> {| Line = d.StartLine; Code = d.ErrorNumber |})

/// Walk one implementation file's typed tree, emitting `{ Range, Kind, Type,
/// TypeCanon }` for every expression node carrying a real source location in
/// *this* file, and the declarations whose typed tree could not be converted
/// (see [`convertPerDeclaration`]). `canonical` controls whether the
/// (exception-prone) `TypeCanon` field is computed: the single-file `types`
/// oracle needs it for the inference differential; the whole-corpus
/// `types-census-batch` does not and passes `false` to avoid the per-node
/// exception cost.
///
/// Two filters keep the population hover-faithful rather than tree-faithful:
///   * Compiler-synthesised nodes (range in another file, or zero-width) are
///     dropped — they are not hover targets.
///   * Nodes sharing an *identical* source range are de-duplicated, keeping the
///     first seen. The walk is pre-order, so that is the outermost node — the
///     one a hover at that span resolves to. This collapses the elaboration
///     fan-out of `inline` operators (e.g. `a + b` reifies `op_Addition` as a
///     stack of same-range lambdas/applications) down to the single source
///     expression, so the census counts source spans, not IL-shaped artifacts.
let private collectExprTypes (canonical: bool) (impl: FSharpImplementationFileContents) =
    let node (e: FSharpExpr) =
        let r = e.Range
        let zeroWidth = r.StartLine = r.EndLine && r.StartColumn = r.EndColumn
        if r.FileName = impl.FileName && not zeroWidth then
            Some(struct (r.StartLine, r.StartColumn, r.EndLine, r.EndColumn), e)
        else
            None
    // Pre-order, so the first node at a range is the outermost one. Only the
    // ranges are gathered here: rendering waits until the declaration has
    // converted whole.
    let convert (d: FSharpImplementationFileDeclaration) =
        let found = ResizeArray<_>()
        let rec walkExpr (e: FSharpExpr) =
            node e |> Option.iter found.Add
            for sub in e.ImmediateSubExpressions do
                walkExpr sub
        match d with
        | FSharpImplementationFileDeclaration.MemberOrFunctionOrValue(_, _, body) -> walkExpr body
        | FSharpImplementationFileDeclaration.InitAction e -> walkExpr e
        | FSharpImplementationFileDeclaration.Entity _ -> ()
        List.ofSeq found
    let nodes, unconverted = convertPerDeclaration impl convert
    let seen = System.Collections.Generic.HashSet<struct (int * int * int * int)>()
    let exprs =
        [| for (key, e) in nodes do
               if seen.Add(key) then
                   let canon = if canonical then renderTypeCanonical e.Type else ""
                   {| Range = e.Range
                      Kind = classifyExpr e
                      Type = renderExprType e.Type
                      TypeCanon = canon |} |]
    exprs, Array.ofList unconverted

/// Type-check a single file *as a script* with `keepAssemblyContents = true`
/// (so the elaborated typed tree is retained) and return its
/// [`FSharpImplementationFileContents`] **together with the check's own
/// diagnostics**. `label` names the caller in error messages. Fails hard (as a
/// single-file oracle should) if *script resolution* errors, the check aborts,
/// or no implementation file comes back — but **type** errors are returned, not
/// thrown: a file FCS could not fully check still yields a (partial) elaborated
/// tree, which is exactly the population the oracles measure.
///
/// The diagnostics matter to the OV-9 differential
/// (`crates/sema/tests/overload_corpus_diff.rs`) and they are load-bearing, not
/// decoration: **an elaborated `Call` node does not mean FCS *resolved* the
/// call.** FCS's single-`IsCandidate` shortcut
/// (`docs/overload-resolution-plan.md` §2.2) commits the lone arity-surviving
/// candidate with **no applicability test**, so `M("x")` against a sole
/// `M(int)` still elaborates a `Call` to `M(int)` — while raising an argument
/// type error. A consumer that reads "FCS chose this overload, therefore FCS
/// found it applicable" is wrong on exactly those sites; the error lines are how
/// it tells the two apart.
let private checkScriptImplFileWithDiags
    (label: string)
    (absolute: string)
    : FSharpImplementationFileContents * FSharp.Compiler.Diagnostics.FSharpDiagnostic[] =
    let text = readRegularText absolute
    let sourceText = SourceText.ofString text
    let checker = liveChecker (FSharpChecker.Create(keepAssemblyContents = true))

    let opts0, scriptDiags =
        scriptOptions checker absolute sourceText [||]

    let opts =
        { opts0 with
            OtherOptions = Array.append opts0.OtherOptions (extraRefArgs ()) }

    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "
        failwithf "fcs-dump %s: script resolution failed: %s" label summary

    let _parseResults, checkAnswer =
        checker.ParseAndCheckFileInProject(
            absolute, 0, sourceText, opts, userOpName = "fcs-dump-" + label)
        |> Async.RunSynchronously

    let checkResults =
        match checkAnswer with
        | FSharpCheckFileAnswer.Succeeded r -> r
        | FSharpCheckFileAnswer.Aborted -> failwithf "fcs-dump %s: type-check aborted" label

    match checkResults.ImplementationFile with
    | Some impl -> impl, checkResults.Diagnostics
    | None ->
        failwithf "fcs-dump %s: no implementation file (keepAssemblyContents not honoured?)" label

/// [`checkScriptImplFileWithDiags`] without the diagnostics, for a caller that
/// makes no claim resting on whether the check was clean.
let private checkScriptImplFile (label: string) (absolute: string) : FSharpImplementationFileContents =
    fst (checkScriptImplFileWithDiags label absolute)

/// Dump every typed expression node FCS produces for a single file, as the
/// oracle for the `sema` type-inference layer (Phase 3) and the type census.
let private dumpTypes (absolute: string) =
    let impl, diags = checkScriptImplFileWithDiags "types" absolute
    let exprs, unconverted = collectExprTypes true impl
    // The typed tree omits an expression FCS could not check, so a consumer
    // asserting "every type we produced, FCS confirms" needs to know which lines
    // errored — and which declarations went unconverted — before it can read a
    // missing node as a disagreement.
    let errors =
        diags
        |> Array.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
        |> Array.map (fun d ->
            {| Line = d.StartLine
               Code = d.ErrorNumber
               Message = d.Message |})
    let payload =
        {| File = absolute
           Exprs = exprs
           Errors = errors
           Warnings = warningRecords diags
           Unconverted = unconverted |}
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// The kinds of constraint the type parameters of `t` carry, deduplicated and
/// sorted: `equality`, `comparison`, or `other` for any other kind; `unknown`
/// when the walk could not finish. `TypeCanon` renders a type parameter by name
/// alone, so `'a -> 'a -> System.Boolean` reads the same with and without
/// `when 'a : equality`; this is what tells the two apart.
let private typarConstraints (t: FSharpType) : string[] =
    try
        let seen = System.Collections.Generic.HashSet<string>()
        let kinds = System.Collections.Generic.SortedSet<string>()
        let rec walk (t: FSharpType) =
            if t.IsGenericParameter then
                let tp = t.GenericParameter
                if seen.Add tp.Name then
                    for c in tp.Constraints do
                        kinds.Add(
                            if c.IsEqualityConstraint then "equality"
                            elif c.IsComparisonConstraint then "comparison"
                            else "other")
                        |> ignore
            else
                for a in t.GenericArguments do
                    walk a
        walk t
        Array.ofSeq kinds
    with _ ->
        [| "unknown" |]

/// Walk one implementation file's typed tree, emitting `{ Range, Name,
/// TypeCanon, TyparConstraints }` for every **binder** — a value / function / member declaration,
/// each of its curried parameters, and each source-written expression-level
/// `let` local in its body — carrying a real source location in this file. The
/// oracle for Phase-3 *binder-type* inference
/// (`crates/sema/tests/all/infer_binder_types_diff.rs`): a function value has no
/// expression node of its own (its type lives on the binder), so the expression
/// [`collectExprTypes`] oracle cannot reach it — this dumps the binder side
/// directly. `Range` is the binder's declaration location, matching the
/// `sema` resolver's `Def::range`, so the two are keyed the same way.
let private collectBinderTypes (impl: FSharpImplementationFileContents) =
    let record (mfv: FSharpMemberOrFunctionOrValue) =
        // `.DeclarationLocation` / `.FullType` can throw on a broken symbol;
        // stay tolerant (skip it) rather than fail the whole dump.
        try
            let r = mfv.DeclarationLocation
            let zeroWidth = r.StartLine = r.EndLine && r.StartColumn = r.EndColumn
            if r.FileName = impl.FileName && not zeroWidth then
                let canon = try renderTypeCanonical mfv.FullType with _ -> ""
                Some
                    {| Range = r
                       Name = mfv.LogicalName
                       TypeCanon = canon
                       TyparConstraints = typarConstraints mfv.FullType |}
            else
                None
        with _ -> None
    // An expression-level `let … in` (and `let rec … in`) binds a local value
    // that is a binder in its own right, with a declaration range in this file —
    // but it lives inside a declaration's *body*, not in the declaration list, so
    // the body is walked for it. Compiler-generated locals (a pattern's
    // `patternInput`, a match temporary) are not source binders and are skipped:
    // one can share a source range with a real binder of a different type.
    let local (v: FSharpMemberOrFunctionOrValue) =
        let generated = try v.IsCompilerGenerated with _ -> true
        if generated then None else record v
    // A declaration's binders are gathered whole before any is kept: walking the
    // body converts it, which can throw (see [`convertPerDeclaration`]), and the
    // binder and its parameters must then go unreported with it rather than
    // stand as a partial answer for a declaration the dump did not finish.
    let convert (d: FSharpImplementationFileDeclaration) =
        let found = ResizeArray<_>()
        let rec walkLocals (e: FSharpExpr) =
            match e with
            | Let((v, _, _), _) -> local v |> Option.iter found.Add
            | LetRec(binds, _) ->
                for (v, _, _) in binds do
                    local v |> Option.iter found.Add
            // A match's pattern variables: FCS's decision compiler binds a
            // variable either by a `let` in its target (`Some v`) or as one of
            // the target's own variables (`Some (Some v)`), so both are read.
            | DecisionTree(_, targets) ->
                for (vars, _) in targets do
                    for v in vars do
                        local v |> Option.iter found.Add
            | _ -> ()
            for sub in e.ImmediateSubExpressions do
                walkLocals sub
        match d with
        | FSharpImplementationFileDeclaration.MemberOrFunctionOrValue(mfv, curriedArgs, body) ->
            record mfv |> Option.iter found.Add
            // The curried parameter groups (`[[a]; [b]]` for `let f a b`,
            // `[[a; b]]` for a tupled `let f (a, b)`): each parameter is itself a
            // binder with its own declaration range and type.
            for group in curriedArgs do
                for p in group do
                    record p |> Option.iter found.Add
            walkLocals body
        | FSharpImplementationFileDeclaration.InitAction e -> walkLocals e
        | FSharpImplementationFileDeclaration.Entity _ -> ()
        List.ofSeq found
    let binders, unconverted = convertPerDeclaration impl convert
    Array.ofList binders, Array.ofList unconverted

/// Dump every binder's inferred type for a single file — the Phase-3
/// binder-type oracle (see [`collectBinderTypes`]).
let private dumpBinderTypes (absolute: string) =
    let impl, diags = checkScriptImplFileWithDiags "binder-types" absolute
    let binders, unconverted = collectBinderTypes impl
    // FCS error-recovers an annotation it rejects — `System.Nullable<string>` and
    // an IL-only name both come back as a binder typed `System.Object` — so the
    // binder record alone cannot distinguish "FCS says this type" from "FCS says
    // this annotation is not writable". A consumer whose rule is "commit nothing
    // where FCS rejected" needs the errors to tell those apart.
    let errors =
        diags
        |> Array.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
        |> Array.map (fun d ->
            {| Line = d.StartLine
               Code = d.ErrorNumber
               Message = d.Message |})
    let payload = {| File = absolute; Binders = binders; Errors = errors; Unconverted = unconverted |}
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// Render the fully-qualified name of the entity that declares `m`, for the
/// overloads oracle's `DeclaringType` field. Tolerant: an abbreviation entity
/// (or a symbol whose declaring entity is unavailable) yields `""`. Per §3.1 of
/// `docs/overload-resolution-plan.md` this field is *informational* — the
/// elaborated `mfv` can be override-retargeted to a base declaration, so the
/// Rust differential compares by signature (`XmlDocSig` + params), tolerating a
/// declaring entity that is a base of the one it records.
let private declaringTypeName (m: FSharpMemberOrFunctionOrValue) : string =
    try
        match m.DeclaringEntity with
        | Some e ->
            match e.TryFullName with
            | Some n -> n
            | None -> e.DisplayName
        | None -> ""
    with _ -> ""

/// Walk one implementation file's typed tree, emitting one record per
/// **invocation node** (`Call` / `NewObject`) carrying a real source location in
/// this file — the oracle for overload resolution (Stage OV-1 of
/// `docs/overload-resolution-plan.md`). Each record identifies the overload FCS
/// *chose*: its `XmlDocSig` names it in one string, and `Params`/`Return`
/// (canonical rendering, the same currency as the `types` / `binder-types`
/// oracles) give the resolved signature the Rust engine will later diff against.
///
/// **Contract — range-keyed, like the `types` oracle.** The output is the set of
/// *invocation* nodes FCS elaborated, keyed by range; a consumer selects the
/// node at the **range of the source call it is resolving** (exactly how
/// `parse_fcs_types` is consumed). It is deliberately **not** a curated list of
/// user-written call sites: the elaborated tree contains compiler-**synthesized
/// invocations** — an implicit base constructor (`type C() = …` emits a
/// `System.Object..ctor` `NewObject` on the type-name range), an inserted
/// widening/`op_Implicit` conversion (`c.M(3)` where the parameter is `float`
/// emits a `float`/`op_Implicit` call), an **eta-expanded bare function
/// reference** (`let g = f` becomes `fun x -> f x`, emitting a `Call` to `f` on
/// the bare-identifier range), etc. These are genuine invocations, so they are
/// kept; a range-keyed consumer never queries their ranges, so they are
/// harmless. Distinguishing "user-written" from "synthesized" is not something
/// FCS exposes cleanly (the synthesized base ctor calls `Object`'s *real*,
/// non-compiler-generated ctor), so the line drawn here is *invocation vs
/// non-invocation*, not *source vs synthesized*.
///
/// Population/emission notes, all from §3.1 of the plan (verified while
/// probing):
///   * The node's `mfv` **is** the chosen overload — no separate resolution
///     step needed on this side.
///   * `Kind` is emitted for diagnostics but the differential must **not** gate
///     on it: `isOverloadedMember` undercounts (a call classified `call:instance`
///     may still be an overloaded name), so the engine runs on every call node.
///   * Out-arg / tuple-return folding can make a source call emit **no** `Call`
///     node at all (P12) — a missing record is a legitimate outcome the Rust
///     side must tolerate, not an assertion failure.
///   * Same range-dedup and synthesised-node filters as [`collectExprTypes`],
///     so a hover at the call span maps to the emitted record.
///   * **Non-invocation reads are excluded** (`isInvocation`): a *plain*
///     property/event accessor read (`s.Length` ⇒ `get_Length`) and a
///     module-bound `let` **value** read (`let y = x`) are reified as `Call`
///     nodes but are not invocations, so they are dropped. An **indexer**
///     accessor (`h.[i]` ⇒ `get_Item(i)`, distinguished from a plain property by
///     its index parameters), a module *function* call, and a **constructor**
///     (`NewObject`) — including the compiler-synthesized implicit base ctor —
///     ARE invocations and are kept (see the range-keyed contract above).
///   * **`Params`/`Return` are best-effort for a *generic* overload.**
///     [`renderTypeCanonical`] canonicalises a *bare* generic parameter (`'a`,
///     `'b`, …) but has no enclosing typar scope for one buried inside a generic
///     *instantiation* (`'T list`), so such a type falls back to FCS display
///     text (`'T Microsoft.FSharp.Collections.list`) — non-canonical and
///     sensitive to the source typar name. Canonical generic-instantiation
///     rendering is the deferred "Ty generic args" work
///     (`docs/overload-resolution-plan.md` §7), and the engine defers generic
///     winners in v1 (§5), so this is not blocking. **Consumers must key a
///     generic overload on `XmlDocSig`** — which *is* canonical and stable
///     (``M:C.M`1(…FSharpList{`0})``, independent of `'T`/`'U`).
let private collectOverloads (impl: FSharpImplementationFileContents) =
    let acc = ResizeArray<_>()
    let seen = System.Collections.Generic.HashSet<struct (int * int * int * int)>()
    let emit (e: FSharpExpr) (m: FSharpMemberOrFunctionOrValue) =
        let r = e.Range
        let zeroWidth = r.StartLine = r.EndLine && r.StartColumn = r.EndColumn
        if r.FileName = impl.FileName && not zeroWidth then
            let key = struct (r.StartLine, r.StartColumn, r.EndLine, r.EndColumn)
            if seen.Add(key) then
                // Curried parameter groups, each parameter's type in canonical
                // form (`System.Int32`, `'a`, …). A .NET method has one group; a
                // curried F# member has several.
                let paramGroups =
                    try
                        m.CurriedParameterGroups
                        |> Seq.map (fun group ->
                            group
                            |> Seq.map (fun p -> try renderTypeCanonical p.Type with _ -> "?")
                            |> Seq.toArray)
                        |> Seq.toArray
                    with _ -> [||]
                let ret = try renderTypeCanonical m.ReturnParameter.Type with _ -> "?"
                let xmlDocSig = try m.XmlDocSig with _ -> ""
                acc.Add(
                    {| Range = r
                       Name = (try m.LogicalName with _ -> "")
                       Kind = classifyExpr e
                       DeclaringType = declaringTypeName m
                       Params = paramGroups
                       Return = ret
                       XmlDocSig = xmlDocSig |})
    // `isInvocation` drops the *non-invocation reads* FCS reifies as `Call`s: a
    // property/event accessor (`s.Length` ⇒ `get_Length`) and a module-bound
    // `let` value read (`let y = x`). This *population* filter is distinct from
    // gating the differential on `Kind` (which consumers must not do). It does NOT
    // (and cannot cleanly) filter *synthesized invocations* — an implicit base
    // ctor, an inserted conversion, or an eta-expanded bare function reference
    // (`let g = f`); those are covered by the range-keyed contract instead (a
    // consumer keys on the source call's range and never queries theirs).
    let g (m: FSharpMemberOrFunctionOrValue) f = try f m with _ -> false
    let paramCount (m: FSharpMemberOrFunctionOrValue) =
        try m.CurriedParameterGroups |> Seq.sumBy (fun grp -> grp.Count) with _ -> 0
    let isInvocation (m: FSharpMemberOrFunctionOrValue) =
        // A property/event accessor read/write is a member access, not an
        // overload site — EXCEPT an *indexer* accessor (`h.[i]` ⇒ `get_Item`,
        // `h.[i] <- v` ⇒ `set_Item`), which carries index parameters and IS a
        // real (possibly overloaded) call site FCS classifies `call:instance*`.
        // Distinguish by accessor arity: a plain getter has 0 params (an indexer
        // getter ≥ 1); a plain setter has 1 param — the value — (an indexer
        // setter ≥ 2, indices + value). Keep the indexer forms, drop the plain
        // reads/writes and events.
        let isPlainGetter = g m (fun m -> m.IsPropertyGetterMethod) && paramCount m = 0
        let isPlainSetter = g m (fun m -> m.IsPropertySetterMethod) && paramCount m <= 1
        let isEventAccessor =
            g m (fun m -> m.IsEventAddMethod) || g m (fun m -> m.IsEventRemoveMethod)
        // A module-bound `let` **value** read (`let y = x`) reifies as an
        // argument-less getter `Call` with no parameter groups — a lexical leaf,
        // not an invocation. (A bare module *function* reference `let g = f` is
        // NOT caught here — FCS eta-expands it to `fun x -> f x`, a *synthesized*
        // invocation with real args; it is a range-keyed synthesized node like the
        // implicit base ctor, harmless to a consumer keying on source call ranges.)
        let isModuleValueRead =
            not (g m (fun m -> m.IsMember)) && not (g m (fun m -> m.CurriedParameterGroups.Count > 0))
        not (isPlainGetter || isPlainSetter || isEventAccessor || isModuleValueRead)
    let rec walkExpr (e: FSharpExpr) =
        (match e with
         | Call(_, m, _, _, _) -> if isInvocation m then emit e m
         | NewObject(m, _, _) -> emit e m
         | _ -> ())
        for sub in e.ImmediateSubExpressions do
            walkExpr sub
    let rec walkDecl (d: FSharpImplementationFileDeclaration) =
        match d with
        | FSharpImplementationFileDeclaration.Entity(_, sub) -> List.iter walkDecl sub
        | FSharpImplementationFileDeclaration.MemberOrFunctionOrValue(_, _, body) -> walkExpr body
        | FSharpImplementationFileDeclaration.InitAction e -> walkExpr e
    List.iter walkDecl impl.Declarations
    acc.ToArray()

/// Dump the chosen overload at every call node in a single file — the Stage
/// OV-1 overload-resolution oracle (see [`collectOverloads`]) — **plus the
/// lines FCS reported an error on**.
///
/// The error lines are not a diagnostics feature; they are what makes the
/// oracle's `Calls` interpretable. An elaborated `Call` node means "this is the
/// member the typed tree names here", NOT "FCS found this member applicable":
/// the single-`IsCandidate` shortcut (§2.2) elaborates the lone arity-surviving
/// candidate without any applicability test, and error recovery can elaborate a
/// candidate for a call that failed outright. A consumer asserting anything
/// about FCS's *applicability* judgment (the OV-9 differential's
/// over-approximation check) must first exclude the sites FCS errored on — a
/// distinction invisible in `Calls` alone.
let private dumpOverloads (absolute: string) =
    let impl, diags = checkScriptImplFileWithDiags "overloads" absolute
    let calls = collectOverloads impl
    let errorLines =
        diags
        |> Array.filter (fun d ->
            d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
        |> Array.map (fun d -> {| Line = d.StartLine; Code = d.ErrorNumber; Message = d.Message |})
    let payload = {| File = absolute; Calls = calls; Errors = errorLines |}
    let json = JsonSerializer.Serialize(payload, buildOptions ())
    Console.Out.Write(json)
    Console.Out.WriteLine()

/// The `types` and `binder-types` projections of every file of a multi-file
/// project, checked in Compile order as one project — so a later file's nodes
/// are typed with the earlier files' values in scope, as a real build types
/// them. The oracle for cross-file inference
/// (`crates/sema/tests/all/infer_cross_file_diff.rs`).
///
/// Options come from script resolution of the first file (the SDK's
/// references plus `refArgs`), as [`usesProjectFiles`] takes them. Each file
/// reports `{ Path, Exprs, Binders, Errors, Unconverted }`, where `Errors` is
/// every error-severity diagnostic of the file's parse and check. A signature
/// file has no implementation file, so it reports no nodes and no binders, only
/// its errors.
let private typesProjectFiles (checker: FSharpChecker) (paths: string[]) (refArgs: string[]) =
    let scriptOpts, scriptDiags =
        projectScriptOptions checker paths.[0] (readSourceText paths.[0]) [||]
    let blocking =
        scriptDiags
        |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    if not (List.isEmpty blocking) then
        let summary =
            blocking
            |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
            |> String.concat "; "
        failwithf "types-project: reference resolution failed: %s" summary
    let projOpts =
        { scriptOpts with
            ProjectFileName =
                let dir = Option.ofObj (Path.GetDirectoryName(paths.[0])) |> Option.defaultValue "."
                Path.Combine(dir, "fcs-dump-types-project.fsproj")
            SourceFiles = paths
            OtherOptions =
                Array.append
                    (scriptOpts.OtherOptions |> Array.filter (fun o -> o.StartsWith("-") || o.StartsWith("/")))
                    refArgs
            UseScriptResolutionRules = false }
    paths
    |> Array.map (fun absolute ->
        let sourceText = SourceText.ofString (readSourceText absolute)
        let parseResults, checkAnswer =
            checker.ParseAndCheckFileInProject(
                absolute, 0, sourceText, projOpts, userOpName = "fcs-dump-types-project")
            |> Async.RunSynchronously
        let checkResults =
            match checkAnswer with
            | FSharpCheckFileAnswer.Succeeded r -> r
            | FSharpCheckFileAnswer.Aborted ->
                failwithf "types-project: type-check aborted for %s" absolute
        let errors =
            Array.append parseResults.Diagnostics checkResults.Diagnostics
            |> Array.filter (fun d ->
                d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
            |> Array.map (fun d -> {| Line = d.StartLine; Code = d.ErrorNumber; Message = d.Message |})
        let exprs, binders, unconverted =
            match checkResults.ImplementationFile with
            | Some impl ->
                let exprs, u1 = collectExprTypes true impl
                let binders, u2 = collectBinderTypes impl
                let u = Array.append u1 (u2 |> Array.filter (fun x -> not (Array.contains x u1)))
                exprs, binders, u
            | None -> [||], [||], [||]
        {| Path = absolute
           Exprs = exprs
           Binders = binders
           Errors = errors
           Unconverted = unconverted |})

/// Every entry of `diagnostics`, with its full range: `{ Code, Severity,
/// Message, StartLine, StartCol, EndLine, EndCol }` (lines 1-based, columns
/// 0-based UTF-16, as FCS reports them).
let private rangedRecords (diagnostics: FSharp.Compiler.Diagnostics.FSharpDiagnostic[]) =
    diagnostics
    |> Array.map (fun d ->
        {| Code = d.ErrorNumber
           Severity = string d.Severity
           Message = d.Message
           StartLine = d.StartLine
           StartCol = d.StartColumn
           EndLine = d.EndLine
           EndCol = d.EndColumn |})

/// The error-severity entries of `diagnostics`, as `{ Line, Code, Message }`.
let private errorRecords (diagnostics: FSharp.Compiler.Diagnostics.FSharpDiagnostic[]) =
    diagnostics
    |> Array.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    |> Array.map (fun d -> {| Line = d.StartLine; Code = d.ErrorNumber; Message = d.Message |})

// ============================================================================
// One check, in currencies that hold no position (`check-currencies` batch kind)
// ============================================================================

/// The parts of a name FCS makes that are no part of what the text means:
///
///   * what its name generator writes after the name (`NiceNameGenerator`,
///     `CompilerGlobalState.fs`): the line the name was made on and which of
///     its kind it is (`patternInput@9-1`), a position;
///   * the stamp in an active pattern's result (`activePatternResult429`,
///     `PatternMatchCompilation.fs`) and the number of a spread's source
///     (`bind@-3`, `CheckRecordSyntaxHelpers.fs`): each the next number of a
///     counter the process keeps, so one text checked twice is given two.
///
/// A number the text alone decides (`_arg1`, `unitVar0`, `clo1`) is not
/// matched.
let private generatedNamePosition =
    System.Text.RegularExpressions.Regex "@-?[0-9]+(-[0-9]+)?|(?<=^activePatternResult)[0-9]+"

/// `name`, a name FCS made, without its position (`generatedNamePosition`).
let private positionFree (name: string) : string = generatedNamePosition.Replace(name, "")

/// The name FCS gives the value of a `do` in a recursive scope
/// (`CheckExpressions.fs`).
let private dovalName = System.Text.RegularExpressions.Regex "^doval@[0-9]+(-[0-9]+)?$"

/// Whether FCS made the name of the value whose logical name is
/// `logicalName` and which it marks compiler-generated or not (`marked`): the
/// value is one it marks, or is a `do`'s (`dovalName`), which it names and
/// does not mark. It also marks a value whose name the text writes with an
/// `@` in it (``x@12``, `CheckPatterns.fs`), which is therefore read as one
/// it made.
let private isMadeName (marked: bool) (logicalName: string) : bool =
    marked || dovalName.IsMatch logicalName

/// The logical name of `v`, `positionFree` if FCS made it.
let private logicalNameOf (v: FSharpMemberOrFunctionOrValue) : string =
    if isMadeName v.IsCompilerGenerated v.LogicalName then positionFree v.LogicalName else v.LogicalName

/// Whether `name` is what stands at `at` in `text`.
let private standsAt (at: int) (name: string) (text: string) : bool =
    at >= 0
    && at + name.Length <= text.Length
    && String.CompareOrdinal(text, at, name, 0, name.Length) = 0

/// `text` with `name`, which stands at `at` in it, `positionFree`. Nothing
/// else of `text` is changed, whatever it holds.
let private positionFreeAt (at: int) (name: string) (text: string) : string =
    text.Substring(0, at) + positionFree name + text.Substring(at + name.Length)

/// The documentation signature of `v`, with `v`'s own name `positionFree` if
/// FCS made it and it holds a position.
///
/// FCS writes a value's signature as a kind, the path of the entity that
/// declares it, a dot and the value's name, and then its parameters
/// (`XmlDocSigOfVal`), and the entity's own signature as a kind and that
/// path. So the name starts where that path and the dot end, and what stands
/// there is all that is changed: the same characters in the name of what
/// encloses the value stand. The name there is the compiled one, which is
/// the logical one and, for a value of a module, a line after it
/// (`activePatternResult8916@12`); the longer is looked for first, as one
/// may start with the other.
///
/// Fails if the signature is not written so, or holds neither name there.
let private signatureOf (v: FSharpMemberOrFunctionOrValue) : string =
    let signature = v.XmlDocSig
    let positioned =
        if isMadeName v.IsCompilerGenerated v.LogicalName then
            [ v.CompiledName; v.LogicalName ]
            |> List.filter (fun name -> positionFree name <> name)
            |> List.sortByDescending String.length
        else
            []
    // A value with no signature is one no entity declares: a local.
    if signature = "" || List.isEmpty positioned then
        signature
    else
        let at =
            match v.DeclaringEntity with
            | Some e when e.XmlDocSig.Length > 2 && standsAt 2 (e.XmlDocSig.Substring 2 + ".") signature ->
                e.XmlDocSig.Length + 1
            | _ -> -1
        match positioned |> List.tryFind (fun name -> standsAt at name signature) with
        | Some name -> positionFreeAt at name signature
        | None ->
            failwithf
                "check-currencies: the signature `%s` does not hold the name `%s` after its declaring entity's"
                signature
                v.LogicalName

/// A `Uses` record of `checkCurrencies`.
let private currencyUse (u: FSharpSymbolUse) =
    let p = projectSymbolUse u
    // The logical name of a value FCS made that holds a position.
    let positioned : string option =
        match p.LogicalName with
        | :? string as own when isMadeName p.IsCompilerGenerated own && positionFree own <> own -> Some own
        | _ -> None
    // FCS writes the full name of a value, method or property as the path of
    // what declares it, a dot and the name it displays the symbol by
    // (`FullNameOfItem`), or as that name alone: so that name is where the
    // full name ends, and it alone is changed. Fails if the full name does
    // not end so.
    let fullName : objnull =
        match positioned, p.FullName with
        | Some _, (:? string as full) ->
            let shown = p.SymbolName
            let at = full.Length - shown.Length
            if shown <> "" && standsAt at shown full && (at = 0 || full.[at - 1] = '.') then
                box (positionFreeAt at shown full)
            else
                failwithf "check-currencies: the full name `%s` does not end in the name `%s`" full shown
        | _ -> p.FullName
    {| SymbolKind = p.SymbolKind
       FullName = fullName
       LogicalName = (match positioned with Some own -> box (positionFree own) | None -> p.LogicalName)
       Value = p.Value
       GenericArity = p.GenericArity
       IsConstructor = p.IsConstructor
       IsCompilerGenerated = p.IsCompilerGenerated
       IsFromDefinition = u.IsFromDefinition
       IsFromPattern = u.IsFromPattern
       IsFromType = u.IsFromType
       IsFromAttribute = u.IsFromAttribute
       IsFromComputationExpression = u.IsFromComputationExpression
       IsFromOpenStatement = u.IsFromOpenStatement |}

/// The XML documentation FCS reports for a source-defined symbol, or `None` for
/// a symbol kind that carries none (`FSharpParameter`, …).
let private sourceSymbolXmlDoc (s: FSharpSymbol) : FSharpXmlDoc option =
    match s with
    | :? FSharpEntity as e -> Some e.XmlDoc
    | :? FSharpUnionCase as c -> Some c.XmlDoc
    | :? FSharpField as f -> Some f.XmlDoc
    | :? FSharpGenericParameter as g -> Some g.XmlDoc
    | :? FSharpMemberOrFunctionOrValue as m -> Some m.XmlDoc
    | :? FSharpActivePatternCase as a -> Some a.XmlDoc
    | _ -> None

/// `record`, which is of the symbol `s`, with the lines of the doc comment on
/// `s` as they are in the text; nothing if there is no comment. FCS has none
/// for a symbol of a referenced assembly, as it says only where that symbol's
/// documentation would be.
let private documented (s: FSharpSymbol) (record: objnull) : objnull list =
    match sourceSymbolXmlDoc s with
    | Some(FSharpXmlDoc.FromXmlText doc) when doc.UnprocessedLines.Length > 0 ->
        [ box {| Of = record; Lines = doc.UnprocessedLines |} ]
    | _ -> []

/// The type of each of `attributes`, in FCS's order, by its full name, which
/// does not say its assembly. What an attribute is given is not held, as no
/// constant's value is (#1609): two fields or parameters that exchange their
/// attributes' arguments answer alike.
let private attributeTypes (attributes: seq<FSharpAttribute>) =
    attributes |> Seq.map (fun a -> a.AttributeType.FullName) |> Seq.toArray

/// A field of a record, a union case or a class, in a `Definitions` record,
/// with the attributes F# puts on the field, and those it puts on the property
/// made for it. A field the compiler adds to a class is named for a line
/// (`init@4`), which is removed.
let private currencyField (f: FSharpField) =
    {| Name = (if f.IsCompilerGenerated then positionFree f.Name else f.Name)
       Type = renderTypeCanonical f.FieldType
       FieldAttributes = attributeTypes f.FieldAttributes
       PropertyAttributes = attributeTypes f.PropertyAttributes |}

/// The `Definitions` record of a type, module or namespace.
let private currencyEntity (e: FSharpEntity) : objnull =
    let fields (fs: seq<FSharpField>) = fs |> Seq.map currencyField |> Seq.toArray
    box
        {| Entity = (if e.IsNamespace then "Namespace" else entityKindString e)
           Signature = e.XmlDocSig
           TypeParameters = e.GenericParameters.Count
           Abbreviates = (if e.IsFSharpAbbreviation then renderTypeCanonical e.AbbreviatedType else "")
           Fields = fields e.FSharpFields
           Cases = e.UnionCases |> Seq.map (fun c -> {| Name = c.Name; Fields = fields c.Fields |}) |> Seq.toArray |}

/// The `Definitions` record of a value, function, member or abstract slot,
/// which says whether it is a slot: a slot and its default implementation are
/// otherwise alike.
let private currencyValue (v: FSharpMemberOrFunctionOrValue) : objnull =
    let parameter (p: FSharpParameter) =
        {| Name = Option.defaultValue "" p.Name
           Type = renderTypeCanonical p.Type
           Attributes = attributeTypes p.Attributes |}
    box
        {| Signature = signatureOf v
           IsSlot = v.IsDispatchSlot
           Type = renderTypeCanonical v.FullType
           Parameters =
            v.CurriedParameterGroups
            |> Seq.map (fun group -> group |> Seq.map parameter |> Seq.toArray)
            |> Seq.toArray |}

/// A `Binders` record of `checkCurrencies`.
let private currencyBinder (v: FSharpMemberOrFunctionOrValue) : objnull =
    box
        {| Name = logicalNameOf v
           Type = renderTypeCanonical v.FullType
           TyparConstraints = typarConstraints v.FullType
           IsCompilerGenerated = v.IsCompilerGenerated
           IsMutable = v.IsMutable |}

/// The `Calls` record of the node `e`, which calls `m` with `arguments`.
let private currencyCall (e: FSharpExpr) (m: FSharpMemberOrFunctionOrValue) (arguments: int) : objnull =
    box
        {| Kind = classifyExpr e
           Signature = signatureOf m
           Name = logicalNameOf m
           DeclaringType = declaringTypeName m
           Arguments = arguments |}

/// The records of a typed tree, as `checkCurrencies` reports them.
type private TreeCurrencies =
    { Definitions: ResizeArray<objnull>
      Binders: ResizeArray<objnull>
      Exprs: ResizeArray<objnull>
      Calls: ResizeArray<objnull>
      Documentation: ResizeArray<objnull> }

/// The values the node `e` binds: every value a case of FCS's expression
/// tree (`E`, `Exprs.fs`) holds that is not one the node reads, calls or
/// sets, and the parameters of an object expression's members
/// (`FSharpObjectExprOverride`), which that tree holds beside it.
let private boundValues (e: FSharpExpr) : FSharpMemberOrFunctionOrValue list =
    let parameters (members: FSharpObjectExprOverride list) =
        members |> List.collect (fun m -> List.concat m.CurriedParameterGroups)
    match e with
    | Let((v, _, _), _) -> [ v ]
    | LetRec(bindings, _) -> bindings |> List.map (fun (v, _, _) -> v)
    | Lambda(v, _) -> [ v ]
    | DecisionTree(_, targets) -> targets |> List.collect fst
    | TryWith(_, filterVariable, _, catchVariable, _, _, _) -> [ filterVariable; catchVariable ]
    | ObjectExpr(_, _, overrides, interfaces) -> parameters overrides @ (interfaces |> List.collect (snd >> parameters))
    | _ -> []

/// The nodes directly under the node `e`. `ImmediateSubExpressions` is each
/// expression its case of `E` holds (`Exprs.fs`) but one, a `TryWith`'s
/// filter, where a handler's guard is read.
let private subExpressions (e: FSharpExpr) : FSharpExpr list =
    match e with
    | TryWith(_, _, filter, _, _, _, _) -> filter :: e.ImmediateSubExpressions
    | _ -> e.ImmediateSubExpressions

/// Add the node `e` and every node under it to `into`.
let rec private addExprCurrencies (into: TreeCurrencies) (e: FSharpExpr) : unit =
    into.Exprs.Add(box {| Kind = classifyExpr e; Type = renderTypeCanonical e.Type |})
    match e with
    | Call(_, m, _, _, arguments) -> into.Calls.Add(currencyCall e m arguments.Length)
    | NewObject(m, _, arguments) -> into.Calls.Add(currencyCall e m arguments.Length)
    | _ -> ()
    for v in boundValues e do
        into.Binders.Add(currencyBinder v)
    for sub in subExpressions e do
        addExprCurrencies into sub

/// The abstract slots that `uses` defines.
///
/// FCS's symbol for the definition holds the attributes of the slot's
/// parameters and of its result. The symbol its type lists for the same slot
/// says there are none (`CurriedParameterGroups`, `Symbols.fs`).
let private definedSlots (uses: seq<FSharpSymbolUse>) : FSharpMemberOrFunctionOrValue list =
    [ for u in uses do
          match u.Symbol with
          | :? FSharpMemberOrFunctionOrValue as v when u.IsFromDefinition && v.IsDispatchSlot -> v
          | _ -> () ]

/// The `Documentation` records of the fields and union cases of `e`, which are
/// parts of the record of `e` in `Definitions`. FCS reports no use of a field
/// that has no name.
let private documentedParts (e: FSharpEntity) : objnull list =
    let part (s: FSharpSymbol) (case: string) (field: objnull) =
        documented s (box {| Signature = e.XmlDocSig; Case = case; Field = field |})
    let field (case: string) (f: FSharpField) = part f case (box (currencyField f))
    [ yield! e.FSharpFields |> Seq.collect (field "")
      for c in e.UnionCases do
          yield! part c c.Name null
          yield! c.Fields |> Seq.collect (field c.Name) ]

/// Add the declaration `d` and everything under it to `into`, each slot as
/// the one of `slots` that defines it.
let rec private addDeclarationCurrencies
    (slots: FSharpMemberOrFunctionOrValue list)
    (into: TreeCurrencies)
    (d: FSharpImplementationFileDeclaration)
    : unit =
    let define (s: FSharpSymbol) (record: objnull) =
        into.Definitions.Add record
        into.Documentation.AddRange(documented s record)
    match d with
    | FSharpImplementationFileDeclaration.Entity(e, sub) ->
        define e (currencyEntity e)
        into.Documentation.AddRange(documentedParts e)
        // An abstract slot has no body, so it is no declaration of the file's:
        // only its type lists it. A method or an accessor says whether it was
        // declared `abstract`. A property or an event does not: FCS calls each
        // property of an interface a slot, one that extends it included
        // (`PropInfo.IsDispatchSlot`, `infos.fs`).
        for m in e.MembersFunctionsAndValues do
            if m.IsDispatchSlot && not m.IsProperty && not m.IsEvent then
                match slots |> List.filter m.IsEffectivelySameAs with
                | [ slot ] -> define slot (currencyValue slot)
                // F# makes these of a `CLIEvent` slot, whose text names no
                // parameter of theirs.
                | [] when m.IsEventAddMethod || m.IsEventRemoveMethod -> define m (currencyValue m)
                | found ->
                    failwithf "check-currencies: %d definitions of the slot %s" found.Length (signatureOf m)
        List.iter (addDeclarationCurrencies slots into) sub
    | FSharpImplementationFileDeclaration.MemberOrFunctionOrValue(v, parameters, body) ->
        define v (currencyValue v)
        into.Binders.Add(currencyBinder v)
        for group in parameters do
            for parameter in group do
                into.Binders.Add(currencyBinder parameter)
        addExprCurrencies into body
    | FSharpImplementationFileDeclaration.InitAction e -> addExprCurrencies into e

/// Whether `m` is of one class of member for a use of which FCS's conversion
/// of a typed tree does not finish: an instance member (`IsInstanceMember`)
/// that is no extension (`IsExtensionMember`), compiles as a static method
/// (`IsInstanceMemberInCompiledCode` is false) and has two or more parameters
/// in one of its groups (`CurriedParameterGroups`). It is not the only such
/// class: a static member stated to compile as an instance method is another,
/// and is not one of these (#1713).
///
/// `FSharpExprConvert.ConvModuleValueOrMemberUseLinear` (`Exprs.fs`) reads a
/// use of such a member with the object among the arguments, as the member
/// takes it in compiled form, and the parameter groups without it, as the
/// member has them in F#. It compares the two position by position, so a
/// group of two or more parameters stands against an argument that is one
/// value; it takes that for a group given too few values, rewrites the use
/// (`AdjustValForExpectedValReprInfo`) and starts again on the result, which
/// is a use of the same shape. The body that holds the use is never
/// converted, and nothing in the loop can be interrupted.
///
/// FCS compiles an instance member as static when it is marked
/// `CompilationRepresentation(Static)`, and when its type is a union with a
/// null case (`UseNullAsTrueValue`) and the member implements no dispatch
/// slot. The equality the compiler makes for such a union holds one,
/// `Equals(T, IEqualityComparer)`, which its `Equals(obj, IEqualityComparer)`
/// calls.
let private compilesStaticWithAGroupOfTwo (m: FSharpMemberOrFunctionOrValue) : bool =
    m.IsInstanceMember
    && not m.IsInstanceMemberInCompiledCode
    && not m.IsExtensionMember
    && m.CurriedParameterGroups |> Seq.exists (fun group -> group.Count >= 2)

/// The documentation signature of each member under `d` that
/// `compilesStaticWithAGroupOfTwo`, the compiler's own included, in the order
/// FCS lists the declarations. No body is read: a declaration holds its
/// member beside the body.
let rec private membersCompiledStaticWithAGroupOfTwo (d: FSharpImplementationFileDeclaration) : string list =
    match d with
    | FSharpImplementationFileDeclaration.Entity(_, sub) ->
        List.collect membersCompiledStaticWithAGroupOfTwo sub
    | FSharpImplementationFileDeclaration.MemberOrFunctionOrValue(v, _, _) ->
        if compilesStaticWithAGroupOfTwo v then [ v.XmlDocSig ] else []
    | FSharpImplementationFileDeclaration.InitAction _ -> []

/// Part of what one check said of a text, in currencies that hold no source
/// position, for a reader that compares two texts' answers as multisets:
/// laying a program out differently moves none of them.
///
/// The answer is one-sided. Where two texts' answers differ, FCS checked the
/// two differently, in the records that differ. Where they agree, the two
/// checks agree in the records below and that is all that is said: a
/// currency is the records listed for it, each with the fields listed, and
/// nothing else of the check. The fields were picked by hand, and the check
/// holds much that none of them does (#1609): a constant's value, what an
/// attribute is given and, but for a field's, what it is on, which field a
/// node reads, whether a field is mutable, whether a use implements a dispatch
/// slot, which assembly a type is from. Two texts that differ only in such a
/// thing answer alike.
///
/// The diagnostics are the check's, as `check-diagnostics` reports them.
///
/// A text with an error answers `{ Errors }` alone: the code of each error.
/// What FCS's recovery makes of such a text is not the text's meaning, so no
/// other currency is reported for it.
///
/// A text with no error answers the seven others, each a list in no order that
/// means anything, with nothing de-duplicated and nothing left out for where
/// it sits or for who wrote it (the compiler's own names and nodes are in):
///
///   * `Warnings`: the code of each diagnostic, whatever its severity.
///   * `Uses`: each use FCS's name resolution reports, as the symbol (its
///     kind, full name, logical name and generic arity, whether it is a
///     constructor and whether compiler-generated, and its type if it is a
///     value or a field) and six things of how the use occurs: whether it is
///     a definition, and whether it is in a pattern, a type, an attribute, a
///     computation expression or an open statement.
///   * `Definitions`: each declaration of the implementation file. A type or
///     module with its kind, documentation signature, type-parameter count,
///     abbreviated type, and its fields and its union cases' fields, each by
///     name, type and the types of its attributes (`currencyField`); a value,
///     function or member with its documentation
///     signature (which holds the compiled parameter list), its type, and
///     its curried parameter groups by name, type and the types of their
///     attributes, `OptionalArgument` for a `?` among them. An abstract slot, which
///     has no body, and a delegate's `Invoke` have a member's record, which
///     says that it is a slot's, a property's slot one for each accessor.
///   * `Binders`: each value the typed tree binds, by name and type, the
///     kinds of constraint `typarConstraints` reads of that type's
///     parameters, and whether it is mutable and whether compiler-generated:
///     a declaration's value and its parameters, and the values each node
///     binds (`boundValues`).
///   * `Exprs`: each node of the typed tree (`subExpressions`), as its kind
///     and type.
///   * `Calls`: each `Call` and `NewObject` node, as its kind, the member
///     called (its name, documentation signature and declaring type) and the
///     number of arguments it is given.
///   * `Documentation`: each record of `Uses` and `Definitions` whose symbol
///     has a doc comment, with the lines of the comment (`documented`). A
///     field or a union case has one of its own here (`documentedParts`). So
///     where two symbols have equal records, this doesn't say which of them
///     has the comment.
///
/// Of type parameters the records hold only this, and two texts that differ
/// in anything else of them answer alike (#1594):
///
///   * A type is rendered as `renderTypeCanonical` renders it: alone, its
///     type parameters numbered by first appearance in it, or written by
///     name where that renderer writes one so (a measure parameter, a
///     statically resolved one, an anonymous record's). So no record says
///     which of a declaration's type parameters a type holds: a generic
///     record whose two fields exchange their types answers as it did.
///   * A binder's constraints are the set `typarConstraints` gives:
///     `equality`, `comparison`, or `other` for every other kind, over all
///     the parameters of the binder's type, one parameter read for each
///     name. So it does not say which parameter carries a constraint, tells
///     no two other kinds apart, and leaves out a parameter FCS names as it
///     does another (the inferred one of `let f (x: 'a) y = y = y`).
///
/// A value whose name FCS made (`isMadeName`) and a field it marks
/// compiler-generated are reported with the position in their own name
/// removed (`generatedNamePosition`), where that name stands as the symbol's
/// own: a value's name in `Uses`, `Binders` and `Calls`, the end of its full
/// name in `Uses`, its place in its documentation signature (`signatureOf`)
/// in `Calls` and `Definitions`, and a field's name in `Definitions`. Every
/// other name is reported as it stands, the name of what encloses such a
/// value included.
///
/// A text with no error that declares a member of one class FCS cannot
/// convert a use of, an instance member that compiles as a static method and
/// has two or more parameters in one group
/// (`membersCompiledStaticWithAGroupOfTwo`), is refused before any body of
/// its typed tree is read: the kind fails, with an error that names the
/// members by their documentation signatures. A union with a null case whose
/// equality the compiler makes is such a text (#1589). The refusal is of that
/// class alone, and reads what the text declares and not what it uses, so it
/// is wider and narrower than the fault:
///
///   * A text that declares such a member and puts no body through a use of
///     it is refused, though FCS converts it whole (#1702).
///   * A text that uses such a member declared elsewhere, as
///     `(Some 1).Equals(Some 2, comparer)` uses FSharp.Core's, is not
///     refused, and gets no answer at all: the conversion does not return,
///     so the caller's wait for the answer is what fails (#1703).
///   * A text that declares and uses a static member stated to compile as an
///     instance method (`CompilationRepresentation(Instance)`), which FCS
///     cannot convert a use of either, is not refused, and gets no answer at
///     all (#1713).
///
/// Fails, as every `file-batch` kind does, when the check itself cannot be
/// read: no implementation file, a typed tree FCS cannot convert, or a name
/// FCS made that does not stand where its signature or full name is taken to
/// hold it.
let private checkCurrencies (options: JsonSerializerOptions) (checkResults: FSharpCheckFileResults) : string =
    let errors, others =
        checkResults.Diagnostics
        |> Array.partition (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
    let codes (ds: FSharp.Compiler.Diagnostics.FSharpDiagnostic[]) = ds |> Array.map (fun d -> d.ErrorNumber)
    match checkResults.ImplementationFile with
    | _ when not (Array.isEmpty errors) -> JsonSerializer.Serialize({| Errors = codes errors |}, options)
    | None -> failwith "check-currencies: no implementation file for a text with no error"
    | Some impl ->
        // FCS builds the declarations at each read of the property, so both
        // passes below share one read.
        let declarations = impl.Declarations
        match List.collect membersCompiledStaticWithAGroupOfTwo declarations with
        | [] -> ()
        | members ->
            failwithf
                "check-currencies: the text declares a member FCS cannot convert a use of (an instance member that compiles as a static method and has two or more parameters in one group), so its typed tree is not read: %s"
                (String.concat ", " members)
        let tree =
            { Definitions = ResizeArray()
              Binders = ResizeArray()
              Exprs = ResizeArray()
              Calls = ResizeArray()
              Documentation = ResizeArray() }
        let uses = checkResults.GetAllUsesOfAllSymbolsInFile() |> Seq.toArray
        List.iter (addDeclarationCurrencies (definedSlots uses) tree) declarations
        for u in uses do
            tree.Documentation.AddRange(documented u.Symbol (box (currencyUse u)))
        JsonSerializer.Serialize(
            {| Warnings = codes others
               Uses = uses |> Array.map currencyUse
               Definitions = tree.Definitions.ToArray()
               Binders = tree.Binders.ToArray()
               Exprs = tree.Exprs.ToArray()
               Calls = tree.Calls.ToArray()
               Documentation = tree.Documentation.ToArray() |},
            options
        )

// ============================================================================
// Assembly entity census (`assembly-entities` batch kind)
// ============================================================================

/// The property `name` of `o`, a value of FCS's own types, whatever the
/// property's accessibility. Fails if there is none.
let private internalProperty (o: obj) (name: string) : objnull =
    let flags = BindingFlags.Instance ||| BindingFlags.Public ||| BindingFlags.NonPublic
    match o.GetType().GetProperty(name, flags) with
    | null -> failwithf "%s has no property %s" (o.GetType().FullName) name
    | p ->
        try
            p.GetValue o
        with :? TargetInvocationException as ex ->
            match ex.InnerException with
            | null -> reraise ()
            | inner -> raise inner

/// [`internalProperty`] of a property that is never null.
let private internalValue (o: obj) (name: string) : obj =
    match internalProperty o name with
    | null -> failwithf "%s.%s is null" (o.GetType().FullName) name
    | v -> v

/// [`internalProperty`] of a property that is a collection.
let private internalItems (o: obj) (name: string) : obj[] =
    match internalProperty o name with
    | :? System.Collections.IEnumerable as items -> items |> Seq.cast<obj> |> Seq.toArray
    | _ -> failwithf "%s.%s is not a collection" (o.GetType().FullName) name

/// The namespace segments of `e`, as FCS holds them: the names of its
/// compilation path (`CompilationPath.AccessPath`, read by reflection from the
/// internal `FSharpEntity.Entity`) when every one is a namespace, and none
/// otherwise or with no path, as `FSharpEntity.Namespace` decides. A segment
/// is one name as FCS holds it, so a quoted segment holding a `.` stays one;
/// `Namespace` joins them with dots, so it cannot tell that segment from two.
/// Fails if FCS's internals are not shaped so.
let private namespaceSegments (e: FSharpEntity) : string[] =
    match internalProperty (internalValue e "Entity") "CompilationPathOpt" with
    | null -> [||]
    | some ->
        let entries = internalItems (internalValue some "Value") "AccessPath"
        let read (entry: obj) : string * string =
            let t = entry.GetType()
            let kindType =
                match t.GetGenericArguments() with
                | [| _; k |] -> k
                | _ -> failwithf "an AccessPath entry is %s, not a pair" t.FullName
            let name =
                match internalProperty entry "Item1" with
                | :? string as n -> n
                | _ -> failwith "an AccessPath entry's name is not a string"
            let kind = internalValue entry "Item2"
            let case, _ = FSharpValue.GetUnionFields(kind, kindType, true)
            name, case.Name
        let entries = Array.map read entries
        if entries |> Array.forall (fun (_, kind) -> kind = "Namespace") then
            Array.map fst entries
        else
            [||]

/// One FCS entity row of the `assembly-entities` census: every non-namespace
/// entity of a referenced assembly, at every accessibility.
type private AssemblyEntityRow =
    { Namespace: string[]
      Enclosing: string[]
      LogicalName: string
      CompiledName: string
      Kind: string
      Access: string
      AutoOpen: bool
      RequireQualifiedAccess: bool
      Extension: bool }

/// The `assembly-entities` kind's spelling of an entity's kind, tested in a
/// fixed order: an F# module, an abbreviation, an exception declaration, a
/// unit of measure, and anything else is a type.
let private assemblyEntityKind (e: FSharpEntity) : string =
    if e.IsFSharpModule then "module"
    elif e.IsFSharpAbbreviation then "abbreviation"
    elif e.IsFSharpExceptionDeclaration then "exception"
    elif e.IsMeasure then "measure"
    else "type"

/// The `assembly-entities` kind's spelling of an accessibility. FCS's
/// `Protected` is spelled out rather than folded into another bucket, so a
/// consumer sees it if it ever appears.
let private assemblyEntityAccess (a: FSharpAccessibility) : string =
    if a.IsPublic then "public"
    elif a.IsInternal then "internal"
    elif a.IsPrivate then "private"
    elif a.IsProtected then "protected"
    else failwith "FSharpAccessibility is none of Public/Internal/Private/Protected"

/// Whether `e` carries an attribute whose type's *logical* path, its access
/// path and logical name (`System.ObsoleteAttribute`), is
/// `logicalPath`. The logical path, not `TryFullName`'s compiled one: an F#
/// attribute `OtherAttribute` with `[<CompiledName("ObsoleteAttribute")>]` in
/// `System` compiles to the name .NET's attribute has, and is not that attribute.
let private entityHasAttribute (logicalPath: string) (e: FSharpEntity) : bool =
    e.Attributes
    |> Seq.exists (fun a ->
        let t = a.AttributeType
        t.AccessPath + "." + t.LogicalName = logicalPath)

/// One FCS row of the `assembly-entities` extension universe: a value in an F#
/// assembly's signature that might be an extension, whatever its accessibility.
/// Each value has one row. `PropertyName` is null unless the value is a
/// property's accessor.
type private ExtensionMemberRow =
    { Namespace: string[]
      Enclosing: string[]
      LogicalName: string
      CompiledName: string
      PropertyName: string | null
      IsInstance: bool
      Style: string }

/// Whether `attribute`, an attribute as FCS holds it, is
/// `System.Runtime.CompilerServices.ExtensionAttribute`, by its type's logical
/// path, as [`entityHasAttribute`] identifies one.
let private isExtensionAttribute (attribute: obj) : bool =
    let t = internalValue attribute "TyconRef"
    let around =
        match internalProperty t "CompilationPathOpt" with
        | null -> [||]
        | path -> internalItems (internalValue path "Value") "MangledPath"
    [| yield! around; internalValue t "LogicalName" |] = [| "System"; "Runtime"; "CompilerServices"; "ExtensionAttribute" |]

/// Append to `out` a row for each value that `holder` or something nested in it
/// holds and that might be an extension: one that FCS marks as an F# extension
/// member (style `fsharp`), or any other that carries `[<Extension>]` (style
/// `csharp`). `holder` is a namespace, a module or a type as FCS holds it, and
/// `namespc` and `enclosing` are its place, itself included, innermost first.
///
/// This reads the signature's own table of values. FCS's public list of a type's
/// members (`MembersFunctionsAndValues`) can't say which extensions there are: it
/// leaves out a `let` in a class, and where another type of the same name is
/// extended beside a type, it can give that extension in place of the type's
/// own member.
let rec private collectExtensionRows
    (namespc: string list)
    (enclosing: string list)
    (holder: obj)
    (out: System.Collections.Generic.List<ExtensionMemberRow>)
    : unit =
    let nameOf (o: obj) = string (internalValue o "LogicalName")
    let contents = internalValue holder "ModuleOrNamespaceType"
    for v in internalItems contents "AllValsAndMembers" do
        let isExtension = internalValue v "IsExtensionMember" :?> bool
        if isExtension || internalItems v "Attribs" |> Array.exists isExtensionAttribute then
            let info = internalProperty v "MemberInfo" |> Option.ofObj |> Option.map (fun some -> internalValue some "Value")
            let flags = info |> Option.map (fun info -> internalValue info "MemberFlags" :?> SynMemberFlags)
            // The value of a type's own member is in what is around the type.
            let declaring =
                match info with
                | Some info when not isExtension -> nameOf (internalValue info "ApparentEnclosingEntity") :: enclosing
                | _ -> enclosing
            let compiledName =
                match v.GetType().GetMethod("CompiledName", BindingFlags.Instance ||| BindingFlags.Public ||| BindingFlags.NonPublic) with
                | null -> failwithf "%s has no method CompiledName" (v.GetType().FullName)
                | m -> string (m.Invoke(v, [| null |]))
            out.Add
                { Namespace = List.toArray (List.rev namespc)
                  Enclosing = List.toArray (List.rev declaring)
                  LogicalName = nameOf v
                  CompiledName = compiledName
                  PropertyName =
                    match flags with
                    | Some flags when
                        flags.MemberKind = SynMemberKind.PropertyGet
                        || flags.MemberKind = SynMemberKind.PropertySet
                        ->
                        string (internalValue v "PropertyName")
                    | _ -> null
                  IsInstance = flags |> Option.exists (fun flags -> flags.IsInstance)
                  Style = if isExtension then "fsharp" else "csharp" }
    for nested in internalItems contents "AllEntities" do
        if internalValue nested "IsNamespace" :?> bool then
            collectExtensionRows (nameOf nested :: namespc) enclosing nested out
        else
            collectExtensionRows namespc (nameOf nested :: enclosing) nested out

/// Walk `entities` (an assembly's `Contents.Entities`, or a `NestedEntities`
/// list) depth first, appending one row per non-namespace entity FCS
/// surfaces to `rows`, whatever its accessibility, nested entities included.
/// `enclosing` is the logical names of the enclosing non-namespace
/// entities, innermost first; `ns` is the outermost one's namespace, `None`
/// when there is none to inherit. `FSharpAssemblySignature.Entities` flattens
/// namespaces away, so a top-level entity reads its own `Namespace`, and a
/// nested one inherits it.
///
/// A property read that throws drops that entity's row and records why in
/// `readErrors`, naming the entity; its nested entities are still walked when
/// they can be placed, and recorded as dropped when they cannot. A dropped
/// row is therefore never silent.
///
/// This is a top-level function rather than a closure inside the batch loop:
/// a deeply nested closure there trips a JSON recursion limit in a bridge
/// test that reads this file.
let rec private collectAssemblyEntityRows
    (ns: string[] option)
    (enclosing: string list)
    (entities: System.Collections.Generic.IList<FSharpEntity>)
    (rows: System.Collections.Generic.List<AssemblyEntityRow>)
    (readErrors: System.Collections.Generic.List<string>)
    : unit =
    let where (name: string) =
        sprintf "%s/%s (namespace %s)" (String.Join("/", List.rev enclosing)) name (ns |> Option.map (fun s -> String.Join("/", s)) |> Option.defaultValue "?")
    for e in entities do
        let name =
            try Some e.LogicalName
            with ex ->
                readErrors.Add(sprintf "%s: LogicalName: %s" (where "?") ex.Message)
                None
        let isNamespace =
            try Ok e.IsNamespace
            with ex -> Error ex.Message
        let shown = Option.defaultValue "?" name
        match isNamespace with
        | Error msg -> readErrors.Add(sprintf "%s: IsNamespace: %s" (where shown) msg)
        | Ok isNs ->
            let read (field: string) (f: unit -> 'T) : 'T option =
                try Some(f ())
                with ex ->
                    readErrors.Add(sprintf "%s: %s: %s" (where shown) field ex.Message)
                    None
            let ownNs =
                match ns with
                | Some inherited -> Some inherited
                | None when isNs -> None
                | None -> read "Namespace" (fun () -> namespaceSegments e)
            if not isNs then
                let compiledName = read "CompiledName" (fun () -> e.CompiledName)
                let kind = read "Kind" (fun () -> assemblyEntityKind e)
                let access = read "Accessibility" (fun () -> assemblyEntityAccess e.Accessibility)
                let autoOpen =
                    read "AutoOpen" (fun () -> hasAutoOpenAttribute e)
                let requireQualifiedAccess =
                    read "RequireQualifiedAccess" (fun () -> hasRequireQualifiedAccessAttribute e)
                let extension =
                    read "Extension" (fun () ->
                        entityHasAttribute "System.Runtime.CompilerServices.ExtensionAttribute" e)
                match ownNs, name, compiledName, kind, access, autoOpen, requireQualifiedAccess, extension with
                | Some namespc, Some n, Some c, Some k, Some a, Some ao, Some rqa, Some ext ->
                    rows.Add
                        { Namespace = namespc
                          Enclosing = List.rev enclosing |> List.toArray
                          LogicalName = n
                          CompiledName = c
                          Kind = k
                          Access = a
                          AutoOpen = ao
                          RequireQualifiedAccess = rqa
                          Extension = ext }
                | _ -> ()
            let nested =
                try Ok e.NestedEntities
                with ex -> Error ex.Message
            match nested with
            | Error msg -> readErrors.Add(sprintf "%s: NestedEntities: %s" (where shown) msg)
            | Ok children ->
                if isNs then
                    collectAssemblyEntityRows None enclosing children rows readErrors
                else
                    match ownNs, name with
                    | Some _, Some n -> collectAssemblyEntityRows ownNs (n :: enclosing) children rows readErrors
                    // The namespace or name read failed, and is recorded: the
                    // children cannot be placed, so each is recorded as dropped.
                    | _ ->
                        for c in children do
                            let childName =
                                try c.LogicalName
                                with _ -> "?"
                            readErrors.Add(sprintf "%s/%s: dropped, enclosing entity unplaceable" (where shown) childName)

/// One IL row of the `assembly-entities` census: a `TypeDefinition`, read
/// straight from metadata.
type private IlTypeDefRow =
    { Namespace: string
      Enclosing: string[]
      Name: string
      Visibility: string
      AutoOpen: bool
      Extension: bool
      UnreadableAttribute: bool }

/// The name of a type's `TypeAttributes.VisibilityMask` value.
let private ilVisibilityName (attrs: TypeAttributes) : string =
    match attrs &&& TypeAttributes.VisibilityMask with
    | TypeAttributes.NotPublic -> "NotPublic"
    | TypeAttributes.Public -> "Public"
    | TypeAttributes.NestedPublic -> "NestedPublic"
    | TypeAttributes.NestedPrivate -> "NestedPrivate"
    | TypeAttributes.NestedFamily -> "NestedFamily"
    | TypeAttributes.NestedAssembly -> "NestedAssembly"
    | TypeAttributes.NestedFamANDAssem -> "NestedFamANDAssem"
    | TypeAttributes.NestedFamORAssem -> "NestedFamORAssem"
    | other -> failwithf "visibility %A is outside VisibilityMask's eight values" other

/// The (namespace, name) of a custom attribute's type, read from its
/// constructor: a `MemberReference` whose parent is a `TypeReference` or a
/// `TypeDefinition`, or a `MethodDefinition` whose declaring type is a
/// `TypeDefinition`. `None` for any other shape (a generic attribute's
/// `TypeSpecification` parent, say).
let private ilAttributeTypeName
    (md: System.Reflection.Metadata.MetadataReader)
    (handle: System.Reflection.Metadata.CustomAttributeHandle)
    : (string * string) option =
    let attr = md.GetCustomAttribute handle
    let ctor = attr.Constructor
    match ctor.Kind with
    | System.Reflection.Metadata.HandleKind.MemberReference ->
        let mr =
            md.GetMemberReference(System.Reflection.Metadata.MemberReferenceHandle.op_Explicit ctor)
        match mr.Parent.Kind with
        | System.Reflection.Metadata.HandleKind.TypeReference ->
            let tr =
                md.GetTypeReference(System.Reflection.Metadata.TypeReferenceHandle.op_Explicit mr.Parent)
            Some(md.GetString tr.Namespace, md.GetString tr.Name)
        | System.Reflection.Metadata.HandleKind.TypeDefinition ->
            let td =
                md.GetTypeDefinition(System.Reflection.Metadata.TypeDefinitionHandle.op_Explicit mr.Parent)
            Some(md.GetString td.Namespace, md.GetString td.Name)
        | _ -> None
    | System.Reflection.Metadata.HandleKind.MethodDefinition ->
        let m =
            md.GetMethodDefinition(System.Reflection.Metadata.MethodDefinitionHandle.op_Explicit ctor)
        let td = md.GetTypeDefinition(m.GetDeclaringType())
        Some(md.GetString td.Namespace, md.GetString td.Name)
    | _ -> None

/// The namespace and enclosing type names (outermost first) of `td`: a nested
/// type's namespace is its outermost enclosing type's.
let rec private ilTypeDefPlace
    (md: System.Reflection.Metadata.MetadataReader)
    (td: System.Reflection.Metadata.TypeDefinition)
    (acc: string list)
    : string * string list =
    let parent = td.GetDeclaringType()
    if parent.IsNil then
        md.GetString td.Namespace, acc
    else
        let p = md.GetTypeDefinition parent
        ilTypeDefPlace md p (md.GetString p.Name :: acc)

/// One IL row of the `assembly-entities` extension universe: a
/// `MethodDefinition` that carries `ExtensionAttribute`, or is an accessor of
/// a property or event that does (or carries an attribute whose type cannot
/// be named, which might be it).
type private IlExtensionMethodRow =
    { Namespace: string
      Enclosing: string[]
      Name: string
      IsStatic: bool
      UnreadableAttribute: bool }

/// Whether `attrs` might mark an extension, and whether an unreadable
/// attribute is why it might: `Some false` when one is
/// `System.Runtime.CompilerServices.ExtensionAttribute` and none is
/// unreadable, `Some true` when one is unreadable, `None` otherwise.
let private ilExtensionMark
    (md: System.Reflection.Metadata.MetadataReader)
    (attrs: System.Reflection.Metadata.CustomAttributeHandleCollection)
    : bool option =
    let names = [ for ca in attrs -> ilAttributeTypeName md ca ]
    if names |> List.exists Option.isNone then Some true
    elif names |> List.contains (Some("System.Runtime.CompilerServices", "ExtensionAttribute")) then Some false
    else None

/// Every extension-universe row of the metadata `md`, in method order: each
/// method whose own attributes might mark it, and each accessor (getter,
/// setter, adder, remover, raiser, others) of a property or event whose
/// attributes might. A method counted twice is one row, unreadable when
/// either reason is.
let private ilExtensionMethodRows (md: System.Reflection.Metadata.MetadataReader) : IlExtensionMethodRow[] =
    let counted = System.Collections.Generic.Dictionary<System.Reflection.Metadata.MethodDefinitionHandle, bool>()
    let count (unreadable: bool) (h: System.Reflection.Metadata.MethodDefinitionHandle) =
        if not h.IsNil then
            match counted.TryGetValue h with
            | true, prior -> counted.[h] <- prior || unreadable
            | false, _ -> counted.[h] <- unreadable
    for th in md.TypeDefinitions do
        let td = md.GetTypeDefinition th
        for mh in td.GetMethods() do
            ilExtensionMark md (md.GetMethodDefinition(mh).GetCustomAttributes())
            |> Option.iter (fun unreadable -> count unreadable mh)
        for ph in td.GetProperties() do
            let pd = md.GetPropertyDefinition ph
            match ilExtensionMark md (pd.GetCustomAttributes()) with
            | Some unreadable ->
                let a = pd.GetAccessors()
                for h in Seq.append [ a.Getter; a.Setter ] a.Others do
                    count unreadable h
            | None -> ()
        for eh in td.GetEvents() do
            let ed = md.GetEventDefinition eh
            match ilExtensionMark md (ed.GetCustomAttributes()) with
            | Some unreadable ->
                let a = ed.GetAccessors()
                for h in Seq.append [ a.Adder; a.Remover; a.Raiser ] a.Others do
                    count unreadable h
            | None -> ()
    [| for mh in md.MethodDefinitions do
           match counted.TryGetValue mh with
           | true, unreadable ->
               let m = md.GetMethodDefinition mh
               let td = md.GetTypeDefinition(m.GetDeclaringType())
               let ns, enclosing = ilTypeDefPlace md td []
               yield
                   { Namespace = ns
                     Enclosing = List.toArray (enclosing @ [ md.GetString td.Name ])
                     Name = md.GetString m.Name
                     IsStatic = m.Attributes.HasFlag MethodAttributes.Static
                     UnreadableAttribute = unreadable }
           | false, _ -> () |]

/// Every `TypeDefinition` row of the assembly at `path`, `<Module>` and nested
/// types included, and its extension universe ([`ilExtensionMethodRows`]),
/// read with `System.Reflection.Metadata`: a reader independent of FCS's.
let private ilTypeDefRows (path: string) : IlTypeDefRow[] * IlExtensionMethodRow[] * bool =
    use stream = File.OpenRead path
    use pe = new System.Reflection.PortableExecutable.PEReader(stream)
    let md = System.Reflection.Metadata.PEReaderExtensions.GetMetadataReader pe
    let rows: IlTypeDefRow[] =
        [| for h in md.TypeDefinitions do
             let td = md.GetTypeDefinition h
             let ns, enclosing = ilTypeDefPlace md td []
             let names = [ for ca in td.GetCustomAttributes() -> ilAttributeTypeName md ca ]
             let has (n: string) (t: string) = names |> List.contains (Some(n, t))
             { Namespace = ns
               Enclosing = List.toArray enclosing
               Name = md.GetString td.Name
               Visibility = ilVisibilityName td.Attributes
               AutoOpen = has "Microsoft.FSharp.Core" "AutoOpenAttribute"
               Extension = has "System.Runtime.CompilerServices" "ExtensionAttribute"
               UnreadableAttribute = names |> List.exists Option.isNone } |]
    let hasFSharpMarker =
        md.GetAssemblyDefinition().GetCustomAttributes()
        |> Seq.exists (fun ca ->
            ilAttributeTypeName md ca = Some("Microsoft.FSharp.Core", "FSharpInterfaceDataVersionAttribute"))
    rows, ilExtensionMethodRows md, hasFSharpMarker

/// FCS's view of `asm` for the `assembly-entities` kind: every entity at
/// every accessibility ([`collectAssemblyEntityRows`]) and, of an F# assembly,
/// every value that might be an extension ([`collectExtensionRows`]).
let private fcsAssemblyEntities (asm: FSharpAssembly) =
    let rows = System.Collections.Generic.List<AssemblyEntityRow>()
    let extRows = System.Collections.Generic.List<ExtensionMemberRow>()
    let readErrors = System.Collections.Generic.List<string>()
    collectAssemblyEntityRows None [] asm.Contents.Entities rows readErrors
    let ccu = internalValue asm "RawCcuThunk"
    if internalValue ccu "IsFSharp" :?> bool then
        collectExtensionRows [] [] (internalValue ccu "Contents") extRows
    {| Seen = true
       Error = (null: string | null)
       Entities = rows.ToArray()
       ExtensionMembers = extRows.ToArray()
       ReadErrors = readErrors.ToArray() |}

/// The `assembly-entities` report for one referenced file: FCS's entities (when
/// FCS loaded the file as one of `checkResults`' referenced assemblies) and an
/// independent IL reader's `TypeDefinition` rows.
let private assemblyEntitiesOf (checkResults: FSharpCheckFileResults) (file: string) =
    let absolute = Path.GetFullPath file
    let fcs =
        try
            match referencedAssemblyOf checkResults.ProjectContext absolute with
            | None ->
                {| Seen = false
                   Error = (null: string | null)
                   Entities = [||]
                   ExtensionMembers = [||]
                   ReadErrors = [||] |}
            | Some asm -> fcsAssemblyEntities asm
        with ex ->
            {| Seen = false
               Error = ex.Message
               Entities = [||]
               ExtensionMembers = [||]
               ReadErrors = [||] |}
    let il =
        try
            let rows, extensionMethods, hasFSharpMarker = ilTypeDefRows absolute
            {| Error = (null: string | null)
               Rows = rows
               HasFSharpMarker = hasFSharpMarker
               ExtensionMethods = extensionMethods |}
        with ex ->
            {| Error = ex.Message; Rows = [||]; HasFSharpMarker = false; ExtensionMethods = [||] |}
    {| File = absolute; Fcs = fcs; Il = il |}

/// A `referenced` request's answer: `{ op, projects, check, target }`, where
/// `target` is a project `check` references. FCS checks `check` with `target`
/// handed to it from source, as a check request does, and the answer is what
/// crosses that boundary:
///
/// - `Signature`: `target`'s raw signature streams and its assembly-level
///   `InternalsVisibleTo` and `AutoOpen` strings ([`rawSignatureOf`]), for the
///   caller to decode itself;
/// - `Entities`, `ExtensionMembers`, `ReadErrors`: FCS's view of the assembly
///   `check` imports for `target`, as the `assembly-entities` kind reports a
///   DLL's ([`fcsAssemblyEntities`]);
/// - `Diagnostics`: `target`'s own check's.
///
/// Where the oracle can describe no source reading it answers
/// `{ Refused: { Cause, Detail } }` ([`OracleRefusal`]): FCS reads `target`
/// from its DLL (`ReadsDll`), or may (`MayReadDll`); a source may hold a line
/// directive (`LineDirective`); FCS resolved an assembly the request does not
/// name (`UnnamedReference`).
///
/// Every project `check` reads from source is checked first, each alone and
/// after those it reads, and each one's assembly data read: FCS reads a
/// project whose data is `Unavailable` from its DLL, so a dependant's check
/// would try to open a file the request does not name. The refusal names the
/// project. Only when FCS reads all of them from source is `target` read
/// through `check`.
let private respondGraphReferenced (checker: FSharpChecker) (root: JsonElement) =
    let graph = parseGraphCheckWith [ "target" ] root
    let target =
        match root.TryGetProperty "target" with
        | true, v -> strictString "target" v
        | _ -> failwith "request: missing field target"
    let referencesTarget =
        graph.Check.References
        |> List.exists (function
            | ProjectRef q -> q = target
            | Dll _ -> false)
    if not referencesTarget then
        failwithf "target %s is no project reference of %s" target graph.Check.Id
    if Directory.Exists unwrittenRoot then
        failwithf "invariant: %s exists, so a project reference could be read from disk" unwrittenRoot
    let built, outputOf = graphOptions graph
    let producer = graph.ById.[target]
    // Every project `check` reads from source, the target among them, in
    // dependency order (`graph.Order`, each after the projects it reads), is
    // checked alone and its assembly data read: FCS reads a project whose
    // data is `Unavailable` from its DLL, so a dependant's check, the
    // target's or `check`'s, would try to open a file the request does not
    // name. Each was checked against exactly the references the request
    // names, so the target's signature describes that environment and no
    // other.
    let reached = graph.Order |> List.filter (fun p -> p.Id <> graph.Check.Id)
    let mutable answer = None
    for p in reached do
        let results, release = checkProjectNowWith false checker built.[p.Id] "fcs-dump-graph-referenced"
        try
            requireResolvedSet graph p results
            let failed =
                results.Diagnostics
                |> Array.exists (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
            match assemblyData checker built.[p.Id] (outputOf p.Id) with
            | Ok(Some data) ->
                if p.Id = target then
                    answer <- Some(rawSignatureOf data, results.Diagnostics)
            | Ok None when failed ->
                // FCS answers `Unavailable` alike for a type-provider project
                // (its own attribute, or a reference's alias of it) and for
                // one whose assembly data failed to build
                // (`IncrementalBuild.fs`, `tcAssemblyDataOpt`), and then may
                // read it from disk: which it is cannot be told.
                raise (
                    OracleRefusal(
                        "MayReadDll",
                        sprintf "project %s: FCS may read it from its DLL: its check fails, and FCS built it no assembly data" p.Id
                    )
                )
            | Ok None ->
                raise (OracleRefusal("ReadsDll", sprintf "project %s: FCS reads it from its DLL, not from source" p.Id))
            | Error why -> failwithf "project %s: cannot read its assembly data: %s" p.Id why
        finally
            release ()
    let signature, producerDiagnostics =
        match answer with
        | Some answer -> answer
        | None -> failwithf "invariant: target %s is not in its own closure" target
    let checkedResults, release =
        checkProjectNowWith false checker built.[graph.Check.Id] "fcs-dump-graph-referenced"
    try
        // FCS built the target's assembly data, so `check` imports it: an
        // import of anything else is not what a dependant reads.
        let view =
            match
                checkedResults.ProjectContext.GetReferencedAssemblies()
                |> List.filter (fun a -> a.SimpleName = producer.AssemblyName)
            with
            | [ a ] ->
                requireResolvedSet graph graph.Check checkedResults
                fcsAssemblyEntities a
            | found ->
                failwithf "invariant: %s imports %d assemblies named %s" graph.Check.Id found.Length producer.AssemblyName
        {| Found =
            {| Entities = view.Entities
               ExtensionMembers = view.ExtensionMembers
               ReadErrors = view.ReadErrors
               Signature = signature
               Diagnostics = producerDiagnostics |> Array.map projectDiagnostic |} |}
    finally
        release ()

/// `uses-project-graph-batch`: one JSON request per stdin line, one compact
/// response per stdout line.
///
/// ```text
/// project = { "id", "assemblyName", "target": "library"|"exe",
///             "langVersion": "<major>.<minor>",
///             "sources": [<abs path>…], "defines": [<symbol>…],
///             "references": [ {"dll": <abs path>} | {"project": <id>} … ] }
/// { "op": "check", "projects": [project…], "check": <id> }
///   → { Files: [{Path, Diagnostics, Uses}], Diagnostics, Referenced: [{Id, AssemblyName, Diagnostics}] }
/// { "op": "compile", "project": project, "outDir": <abs path> }
///   → { Diagnostics, Output: <the DLL>, or null when the compile failed }
/// { "op": "referenced", "projects": [project…], "check": <id>, "target": <id> }
///   → { Found: { Entities, ExtensionMembers, ReadErrors,
///                Signature: { Streams: [{Ccu, Primary, B}], InternalsVisibleTo, AutoOpens },
///                Diagnostics } }   (streams in hex)
///   | { Refused: { Cause, Detail } }   (see [`respondGraphReferenced`])
/// ```
///
/// Every op builds the argument vector from [`graphArgv`]'s template. `check`
/// hands each project reference to FCS from source, its `-r:` naming a file
/// that does not exist; the file records come from the whole-project check
/// ([`projectCheckRecords`]). Anything outside the request type is a
/// `BatchError`.
let private usesProjectGraphBatchCore () =
    let checker = projectChecker ()
    let compact = buildOptionsCompact ()
    let planted = plantedDefect ()
    let plantedAnswers = System.Collections.Generic.Dictionary<string, string>()
    let respond (line: string) : string =
        try
            use doc = JsonDocument.Parse(line: string)
            let root = doc.RootElement
            let op =
                match root.ValueKind with
                | JsonValueKind.Object ->
                    match root.TryGetProperty "op" with
                    | true, v -> strictString "op" v
                    | _ -> failwith "request: missing field op"
                | _ -> failwith "request: expected an object"
            // Nothing an earlier request read is reused, whatever the op.
            // FCS's caches are keyed by options and by a file's path and
            // timestamp (the background compiler's builders, the
            // process-wide assembly reader and imported CCU caches), so a
            // source or DLL rewritten with its timestamp unchanged would
            // otherwise be answered, or compiled against, from what was read
            // before.
            checker.InvalidateAll()
            match op with
            | "check" -> JsonSerializer.Serialize(respondGraphCheck checker root, compact)
            | "compile" -> JsonSerializer.Serialize(respondGraphCompile planted checker root, compact)
            | "referenced" ->
                let answer () =
                    try
                        JsonSerializer.Serialize(respondGraphReferenced checker root, compact)
                    with :? OracleRefusal as refusal ->
                        JsonSerializer.Serialize({| Refused = {| Cause = refusal.Cause; Detail = refusal.Message |} |}, compact)
                let key =
                    match root.TryGetProperty "target" with
                    | true, v when v.ValueKind = JsonValueKind.String -> v.GetString() |> Option.ofObj
                    | _ -> None
                match key with
                | Some key when planted = ReferencedCache ->
                    match plantedAnswers.TryGetValue key with
                    | true, earlier -> earlier
                    | false, _ ->
                        let fresh = answer ()
                        plantedAnswers[key] <- fresh
                        fresh
                | _ -> answer ()
            | other -> failwithf "request: unknown op %s" other
        with ex ->
            JsonSerializer.Serialize({| BatchError = ex.Message |}, compact)
    answerEachLine respond

/// [`usesProjectGraphBatchCore`] on a large-stack thread, as
/// [`usesProjectBatch`] runs its core.
let private usesProjectGraphBatch () =
    // FCS keeps the assemblies it read in a small strong cache and a weak
    // one, so whether a later request meets an earlier one's reader would
    // depend on the collector. Holding every reader strongly makes the
    // oracle's answers depend only on its own clearing (`InvalidateAll` per
    // request). Read when FCS's binary reader first loads, so set first.
    Environment.SetEnvironmentVariable("FSharp_StronglyHeldBinaryReaderCacheSize", "1000000")
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try usesProjectGraphBatchCore ()
                with ex -> captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

/// Whether the assembly at `path` embeds an F# signature resource: the pickle
/// whose entities `assembly-entities` grades through FCS. Unreadable counts
/// as no.
let private carriesFSharpSignature (path: string) : bool =
    try
        use stream = File.OpenRead path
        use pe = new System.Reflection.PortableExecutable.PEReader(stream)
        let md = System.Reflection.Metadata.PEReaderExtensions.GetMetadataReader pe
        md.ManifestResources
        |> Seq.exists (fun h ->
            md.GetString(md.GetManifestResource(h).Name).StartsWith("FSharpSignature", StringComparison.Ordinal))
    with _ -> false

/// For an `assembly-entities` request, `switches` (a script's options) without
/// any reference whose file name is a requested F# assembly's; any other
/// `kind`'s switches unchanged. FCS would load a script reference of the same
/// name (the implicit FSharp.Core, say) in preference to the appended
/// request, leaving the requested pickle unread. Only an F# assembly's FCS
/// view is graded, and replacing a framework reference with an older facade
/// of the same name (netstandard.library's `System.Runtime.dll`) aborts the
/// check, so no other reference is replaced.
///
/// Top-level, and applied inside an existing binding rather than a new `let` in the batch loop,
/// for the reason [`collectAssemblyEntityRows`] gives: every `let` in that
/// loop's sequence nests the rest of it one level deeper in the AST.
let private dropScriptRefsNamedLike (kind: string) (refs: string list) (switches: string[]) : string[] =
    if kind <> "assembly-entities" then switches else
    let requested =
        refs
        |> List.filter carriesFSharpSignature
        |> List.map Path.GetFileName
    let referencedFile (o: string) =
        if o.StartsWith("-r:") || o.StartsWith("/r:") then Some(o.Substring 3)
        elif o.StartsWith("--reference:") then Some(o.Substring "--reference:".Length)
        else None
    let isRequested (p: string) =
        let name = Path.GetFileName p
        requested |> List.exists (fun r -> String.Equals(r, name, StringComparison.OrdinalIgnoreCase))
    switches |> Array.filter (fun o -> not (referencedFile o |> Option.exists isRequested))

/// Every member FCS reads as an extension in the referenced assembly at
/// `target` (the `extension-members` request): an F# optional extension
/// (`IsExtensionMember`), or a method or accessor under `[<Extension>]` in a
/// non-generic type that carries it too (FCS's
/// `IsTyconRefUsedForCSharpStyleExtensionMembers` and the method's own
/// marker). Each by the name a call spells (its `LogicalName`, which a
/// `[<CompiledName>]` does not move), with the namespace that holds its
/// top-level type. Kept out of the batch loop, whose nesting the bridge test
/// serialises (`fcs_dump_handles_a_non_trivial_source`).
let private extensionMembersOf (checkResults: FSharpCheckFileResults) (target: string) =
    let assembly =
        checkResults.ProjectContext.GetReferencedAssemblies()
        |> List.tryFind (fun a ->
            match a.FileName with
            | Some f -> String.Equals(Path.GetFullPath f, target, System.StringComparison.OrdinalIgnoreCase)
            | None -> false)
        |> Option.defaultWith (fun () -> failwithf "extension-members: %s not referenced" target)
    let marked (attrs: System.Collections.Generic.IList<FSharpAttribute>) =
        attrs
        |> Seq.exists (fun a ->
            a.AttributeType.TryFullName = Some "System.Runtime.CompilerServices.ExtensionAttribute")
    let safe f = try f () with _ -> false
    let rows = ResizeArray<_>()
    let emit (ns: string) (e: FSharpEntity) (m: FSharpMemberOrFunctionOrValue) (style: string) (isInstance: bool) =
        rows.Add(
            {| Namespace = ns
               Entity = (try e.FullName with _ -> e.LogicalName)
               Name = m.LogicalName
               CompiledName = (try m.CompiledName with _ -> "")
               Style = style
               IsInstance = isInstance |})
    let accessorsOf (m: FSharpMemberOrFunctionOrValue) =
        [ if safe (fun () -> m.HasGetterMethod) then yield m.GetterMethod
          if safe (fun () -> m.HasSetterMethod) then yield m.SetterMethod
          if safe (fun () -> m.IsEvent) then
              yield m.EventAddMethod
              yield m.EventRemoveMethod ]
    let memberRows (ns: string) (e: FSharpEntity) container (m: FSharpMemberOrFunctionOrValue) =
        if safe (fun () -> m.IsExtensionMember) then
            emit ns e m "fsharp" (safe (fun () -> m.IsInstanceMember))
        elif container then
            for x in m :: accessorsOf m do
                if safe (fun () -> not x.IsProperty && not x.IsEvent && marked x.Attributes) then
                    emit ns e x "csharp" true
    let rec walk (ns: string) (e: FSharpEntity) =
        if e.IsNamespace then
            let here = if ns = "" then e.LogicalName else ns + "." + e.LogicalName
            for c in e.NestedEntities do walk here c
        else
            let container = safe (fun () -> marked e.Attributes && e.GenericParameters.Count = 0)
            for m in (try e.MembersFunctionsAndValues :> seq<_> with _ -> Seq.empty) do
                memberRows ns e container m
            for c in (try e.NestedEntities :> seq<_> with _ -> Seq.empty) do
                walk ns c
    for e in assembly.Contents.Entities do
        let ns = if e.IsNamespace then "" else (try Option.defaultValue "" e.Namespace with _ -> "")
        walk ns e
    rows.ToArray()

/// The names FCS's completion lists at the end of `text`'s last line with an
/// empty partial name: every name in scope there, as `DisplayName`s, each
/// once. The list hides an entry a later one shadows, so it supplies names
/// only; what a name binds is the `uses` op's to answer.
let private namesInScopeAtEnd
    (parseResults: FSharpParseFileResults)
    (checkResults: FSharpCheckFileResults)
    (text: string)
    : string[] =
    let lines = text.Split('\n')
    let lineText = lines.[lines.Length - 1].TrimEnd('\r')

    checkResults.GetDeclarationListSymbols(
        Some parseResults,
        lines.Length,
        lineText,
        FSharp.Compiler.EditorServices.PartialLongName.Empty lineText.Length
    )
    |> List.collect (List.map (fun u -> u.Symbol.DisplayName))
    |> List.distinct
    |> List.sort
    |> List.toArray

/// Resident, multi-projection single-file oracle: the amortised-startup engine
/// behind `sema`'s per-case differential loops (`resolve_diff`, `infer_*_diff`,
/// `attr_resolution_diff`, `overloads_oracle`, …). Each of those otherwise spawns
/// one `dotnet fcs-dump <kind> <file>` per snippet and pays the ~1.6 s .NET + FCS
/// cold-start *every* time; driven as a [`BatchChild`]-style resident child it is
/// paid once per pool slot for the whole test binary — the same amortisation
/// `dumpAstBatch` gives the `cst` parser diffs, extended to carry per-request
/// fixture references and to fan several projections through one warm checker.
///
/// Protocol: one JSON request per stdin line,
/// `{ "kind": <projection>, "path": <abs .fs>, "refs": [<dll>…], "langversion": <token>? }`
/// (`langversion` optional: the `<LangVersion>` to check at), and exactly
/// one compact JSON response line — the SAME payload the matching one-shot
/// `dumpXxx` emits. The one-shots serialise with `buildOptions ()`
/// (`WriteIndented = true`); this uses `buildOptionsCompact ()` so the response
/// is a single line (the transport is line-delimited), which is invisible to the
/// Rust `serde_json` consumers (whitespace-insensitive) — so no consumer changes.
///
/// A per-request failure is reported as `{ "BatchError": <msg> }` rather than
/// thrown: throwing would kill the resident child mid-batch, so one bad snippet
/// would respawn-storm and eventually panic every *later* request too. The Rust
/// driver turns the sentinel back into the loud panic the one-shot's `failwith`
/// would have raised, so a genuinely broken case still fails its own test, alone.
let private fileBatchCore () =
    // `keepAssemblyContents` so the `types` / `binder-types` / `overloads`
    // projections can read the elaborated implementation file; harmless to the
    // `uses` / `attrs` projections (they never touch it). One checker, reused for
    // every request, is what makes the referenced-assembly reads warm.
    let checker = liveChecker (FSharpChecker.Create(keepAssemblyContents = true))
    let compact = buildOptionsCompact ()

    let respond (line: string) : string =
        try
            let request = fileRequest line
            let kind = request.Kind
            let refs = requestReferences request.Refs
            match request.Target with
            | Project paths ->
                let files = typesProjectFiles checker (paths |> Array.map Path.GetFullPath) (requestRefArgs refs)
                JsonSerializer.Serialize({| Files = files |}, compact)
            | OneFile path ->
                let absolute = Path.GetFullPath path
                let refArgs = requestRefArgs refs

                let text = readSourceText absolute
                let sourceText = SourceText.ofString text

                // Mirror the one-shot handlers exactly: script-mode options (SDK
                // refs, no .fsproj) plus this request's fixture refs, fail hard on a
                // *reference-resolution* error, then parse-and-check.
                let opts0, scriptDiags =
                    scriptOptions checker absolute sourceText [||]
                let langVersionArgs = pinnedLangVersionArgs request.LangVersion
                let scriptSwitches =
                    if Array.isEmpty langVersionArgs then opts0.OtherOptions
                    else
                        opts0.OtherOptions
                        |> Array.filter (fun o ->
                            not (o.StartsWith("--langversion:") || o.StartsWith("/langversion:")))
                let opts =
                    { opts0 with
                        OtherOptions =
                            Array.concat [ dropScriptRefsNamedLike kind refs scriptSwitches; refArgs; langVersionArgs ] }
                let blocking =
                    scriptDiags
                    |> List.filter (fun d ->
                        d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
                if not (List.isEmpty blocking) then
                    let summary =
                        blocking
                        |> List.map (fun d -> sprintf "FS%04d: %s" d.ErrorNumber d.Message)
                        |> String.concat "; "
                    failwithf "script resolution failed: %s" summary

                let parseResults, checkAnswer =
                    checker.ParseAndCheckFileInProject(
                        absolute, 0, sourceText, opts, userOpName = "fcs-dump-file-batch")
                    |> Async.RunSynchronously
                let checkResults =
                    match checkAnswer with
                    | FSharpCheckFileAnswer.Succeeded r -> r
                    | FSharpCheckFileAnswer.Aborted -> failwith "type-check aborted"

                let implFile () =
                    match checkResults.ImplementationFile with
                    | Some impl -> impl
                    | None -> failwith "no implementation file (keepAssemblyContents not honoured?)"

                let errorLines () =
                    checkResults.Diagnostics
                    |> Array.filter (fun d ->
                        d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
                    |> Array.map (fun d ->
                        {| Line = d.StartLine; Code = d.ErrorNumber; Message = d.Message |})

                match kind with
                | "uses" ->
                    let uses =
                        checkResults.GetAllUsesOfAllSymbolsInFile()
                        |> Seq.map projectSymbolUse
                        |> Seq.toArray
                    JsonSerializer.Serialize({| Uses = uses |}, compact)
                | "attrs" ->
                    let attrs = collectAttrRecords parseResults.ParseTree checkResults
                    JsonSerializer.Serialize({| Attrs = attrs; Errors = errorLines () |}, compact)
                | "types" ->
                    let exprs, unconverted = collectExprTypes true (implFile ())
                    JsonSerializer.Serialize(
                        {| File = absolute
                           Exprs = exprs
                           Errors = errorLines ()
                           Warnings = warningRecords checkResults.Diagnostics
                           Unconverted = unconverted |}, compact)
                | "binder-types" ->
                    let binders, unconverted = collectBinderTypes (implFile ())
                    JsonSerializer.Serialize(
                        {| File = absolute
                           Binders = binders
                           Errors = errorLines ()
                           Unconverted = unconverted |}, compact)
                | "parse-errors" ->
                    // The parse's own errors, which `checkResults.Diagnostics` (every
                    // other kind's `Errors`) need not carry: a language-version
                    // feature error FCS reports while parsing can be missing there.
                    // Batch-only.
                    JsonSerializer.Serialize({| Errors = errorRecords parseResults.Diagnostics |}, compact)
                | "check-diagnostics" ->
                    // The check's diagnostics with their ranges, for the language
                    // features FCS checks only in the type checker. Batch-only.
                    JsonSerializer.Serialize({| Diagnostics = rangedRecords checkResults.Diagnostics |}, compact)
                | "check-currencies" ->
                    // See `checkCurrencies`. Batch-only.
                    checkCurrencies compact checkResults
                | "overloads" ->
                    let calls = collectOverloads (implFile ())
                    JsonSerializer.Serialize({| File = absolute; Calls = calls; Errors = errorLines () |}, compact)
                | "names-in-scope" ->
                    let names = namesInScopeAtEnd parseResults checkResults text
                    JsonSerializer.Serialize({| Names = names; Errors = errorLines () |}, compact)
                | "assembly-entities" ->
                    // Every entity each of `refs` declares, at every
                    // accessibility: FCS's view of the loaded assembly and an
                    // independent IL reader's TypeDefinition rows. Batch-only.
                    let assemblies = refs |> List.map (assemblyEntitiesOf checkResults) |> List.toArray
                    JsonSerializer.Serialize({| Assemblies = assemblies |}, compact)
                | "extension-members" ->
                    // See `extensionMembersOf`. Batch-only.
                    let target =
                        match refs with
                        | first :: _ -> Path.GetFullPath first
                        | [] -> failwith "extension-members: no reference to read"
                    JsonSerializer.Serialize({| Members = extensionMembersOf checkResults target |}, compact)
                | other ->
                    failwithf "unknown kind %s" other
        with ex ->
            JsonSerializer.Serialize({| BatchError = ex.Message |}, compact)

    answerEachLine respond

/// [`fileBatchCore`] on a large-stack thread, mirroring [`dumpAstBatch`]: the
/// `types` / `binder-types` projections serialise a deeply-nested typed tree,
/// which can recurse past the default 1 MB stack and take the whole resident
/// child down with an uncatchable `StackOverflowException`. 512 MB clears it.
let private fileBatch () =
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try fileBatchCore ()
                with ex -> captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

/// Tolerant, per-file census driver for the Phase-3 *type* scoping measurement
/// (`crates/sema/tests/types_census.rs`) — the type-side sibling of
/// [`dumpUsesCensusBatchCore`]. Reads source paths from stdin, one per line, and
/// for each type-checks it *in isolation* (against the SDK reference set,
/// [`singleFileOptions`]) with `keepAssemblyContents`, then emits one compact JSON line
/// `{ Path, Ok, Error, Exprs: [{ Range, Kind, Type }] }`, plus `Unconverted` (see
/// [`UnconvertedDeclaration`]) when the check succeeded.
///
/// NEVER aborts on a type error: a file checked without its siblings still yields
/// a (partial) elaborated tree for the parts FCS could check, exactly the
/// population the census measures. A file FCS cannot elaborate at all surfaces as
/// `Ok = false` with no exprs (the type-side analogue of an unresolved use simply
/// not appearing), and the Rust side reports that fraction.
let private dumpTypesCensusBatchCore () =
    let options = buildOptionsCompact ()
    let checker = liveChecker (FSharpChecker.Create(keepAssemblyContents = true))
    let sdkOptions = System.Collections.Generic.Dictionary<string, FSharpProjectOptions>()

    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let path = (Option.ofObj line |> Option.defaultValue "").Trim()
        if path <> "" then
            let absolute = Path.GetFullPath path
            let json =
                try
                    match singleFileOptions checker sdkOptions absolute "fcs-dump-types-census.fsproj" with
                    | Error message ->
                        JsonSerializer.Serialize(
                            {| Path = path
                               Ok = false
                               Error = message
                               Exprs = ([||]: obj[]) |}, options)
                    | Ok projOpts ->
                        let sourceText = SourceText.ofString (readRegularText absolute)
                        let parseResults, checkAnswer =
                            checker.ParseAndCheckFileInProject(
                                absolute, 0, sourceText, projOpts, userOpName = "fcs-dump-types-census")
                            |> Async.RunSynchronously
                        refuseReferenceDirectives absolute parseResults.ParseTree
                        match checkAnswer with
                        | FSharpCheckFileAnswer.Succeeded r ->
                            match r.ImplementationFile with
                            | Some impl ->
                                let exprs, unconverted = collectExprTypes false impl
                                JsonSerializer.Serialize(
                                    {| Path = path
                                       Ok = true
                                       Error = ""
                                       Exprs = exprs
                                       Unconverted = unconverted |}, options)
                            | None ->
                                JsonSerializer.Serialize(
                                    {| Path = path
                                       Ok = false
                                       Error = "no implementation file"
                                       Exprs = ([||]: obj[]) |}, options)
                        | FSharpCheckFileAnswer.Aborted ->
                            JsonSerializer.Serialize(
                                {| Path = path
                                   Ok = false
                                   Error = "type-check aborted"
                                   Exprs = ([||]: obj[]) |}, options)
                with ex ->
                    JsonSerializer.Serialize(
                        {| Path = path; Ok = false; Error = ex.Message; Exprs = ([||]: obj[]) |}, options)
            writeAnswer
                (fun message ->
                    JsonSerializer.Serialize({| Path = path; Ok = false; Error = message; Exprs = ([||]: obj[]) |}, options))
                json
        line <- Console.In.ReadLine()

/// Batch type-census driver on a large-stack thread, mirroring
/// [`dumpUsesCensusBatch`]: elaborating a deeply-nested file can recurse far
/// enough to overflow the default 1 MB stack, so give it 512 MB of headroom.
let private dumpTypesCensusBatch () =
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try
                    dumpTypesCensusBatchCore ()
                with ex ->
                    captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

// ============================================================================
// Source XML-doc oracle (`xmldoc-batch`): the `///` documentation FCS attaches
// to the symbol of every use in the checked sources, keyed by the use's range.
// ============================================================================

/// One symbol use — a defining occurrence or any other — and the documentation
/// FCS attaches to the symbol it binds: what a tooltip at that use shows.
///
/// `Unprocessed` is `XmlDoc.UnprocessedLines` — the `///` lines exactly as the
/// lexer collected them (text after the three slashes) — and `Elaborated` is
/// `XmlDoc.GetElaboratedXmlLines()`, the same lines after FCS's implicit-`<summary>` rule.
/// Both are `null` when the symbol has no `FromXmlText` documentation (an empty
/// list is an *attached-but-empty* doc, which is distinct). `FromFile` marks a
/// doc FCS would read from an assembly's `.xml` instead: never expected for a
/// symbol defined in the checked sources, so a consumer should treat it as an
/// oracle surprise rather than as "no documentation".
let private projectXmlDocUse (u: FSharpSymbolUse) =
    let kind =
        match u.Symbol with
        | :? FSharpEntity -> "entity"
        | :? FSharpMemberOrFunctionOrValue -> "member"
        | :? FSharpUnionCase -> "unioncase"
        | :? FSharpField -> "field"
        | :? FSharpActivePatternCase -> "activepatterncase"
        | :? FSharpGenericParameter -> "genericparameter"
        | :? FSharpParameter -> "parameter"
        | _ -> "other"
    let isCompilerGenerated =
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m -> (try m.IsCompilerGenerated with _ -> false)
        | _ -> false
    let isConstructor =
        match u.Symbol with
        | :? FSharpMemberOrFunctionOrValue as m -> (try m.IsConstructor with _ -> false)
        | _ -> false
    let unprocessed, elaborated, fromFile, error =
        try
            match sourceSymbolXmlDoc u.Symbol with
            | None -> null, null, false, null
            | Some(FSharpXmlDoc.FromXmlText doc) ->
                box doc.UnprocessedLines, box (doc.GetElaboratedXmlLines()), false, null
            | Some(FSharpXmlDoc.FromXmlFile _) -> null, null, true, null
            | Some FSharpXmlDoc.None -> null, null, false, null
        with ex ->
            null, null, false, box ex.Message
    {| Name = u.Symbol.DisplayName
       Kind = kind
       Range = u.Range
       IsFromDefinition = u.IsFromDefinition
       IsCompilerGenerated = isCompilerGenerated
       IsConstructor = isConstructor
       Unprocessed = unprocessed
       Elaborated = elaborated
       FromFile = fromFile
       Error = error |}

/// Type-check `paths` (Compile order) as one project and report each file's
/// symbol uses with the documentation FCS attaches, from the whole-project
/// check ([`projectCheckRecords`]). The SDK reference switches (FSharp.Core +
/// the runtime reference pack) come from script resolution on the first file,
/// per request, so no request's answer depends on another's.
let private xmlDocProjectFiles
    (checker: FSharpChecker)
    (paths: string[])
    (refArgs: string[])
    (exclusiveRefs: bool)
    (defineArgs: string[])
    (langVersionArgs: string[])
    (assemblyName: string option)
    (inputsMayChange: bool)
    =
    // The SDK's references alone, as in `usesProjectFiles`: no source's text.
    admitProjectCheck inputsMayChange
    let baseOpts, _ = projectScriptOptions checker paths.[0] "" [||]
    let dir = Option.ofObj (Path.GetDirectoryName(paths.[0])) |> Option.defaultValue "."
    let switches =
        baseOpts.OtherOptions
        |> Array.filter (fun o -> o.StartsWith("-") || o.StartsWith("/"))
        |> Array.filter (fun o ->
            not (o.StartsWith("--langversion:") || o.StartsWith("/langversion:") || isOutputSwitch o))
    let projOpts =
        { baseOpts with
            ProjectFileName = Path.Combine(dir, "fcs-dump-xmldoc.fsproj")
            SourceFiles = paths
            OtherOptions =
                // `exclusiveRefs`: the caller's refs are the whole set (a real
                // project's composed references), so the SDK's own are dropped
                // and `--noframework` stops FCS looking for one — exactly as
                // `usesProjectFiles` does.
                let switches =
                    if exclusiveRefs then
                        let kept =
                            switches
                            |> Array.filter (fun o ->
                                not (o.StartsWith("-r:") || o.StartsWith("/r:") || o.StartsWith("--reference:")))
                        if kept |> Array.contains "--noframework" then kept
                        else Array.append kept [| "--noframework" |]
                    else
                        switches
                Array.concat [ switches; refArgs; defineArgs; langVersionArgs; assemblyNameArgs dir assemblyName ]
            UseScriptResolutionRules = false }
    checkedProjectRecords checker projOpts "fcs-dump-xmldoc" (fun _ -> projectXmlDocUse) paths inputsMayChange

/// Resident source-XML-doc oracle. One JSON request per stdin line —
/// `{ "paths": [<abs .fs/.fsi>…], "defines": [<sym>…], "langversion": <token|null>,
/// "refs": [<dll>…], "exclusiveRefs": <bool> }`, Compile order — type-checked as
/// ONE project against the SDK references plus `refs` (or `refs` alone, when
/// `exclusiveRefs`), and
/// one compact `{ "Files": [ { Path, Diagnostics, Uses } … ], "Diagnostics":
/// […] }` line back ([`projectCheckRecords`]), `Uses` holding every symbol
/// use with its symbol's documentation (see [`projectXmlDocUse`]). Tolerant: a
/// type error is a diagnostic, never an abort, so a single isolated corpus
/// file is a valid one-path request. A request-level failure is
/// `{ "BatchError": <msg> }`.
let private xmlDocBatchCore () =
    let checker = projectChecker ()
    let compact = buildOptionsCompact ()
    let respond (line: string) : string =
        try
            let request = projectRequest line
            let paths = request.Paths |> Array.map Path.GetFullPath
            let defineArgs = request.Defines |> Array.map (fun d -> "--define:" + d)
            let payload =
                xmlDocProjectFiles
                    checker
                    paths
                    (requestRefArgs request.Refs)
                    request.ExclusiveRefs
                    defineArgs
                    (pinnedLangVersionArgs request.LangVersion)
                    request.AssemblyName
                    request.InputsMayChange
            JsonSerializer.Serialize(payload, compact)
        with ex ->
            JsonSerializer.Serialize({| BatchError = ex.Message |}, compact)
    answerEachLine respond

/// [`xmlDocBatchCore`] on a large-stack thread, as the other resident oracles.
let private xmlDocBatch () =
    let mutable captured: exn option = None
    let worker =
        System.Threading.Thread(
            (fun () ->
                try xmlDocBatchCore ()
                with ex -> captured <- Some ex),
            512 * 1024 * 1024)
    worker.Start()
    worker.Join()
    match captured with
    | Some ex -> raise ex
    | None -> ()

let private usage () =
    eprintfn "usage: fcs-dump <command> [<source-path>]"
    eprintfn "  ast                      dump ParsedInput as JSON"
    eprintfn "  ast-batch                read paths from stdin, emit ParsedInput JSONL"
    eprintfn "  parser-tables            dump the LALR tables of FCS's own parser (FsYacc, pars.fsy)"
    eprintfn "  parse-bench [N]          read paths from stdin, parse-only throughput bench (N iters, cache off)"
    eprintfn "  parse-bench-cached [N]   as parse-bench but with the parse cache sized to the whole input"
    eprintfn "  tokens-raw [--compact]      dump pre-LexFilter token stream"
    eprintfn "  tokens-filtered [--compact] dump post-LexFilter token stream"
    eprintfn "  tokens-filtered-batch    read paths from stdin, emit JSONL"
    eprintfn "  tokens-lexfilter-internal-batch  as tokens-filtered-batch, with the"
    eprintfn "                           tokens the public tokenizer drops (block ends);"
    eprintfn "                           a line may be <path><TAB><langversion>"
    eprintfn "                           (<path><TAB><langversion><TAB>terminals: each token"
    eprintfn "                           by its terminal name and tag, COMING_SOON copies kept)"
    eprintfn "  tokens-raw-batch         read paths from stdin, emit JSONL"
    eprintfn "  entities <dll-path>      dump entity skeletons of a managed DLL"
    eprintfn "  uses <source-path>       dump symbol uses (name-resolution oracle)"
    eprintfn "  attrs <source-path>      dump each attribute's resolved type (attribute-resolution oracle)"
    eprintfn "  tooltips <source-path>   dump FCS's tooltip at every value/member use (hover-signature oracle)"
    eprintfn "  attrs-batch              read paths from stdin; one tolerant attrs JSON line per file"
    eprintfn "  uses-project             read Compile-ordered paths from stdin; dump per-file uses"
    eprintfn "  uses-census-batch        read paths from stdin; emit per-file classified uses (Phase-3 census)"
    eprintfn "  uses-census-project      read Compile-ordered paths from stdin; classified uses, cross-file resolved"
    eprintfn "  types <source-path>      dump per-expression inferred types (Phase-3 type oracle)"
    eprintfn "  types-census-batch       read paths from stdin; emit per-file classified expr types (Phase-3 census)"
    eprintfn "  binder-types <source-path>  dump per-binder inferred types (Phase-3 binder-type oracle)"
    eprintfn "  overloads <source-path>  dump the chosen overload at each call node (overload-resolution oracle)"
    eprintfn "  file-batch               resident single-file oracle: one JSON request/line {kind,path,refs,langversion?}, one compact JSON response/line"
    eprintfn "  uses-project-batch       resident project oracle: one JSON request/line {paths,refs,defines,langversion,assemblyName,inputsMayChange,symbolNumbers}, one compact {Files,Diagnostics} response/line, from the whole-project check; symbolNumbers adds each record's SymbolNumbers"
    eprintfn "  symbol-numbers-check     read paths from stdin, check them as one project, and print each use's SymbolNumbers beside a comparison of every pair"
    eprintfn "  uses-project-graph-batch resident project-graph oracle: one JSON request/line, {op:check,projects,check} (project refs as FSharpReference), {op:compile,project,outDir} or {op:referenced,projects,check,target}"
    eprintfn "  script-options-batch     test oracle: per path on stdin, the shared and the own-directory script resolution {ResolvedAs,Shared,Direct}"
    eprintfn "  xmldoc-batch             resident source-XML-doc oracle: one JSON request/line {paths,defines,langversion,inputsMayChange}, one compact {Files,Diagnostics} response/line, from the whole-project check"
    2

/// Refuse to run as a self-contained publish. Every script-mode check
/// (`GetProjectOptionsFromScript … useSdkRefs = true`) takes its framework
/// references from the runtime this process is running on. Framework-dependent,
/// that is the SDK's reference pack, the set the differentials are written
/// against. Self-contained, it is this tool's own publish directory: the
/// runtime's implementation assemblies (`System.Private.CoreLib`, …) plus
/// `FSharp.Compiler.Service`, `fcs-dump` itself and their dependencies, so a
/// corpus file that names `FSharp.Compiler.Syntax` resolves against the real
/// compiler. The answers stay plausible and silently differ (a ~4% swing in the
/// resolution corpus sweep), so the only safe response is to stop.
let private refuseSelfContained () =
    let normalise (dir: string) =
        Path.GetFullPath(dir).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
    let coreLib = typeof<obj>.Assembly.Location
    let selfContained =
        String.IsNullOrEmpty coreLib
        || (match Option.ofObj (Path.GetDirectoryName coreLib) with
            | Some dir -> normalise dir = normalise AppContext.BaseDirectory
            | None -> true)
    if selfContained then
        eprintfn
            "fcs-dump: refusing to run self-contained (runtime at %s). FCS's script \
             reference resolution would read this tool's own directory instead of the \
             SDK reference pack. Publish with --self-contained false, or run the \
             framework-dependent build (`dotnet fcs-dump.dll`)."
            (if String.IsNullOrEmpty coreLib then "<single-file bundle>" else coreLib)
        exit 2

/// `parser-tables`: the LALR tables of FCS's own parser (FsYacc's output for
/// pars.fsy, the internal module `FSharp.Compiler.Parser`), as plain text for
/// `borzoi-cst`'s checked-in copy (`crates/cst/src/parser/fsyacc/tables.rs`)
/// to be compared against. Reflection, because the module is internal: each
/// lookup fails loudly, naming what moved. One line per item:
/// `version <FCS assembly informational version>`, `scalar <name> <value>`,
/// `array <name> <values…>`, `names terminals|nonterminals <names…>`.
let private dumpParserTables () =
    let asm = typeof<FSharpChecker>.Assembly
    let flags = BindingFlags.Static ||| BindingFlags.Public ||| BindingFlags.NonPublic
    let parser =
        match asm.GetType("FSharp.Compiler.Parser") with
        | null -> failwith "fcs-dump parser-tables: FSharp.Compiler.Parser not found"
        | t -> t
    let tables =
        match parser.GetProperty("tables", flags) with
        | null ->
            failwithf
                "fcs-dump parser-tables: FSharp.Compiler.Parser.tables not found; it has %s"
                (parser.GetProperties(flags) |> Array.map (fun p -> p.Name) |> String.concat ", ")
        | p ->
            match p.GetValue(null) with
            | null -> failwith "fcs-dump parser-tables: FSharp.Compiler.Parser.tables is null"
            | v -> v
    let tablesType = tables.GetType()
    let field (name: string) : obj =
        match tablesType.GetProperty(name, BindingFlags.Instance ||| BindingFlags.Public ||| BindingFlags.NonPublic) with
        | null ->
            failwithf
                "fcs-dump parser-tables: %s has no field %s; it has %s"
                tablesType.FullName
                name
                (tablesType.GetProperties(BindingFlags.Instance ||| BindingFlags.Public ||| BindingFlags.NonPublic)
                 |> Array.map (fun p -> p.Name)
                 |> String.concat ", ")
        | p ->
            match p.GetValue(tables) with
            | null -> failwithf "fcs-dump parser-tables: %s is null" name
            | v -> v
    let ushorts (name: string) : uint16[] =
        match field name with
        | :? (uint16[]) as a -> a
        | v -> failwithf "fcs-dump parser-tables: %s is a %s, not a uint16[]" name (v.GetType().FullName)
    let int' (name: string) : int =
        match field name with
        | :? int as i -> i
        | v -> failwithf "fcs-dump parser-tables: %s is a %s, not an int" name (v.GetType().FullName)
    let method' (name: string) =
        match parser.GetMethod(name, flags) with
        | null -> failwithf "fcs-dump parser-tables: FSharp.Compiler.Parser.%s not found" name
        | m -> m
    // The nonterminals by index: FsYacc's `nonTerminalId` union lists them in
    // index order, which is checked below against
    // `productionToNonTerminalTable`.
    let unionNames (m: MethodInfo) =
        FSharpType.GetUnionCases(m.ReturnType, true) |> Array.map (fun c -> c.Name)
    let tagOf (v: obj | null) =
        match v with
        | null -> failwith "fcs-dump parser-tables: a token or nonterminal id is null"
        | v ->
            let case, _ = FSharpValue.GetUnionFields(v, v.GetType(), true)
            case.Tag
    let tokenTagToTokenId = method' "tokenTagToTokenId"
    let prodIdxToNonTerminal = method' "prodIdxToNonTerminal"
    let numTerminals = int' "numTerminals"
    // A terminal's name by its tag, as FsYacc's own `tokenTagToTokenId` gives
    // it; nothing here checks it against the tables. FsYacc numbers the
    // grammar's tokens first, then `error`, then one tag no token has, then
    // end of input; the tag the lookup throws on is written `<none>`.
    let terminals =
        [| for tag in 0 .. numTerminals - 1 ->
               try
                   let id = tokenTagToTokenId.Invoke(null, [| box tag |])
                   match id with
                   | null -> failwithf "fcs-dump parser-tables: tokenTagToTokenId %d is null" tag
                   | id -> (fst (FSharpValue.GetUnionFields(id, id.GetType(), true))).Name
               with :? TargetInvocationException ->
                   "<none>" |]
    let nonterminals = unionNames prodIdxToNonTerminal
    let productionToNonTerminal = ushorts "productionToNonTerminalTable"
    productionToNonTerminal
    |> Array.iteri (fun prod nt ->
        let tag = tagOf (prodIdxToNonTerminal.Invoke(null, [| box prod |]))
        if tag <> int nt then
            failwithf "fcs-dump parser-tables: production %d reduces to %d, but prodIdxToNonTerminal says case %d" prod nt tag)
    // The start state of `implementationFile`. FsYacc's item lists hold
    // productions without their positions, so two states hold only the start
    // production `_startimplementationFile: implementationFile`: the start
    // state, before `implementationFile`, and the one after it. Only the
    // first has a goto on `implementationFile` (prim-parsing.fs's
    // `AssocTable.Read`, row the nonterminal, key the state).
    let nonterminalIndex name =
        match Array.IndexOf(nonterminals, name) with
        | -1 -> failwithf "fcs-dump parser-tables: no %s" name
        | i -> i
    let startProduction =
        let nt = nonterminalIndex "NONTERM__startimplementationFile"
        match productionToNonTerminal |> Array.indexed |> Array.filter (fun (_, n) -> int n = nt) with
        | [| prod, _ |] -> prod
        | prods -> failwithf "fcs-dump parser-tables: %d productions for _startimplementationFile" prods.Length
    let stateElements = ushorts "stateToProdIdxsTableElements"
    let stateOffsets = ushorts "stateToProdIdxsTableRowOffsets"
    let itemsOf state =
        let offset = int stateOffsets.[state]
        let count = int stateElements.[offset]
        stateElements.[offset + 1 .. offset + count] |> Array.map int
    let gotos = ushorts "gotos"
    let gotoOffsets = ushorts "sparseGotoTableRowOffsets"
    let hasGoto nt state =
        let head = int gotoOffsets.[nt]
        let count = int gotos.[head * 2]
        [| head + 1 .. head + count |] |> Array.exists (fun e -> int gotos.[e * 2] = state)
    let startState =
        let implementationFile = nonterminalIndex "NONTERM_implementationFile"
        match
            [| 0 .. stateOffsets.Length - 1 |]
            |> Array.filter (fun s -> itemsOf s = [| startProduction |] && hasGoto implementationFile s)
        with
        | [| s |] -> s
        | states -> failwithf "fcs-dump parser-tables: %d start states for implementationFile" states.Length
    let version =
        match asm.GetCustomAttribute<AssemblyInformationalVersionAttribute>() with
        | null -> failwith "fcs-dump parser-tables: FCS has no informational version"
        | a -> a.InformationalVersion
    let out = Console.Out
    out.WriteLine("version " + version)
    out.WriteLine(sprintf "scalar numTerminals %d" numTerminals)
    out.WriteLine(sprintf "scalar endOfInputTag %d" (int' "endOfInputTag"))
    out.WriteLine(sprintf "scalar tagOfErrorTerminal %d" (int' "tagOfErrorTerminal"))
    out.WriteLine(sprintf "scalar implementationFileStartState %d" startState)
    for name in
        [ "actionTableElements"
          "actionTableRowOffsets"
          "gotos"
          "sparseGotoTableRowOffsets"
          "immediateActions"
          "reductionSymbolCounts"
          "productionToNonTerminalTable"
          "stateToProdIdxsTableElements"
          "stateToProdIdxsTableRowOffsets" ] do
        out.WriteLine("array " + name + " " + (ushorts name |> Array.map string |> String.concat " "))
    out.WriteLine("names terminals " + String.concat " " terminals)
    out.WriteLine("names nonterminals " + String.concat " " nonterminals)

/// The `fsc-options` mode: what the compiler's option parser makes of each
/// argument list in the JSON file at `path` (an array of arrays of strings).
/// The compiler service parses them with fsc's own options, less those that
/// print something and exit.
let private dumpFscOptions (path: string) =
    let checker = liveChecker (FSharpChecker.Create())
    use document = JsonDocument.Parse(readRegularText path)

    let answers =
        strictArray "the file" document.RootElement
        |> List.map (fun arguments ->
            let arguments =
                strictArray "an argument list" arguments
                |> List.map (fun argument ->
                    match argument.GetString() with
                    | null -> failwith "an argument is null"
                    | argument -> argument)

            let options, diagnostics = checker.GetParsingOptionsFromCommandLineArgs arguments

            {| Defines = options.ConditionalDefines
               LangVersion = options.LangVersionText
               SourceFiles = options.SourceFiles
               Errors =
                diagnostics
                |> List.filter (fun d -> d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error)
                |> List.map (fun d -> d.ErrorNumber) |})

    printfn "%s" (JsonSerializer.Serialize answers)

/// Run the mode `argv` names.
let private run (argv: string[]) : int =
    match argv with
    | [| "ast"; sourcePath |] ->
        dumpAst (Path.GetFullPath sourcePath) []
        0
    // `ast <file> SYM…` — define each trailing SYM for conditional
    // compilation, so `#if SYM` selects the *then* branch.
    | _ when argv.Length > 2 && argv.[0] = "ast" ->
        let defines = argv.[2..] |> Array.toList
        dumpAst (Path.GetFullPath argv.[1]) defines
        0
    | [| "fsc-options"; path |] ->
        dumpFscOptions (Path.GetFullPath path)
        0
    | [| "ast-batch" |] ->
        dumpAstBatch ()
        0
    | [| "parser-tables" |] ->
        dumpParserTables ()
        0
    | [| "parse-bench" |] ->
        parseBench false 1
        0
    | [| "parse-bench"; iterations |] ->
        parseBench false (int iterations)
        0
    | [| "parse-bench-cached" |] ->
        parseBench true 1
        0
    | [| "parse-bench-cached"; iterations |] ->
        parseBench true (int iterations)
        0
    | [| "tokens-raw"; sourcePath |] ->
        dumpTokens (Path.GetFullPath sourcePath) false false
        0
    | [| "tokens-raw"; sourcePath; "--compact" |] ->
        dumpTokens (Path.GetFullPath sourcePath) false true
        0
    | [| "tokens-filtered"; sourcePath |] ->
        dumpTokens (Path.GetFullPath sourcePath) true false
        0
    | [| "tokens-filtered"; sourcePath; "--compact" |] ->
        dumpTokens (Path.GetFullPath sourcePath) true true
        0
    | [| "tokens-filtered-batch" |] ->
        dumpTokensBatch true
        0
    | [| "tokens-raw-batch" |] ->
        dumpTokensBatch false
        0
    | [| "tokens-lexfilter-internal-batch" |] ->
        dumpTokensInternalBatch ()
        0
    | [| "entities"; dllPath |] ->
        dumpEntities (Path.GetFullPath dllPath)
        0
    | [| "uses"; sourcePath |] ->
        dumpUses (Path.GetFullPath sourcePath)
        0
    | [| "attrs"; sourcePath |] ->
        dumpAttrs (Path.GetFullPath sourcePath)
        0
    | [| "tooltips"; sourcePath |] ->
        dumpTooltips (Path.GetFullPath sourcePath)
        0
    | [| "attrs-batch" |] ->
        dumpAttrsBatch ()
        0
    | [| "uses-project" |] ->
        dumpUsesProject ()
        0
    | [| "symbol-numbers-check" |] ->
        dumpSymbolNumbersCheck ()
        0
    | [| "uses-project-batch" |] ->
        usesProjectBatch ()
        0
    | [| "name-tables-batch" |] ->
        onLargeStack nameTablesBatchCore
        0
    | [| "uses-project-graph-batch" |] ->
        usesProjectGraphBatch ()
        0
    | [| "script-options-batch" |] ->
        scriptOptionsBatch ()
        0
    | [| "uses-census-batch" |] ->
        dumpUsesCensusBatch ()
        0
    | [| "uses-census-project" |] ->
        dumpUsesCensusProject ()
        0
    | [| "types"; sourcePath |] ->
        dumpTypes (Path.GetFullPath sourcePath)
        0
    | [| "types-census-batch" |] ->
        dumpTypesCensusBatch ()
        0
    | [| "binder-types"; sourcePath |] ->
        dumpBinderTypes (Path.GetFullPath sourcePath)
        0
    | [| "overloads"; sourcePath |] ->
        dumpOverloads (Path.GetFullPath sourcePath)
        0
    | [| "file-batch" |] ->
        fileBatch ()
        0
    | [| "xmldoc-batch" |] ->
        xmlDocBatch ()
        0
    | _ -> usage ()

[<EntryPoint>]
let main argv =
    refuseSelfContained ()
    // An answer holds FCS's messages, which FCS writes in the UI culture's
    // language, and a differential that reads one reads English.
    let english = System.Globalization.CultureInfo.InvariantCulture
    System.Globalization.CultureInfo.DefaultThreadCurrentUICulture <- english
    System.Globalization.CultureInfo.CurrentUICulture <- english
    FSharp.Compiler.IO.FileSystemAutoOpens.FileSystem <- RegularFilesOnly()
    // A batch mode answers each request through `writeAnswer`; every other
    // mode gives one answer, held back by `answerOnce`.
    if argv.Length > 0 && argv.[0].EndsWith "-batch" then run argv
    else answerOnce (fun () -> run argv)
