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

/// A request's optional `langversion` string field, `None` when absent or not a
/// string.
let private requestLangVersion (root: JsonElement) : string option =
    match root.TryGetProperty("langversion") with
    | true, v when v.ValueKind = JsonValueKind.String -> Option.ofObj (v.GetString())
    | _ -> None

/// Apply the [`langVersionEnv`] pin to a parsing-options record's
/// `LangVersionText`, leaving it untouched when unset.
let private withLangVersion (opts: FSharpParsingOptions) : FSharpParsingOptions =
    match langVersionEnv () with
    | None -> opts
    | Some v -> { opts with LangVersionText = v }

let private dumpAst (absolute: string) (defines: string list) =
    let text = File.ReadAllText(absolute)
    let sourceText = SourceText.ofString text
    let checker = FSharpChecker.Create()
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
    let checker = FSharpChecker.Create()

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
                    let text = File.ReadAllText(absolute)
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
            Console.Out.WriteLine(json)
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


/// The case name of `kind`, which is its `ToString()`. An F# union's default
/// `ToString()` is `sprintf "%+A"`, about a millisecond of reflection a call,
/// and a token dump names every token, so each kind is printed once.
let private tokenKindName: FSharpTokenKind -> string =
    let names = System.Collections.Concurrent.ConcurrentDictionary<FSharpTokenKind, string>()
    fun kind -> names.GetOrAdd(kind, (fun (k: FSharpTokenKind) -> k.ToString()))

/// The parser-facing token stream *before* the public tokenizer drops what it
/// has no `FSharpTokenKind` for.
///
/// `FSharpLexer.Tokenize` with `UseLexFilter` runs FCS's `LexFilter`, then
/// discards every token whose kind is `FSharpTokenKind.None`. That discards the
/// offside rule's block ends: the outer `LexFilter` wrapper replaces each
/// `OBLOCKEND` (and each `)` / `}`) with six `*_COMING_SOON` tokens and an
/// `*_IS_HERE` token, none of which has a kind. So the public stream cannot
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

/// Lex `text` through FCS's internal lexer and LexFilter at `langVersionText`
/// (a `<LangVersion>` token such as `latestmajor` or `4.6`), which decides every
/// `SupportsFeature` gate the lexer and lex-filter consult.
let private lexInternal (langVersionText: string) (text: string) =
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
                        let kind = (tokenCtor.Invoke([| tok; r |]) :?> FSharpToken).Kind
                        let name =
                            if kind = FSharpTokenKind.None then caseName tok
                            else tokenKindName kind
                        if not (name.EndsWith("_COMING_SOON", StringComparison.Ordinal)) then
                            tokens.Add(
                                {| Kind = name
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
            | "conditionalDefines" -> box ([]: string list)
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

/// Batch form of [`lexInternal`]: one JSONL record per request line,
/// `{ Path, WithLexFilter, Tokens }`, or `Error` in place of `Tokens`.
let private dumpTokensInternalBatch () =
    let options = buildOptionsCompact ()
    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let request = (Option.ofObj line |> Option.defaultValue "").Trim()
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
                    box {| Path = path
                           WithLexFilter = true
                           Tokens = (lexInternal langVersionText (File.ReadAllText absolute)).ToArray() |}
                with ex ->
                    box {| Path = path
                           WithLexFilter = true
                           Error = ex.ToString() |}
            Console.Out.WriteLine(JsonSerializer.Serialize(payload, options))
        line <- Console.In.ReadLine()

// ============================================================================
// Type rendering (the inference oracle's canonical types)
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
            "fcs-dump-legacy: anonymous record %s compiles nested in %A"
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
/// `headName` spells a named type's head (see `renderType`).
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
                failwithf "fcs-dump-legacy: typar `%s` not found in any enclosing scope" tp.Name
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
            failwithf "fcs-dump-legacy: tuple arity %d (> 7 nests via TRest; not ported)" args.Count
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
                failwithf "fcs-dump-legacy: array type with %d generic args" t.GenericArguments.Count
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
        failwithf "fcs-dump-legacy: unrecognised FSharpType: %s" (t.Format(FSharpDisplayContext.Empty))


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


// ============================================================================
// Fixture references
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


/// `-r:` reference arguments from one request's `refs` list. A resident child
/// is spawned once and serves callers whose fixture refs differ, so the refs
/// ride in each *request*.
let private extraRefArgsOf (refs: string list) : string[] =
    refs
    |> List.filter (fun p -> p.Trim() <> "")
    |> List.map (refArg "refs")
    |> List.toArray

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
        // dispatching, so every branch below sees the stripped type rather than
        // only the fallthrough.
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
            // `T&`, recursing for the same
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


// ============================================================================
// Expression- and binder-type dumps (sema type-inference oracle)
// ============================================================================

/// Whether a member is overloaded: its declaring entity holds more than one
/// member of the same logical name. Computed structurally, so it reflects the
/// *symbol*, not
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
/// to assign it a type.
///
/// The tree is FCS's *reduced* typed tree (pattern matches lowered to decision
/// trees, pipelines/CEs/optional-args desugared), so the population is the
/// elaborated-node set, not the source-syntax set.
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
/// (exception-prone) `TypeCanon` field is computed: the `types` kind needs it
/// for the inference differential.
///
/// Two filters keep the population hover-faithful rather than tree-faithful:
///   * Compiler-synthesised nodes (range in another file, or zero-width) are
///     dropped — they are not hover targets.
///   * Nodes sharing an *identical* source range are de-duplicated, keeping the
///     first seen. The walk is pre-order, so that is the outermost node — the
///     one a hover at that span resolves to. This collapses the elaboration
///     fan-out of `inline` operators (e.g. `a + b` reifies `op_Addition` as a
///     stack of same-range lambdas/applications) down to the single source
///     expression, so the dump holds source spans, not IL-shaped artifacts.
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
/// the SDK's references: the one place this oracle asks FCS to resolve a
/// script, and so to pick the .NET SDK its directory selects;
/// `fcs_dump_script_resolution_site` in `borzoi-sema`'s tests holds the source
/// to that. Refused, with an exception that `file-batch` reports as a
/// `BatchError` line, where FCS's fallback SDK may not be the one the script's
/// directory selects ([`sdkRefusal`]).
let private scriptOptions (checker: FSharpChecker) (path: string) (sourceText: ISourceText) =
    let opts, diags =
        checker.GetProjectOptionsFromScript(
            path, sourceText, assumeDotNetFramework = false, useSdkRefs = true)
        |> Async.RunSynchronously
    match sdkRefusal path diags with
    | Some why -> failwith why
    | None -> opts, diags

/// Resident, multi-projection single-file oracle: the checks the `cst` and
/// `sema` harnesses pin below the current oracle's support floor. Driven as a
/// [`BatchChild`]-style resident child, its .NET + FCS cold start is paid once
/// per pool slot for the whole test binary rather than once per snippet.
///
/// Protocol: one JSON request per stdin line,
/// `{ "kind": <projection>, "path": <abs .fs>, "refs": [<dll>…], "langversion": <token>? }`
/// (`langversion` optional: the `<LangVersion>` to check at), and exactly
/// one compact JSON response line (the transport is line-delimited). The kinds
/// are `types`, `binder-types`, `parse-errors` and `check-diagnostics`.
///
/// A per-request failure is reported as `{ "BatchError": <msg> }` rather than
/// thrown: throwing would kill the resident child mid-batch, so one bad snippet
/// would respawn-storm and eventually panic every *later* request too. The Rust
/// driver turns the sentinel back into a loud panic, so a genuinely broken case
/// still fails its own test, alone.
let private fileBatchCore () =
    // `keepAssemblyContents` so the `types` / `binder-types` projections can
    // read the elaborated implementation file. One checker, reused for every
    // request, is what makes the referenced-assembly reads warm.
    let checker = FSharpChecker.Create(keepAssemblyContents = true)
    let compact = buildOptionsCompact ()

    // A required JSON string field, coerced to non-null: a missing or `null`
    // field is a malformed request, reported (via the enclosing `try`) as a
    // `BatchError` rather than silently defaulting.
    let reqString (root: JsonElement) (name: string) : string =
        match root.GetProperty(name).GetString() with
        | null -> failwithf "request field %s is null" name
        | s -> s

    let respond (line: string) : string =
        try
            use doc = JsonDocument.Parse(line: string)
            let root = doc.RootElement
            let kind = reqString root "kind"
            let refs =
                match root.TryGetProperty("refs") with
                | true, arr when arr.ValueKind = JsonValueKind.Array ->
                    arr.EnumerateArray()
                    |> Seq.choose (fun e -> Option.ofObj (e.GetString()))
                    |> Seq.toList
                | _ -> []
            let path = reqString root "path"
            let absolute = Path.GetFullPath path
            let refArgs = extraRefArgsOf refs

            let text = File.ReadAllText absolute
            let sourceText = SourceText.ofString text

            // Script-mode options (SDK refs, no .fsproj) plus this request's
            // fixture refs, fail hard on a
            // *reference-resolution* error, then parse-and-check.
            let opts0, scriptDiags = scriptOptions checker absolute sourceText
            let langVersionArgs = pinnedLangVersionArgs (requestLangVersion root)
            let scriptSwitches =
                if Array.isEmpty langVersionArgs then opts0.OtherOptions
                else
                    opts0.OtherOptions
                    |> Array.filter (fun o ->
                        not (o.StartsWith("--langversion:") || o.StartsWith("/langversion:")))
            let opts =
                { opts0 with
                    OtherOptions = Array.concat [ scriptSwitches; refArgs; langVersionArgs ] }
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
            | other ->
                failwithf "unknown kind %s" other
        with ex ->
            JsonSerializer.Serialize({| BatchError = ex.Message |}, compact)

    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let trimmed = (Option.ofObj line |> Option.defaultValue "").Trim()
        if trimmed <> "" then
            Console.Out.WriteLine(respond trimmed)
            Console.Out.Flush()
        line <- Console.In.ReadLine()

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


let private usage () =
    eprintfn "usage: fcs-dump-legacy <command> [<source-path>]"
    eprintfn "  ast <source-path>        dump ParsedInput as JSON"
    eprintfn "  ast-batch                read paths from stdin, emit ParsedInput JSONL"
    eprintfn "  tokens-lexfilter-internal-batch  read paths from stdin, emit the post-LexFilter"
    eprintfn "                           token stream JSONL, with the tokens the public"
    eprintfn "                           tokenizer drops (block ends); a line may be"
    eprintfn "                           <path><TAB><langversion>"
    eprintfn "  file-batch               resident single-file oracle: one JSON request/line {kind,path,refs,langversion?}, one compact JSON response/line"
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

[<EntryPoint>]
let main argv =
    refuseSelfContained ()
    match argv with
    | [| "ast"; sourcePath |] ->
        dumpAst (Path.GetFullPath sourcePath) []
        0
    | [| "ast-batch" |] ->
        dumpAstBatch ()
        0
    | [| "tokens-lexfilter-internal-batch" |] ->
        dumpTokensInternalBatch ()
        0
    | [| "file-batch" |] ->
        fileBatch ()
        0
    | _ -> usage ()
