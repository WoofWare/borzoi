namespace CSharpSidecar;

using System.Collections.Immutable;
using System.Reflection;
using System.Security.Cryptography;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Diagnostics;
using Microsoft.CodeAnalysis.Emit;

/// <summary>
/// Compiles a C# project from the compiler's own arguments, as MSBuild hands
/// them to <c>csc</c> (its <c>CscCommandLineArgs</c>), with Roslyn's own
/// command-line parser and <see cref="CSharpCompilation"/>: no MSBuild is
/// loaded, so nothing is evaluated here, and no property of this process
/// reaches the project. The source generators the arguments name
/// (<c>/analyzer:</c>) are run, with the options of the arguments'
/// <c>/analyzerconfig:</c> files, as <c>csc</c> runs them. References named
/// in <c>substitutions</c> are read from the file given there instead: a
/// referenced project that isn't built is named by its output path, which
/// the caller replaces with a metadata DLL of its own.
/// </summary>
internal static class ArgumentsService
{
    /// <summary>The outcome of one <see cref="Compile"/>.</summary>
    internal abstract record Outcome
    {
        /// <summary>A metadata-only DLL, under its content key.</summary>
        internal sealed record Built(
            string MetadataDllPath, byte[] ContentHash, bool FromCache,
            string[] Defines, string[] Generators, CompilerDiagnosticDto[] Diagnostics) : Outcome;

        /// <summary>The arguments don't parse, or name a file that isn't
        /// there (a source, a reference not substituted, an analyzer or an
        /// analyzer config), or a generator fails.</summary>
        internal sealed record Declined(string Why) : Outcome;

        /// <summary>The compilation has errors: the real build fails too, or
        /// differs, so no DLL is offered.</summary>
        internal sealed record Failed(CompilerDiagnosticDto[] Diagnostics) : Outcome;

        internal sealed record CacheUnwritable(string Path, string Detail) : Outcome;
    }

    public static Outcome Compile(
        IReadOnlyList<string> arguments,
        string directory,
        IReadOnlyDictionary<string, string> substitutions,
        string cacheRoot)
    {
        var parsed = CSharpCommandLineParser.Default.Parse(arguments, directory, sdkDirectory: null);
        if (parsed.Errors.Length > 0)
            return new Outcome.Declined("the arguments don't parse: " + parsed.Errors[0]);

        var references = new List<(string Path, MetadataReferenceProperties Properties)>();
        foreach (var r in parsed.MetadataReferences)
        {
            var path = substitutions.TryGetValue(r.Reference, out var ours) ? ours : r.Reference;
            if (!File.Exists(path))
                return new Outcome.Declined($"a reference isn't there: {r.Reference}");
            references.Add((path, r.Properties));
        }
        foreach (var s in parsed.SourceFiles)
            if (!File.Exists(s.Path)) return new Outcome.Declined($"a source isn't there: {s.Path}");
        var analyzerPaths = parsed.AnalyzerReferences.Select(a => Path.GetFullPath(a.FilePath, directory)).ToArray();
        foreach (var a in analyzerPaths)
            if (!File.Exists(a)) return new Outcome.Declined($"an analyzer isn't there: {a}");
        foreach (var c in parsed.AnalyzerConfigPaths)
            if (!File.Exists(c)) return new Outcome.Declined($"an analyzer config isn't there: {c}");

        // The key: every input's bytes, and the arguments themselves.
        byte[] key;
        try
        {
            key = Key(arguments, parsed.SourceFiles.Select(s => s.Path), references.Select(r => r.Path),
                analyzerPaths, parsed.AnalyzerConfigPaths);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return new Outcome.CacheUnwritable(cacheRoot, ex.Message);
        }
        var parseOptions = (CSharpParseOptions)parsed.ParseOptions;
        var defines = parseOptions.PreprocessorSymbolNames.OrderBy(d => d, StringComparer.Ordinal).ToArray();
        var keyHex = Cache.ToHexLower(key);
        var finalPath = Path.Combine(cacheRoot, keyHex[..2], $"{keyHex}.dll");

        var loader = new AnalyzerLoader();
        var generators = analyzerPaths
            .Select(a => new AnalyzerFileReference(a, loader))
            .SelectMany(a => a.GetGenerators(LanguageNames.CSharp))
            .ToImmutableArray();
        var generatorNames = generators
            .Select(g => g.GetGeneratorType().FullName ?? "?")
            .OrderBy(n => n, StringComparer.Ordinal)
            .ToArray();
        if (File.Exists(finalPath))
            return new Outcome.Built(finalPath, key, FromCache: true, defines, generatorNames, Array.Empty<CompilerDiagnosticDto>());

        var trees = parsed.SourceFiles
            .Select(f => CSharpSyntaxTree.ParseText(
                Microsoft.CodeAnalysis.Text.SourceText.From(File.ReadAllText(f.Path)), parseOptions, f.Path))
            .ToList();
        var configSet = AnalyzerConfigSet.Create(parsed.AnalyzerConfigPaths
            .Select(p => AnalyzerConfig.Parse(File.ReadAllText(p), p))
            .ToImmutableArray());
        var options = new ConfigOptionsProvider(configSet);
        var compilation = CSharpCompilation.Create(
            parsed.CompilationName,
            trees,
            references.Select(r => (MetadataReference)MetadataReference.CreateFromFile(r.Path, r.Properties)),
            parsed.CompilationOptions);
        GeneratorDriver driver = CSharpGeneratorDriver.Create(
            generators,
            additionalTexts: parsed.AdditionalFiles.Select(f => (AdditionalText)new FileText(f.Path)).ToImmutableArray(),
            parseOptions: parseOptions,
            optionsProvider: options);
        driver = driver.RunGeneratorsAndUpdateCompilation(compilation, out var updated, out var generatorDiagnostics);
        var failedGenerator = driver.GetRunResult().Results.FirstOrDefault(r => r.Exception is not null);
        if (failedGenerator.Exception is { } exception)
            return new Outcome.Declined($"a generator failed: {failedGenerator.Generator.GetGeneratorType().FullName}: {exception.Message}");

        var errors = updated.GetDiagnostics()
            .Concat(generatorDiagnostics)
            .Where(d => d.Severity == DiagnosticSeverity.Error)
            .Select(CompilerDiagnosticDto.FromRoslyn)
            .ToArray();
        if (errors.Length > 0)
            return new Outcome.Failed(errors);

        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(finalPath)!);
            var temporary = finalPath + "." + Guid.NewGuid().ToString("N") + ".tmp";
            using (var stream = File.Create(temporary))
            {
                var result = updated.Emit(stream, options: new EmitOptions(metadataOnly: true, includePrivateMembers: true));
                if (!result.Success)
                    return new Outcome.Failed(result.Diagnostics
                        .Where(d => d.Severity == DiagnosticSeverity.Error)
                        .Select(CompilerDiagnosticDto.FromRoslyn)
                        .ToArray());
            }
            File.Move(temporary, finalPath, overwrite: true);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return new Outcome.CacheUnwritable(cacheRoot, ex.Message);
        }
        return new Outcome.Built(finalPath, key, FromCache: false, defines, generatorNames, Array.Empty<CompilerDiagnosticDto>());
    }

    private static byte[] Key(
        IReadOnlyList<string> arguments,
        IEnumerable<string> sources,
        IEnumerable<string> references,
        IEnumerable<string> analyzers,
        IEnumerable<string> analyzerConfigs)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        void Add(string kind, string text)
        {
            var bytes = System.Text.Encoding.UTF8.GetBytes($"{kind}\0{text}\0");
            hash.AppendData(BitConverter.GetBytes(bytes.Length));
            hash.AppendData(bytes);
        }
        void AddFile(string kind, string path)
        {
            Add(kind, path);
            var bytes = File.ReadAllBytes(path);
            hash.AppendData(BitConverter.GetBytes(bytes.Length));
            hash.AppendData(bytes);
        }
        Add("version", "compileArguments 1");
        Add("roslyn", typeof(CSharpCompilation).Assembly.GetName().Version?.ToString() ?? "?");
        foreach (var a in arguments) Add("argument", a);
        foreach (var s in sources) AddFile("source", s);
        foreach (var r in references) AddFile("reference", r);
        foreach (var a in analyzers) AddFile("analyzer", a);
        foreach (var c in analyzerConfigs) AddFile("analyzerconfig", c);
        return hash.GetHashAndReset();
    }

    /// <summary>Loads each analyzer from its path, as <c>csc</c> does.</summary>
    private sealed class AnalyzerLoader : IAnalyzerAssemblyLoader
    {
        public void AddDependencyLocation(string fullPath) { }
        public Assembly LoadFromPath(string fullPath) => Assembly.LoadFrom(fullPath);
    }

    /// <summary>An additional file, read from disk.</summary>
    private sealed class FileText(string path) : AdditionalText
    {
        public override string Path { get; } = path;
        public override Microsoft.CodeAnalysis.Text.SourceText GetText(CancellationToken cancellationToken = default) =>
            Microsoft.CodeAnalysis.Text.SourceText.From(File.ReadAllText(Path));
    }

    /// <summary>
    /// The analyzer config options <c>csc</c> computes from its
    /// <c>/analyzerconfig:</c> files: the global options, and each source's
    /// and additional file's own.
    /// </summary>
    private sealed class ConfigOptionsProvider(AnalyzerConfigSet set) : AnalyzerConfigOptionsProvider
    {
        private readonly Options global = new(set.GlobalConfigOptions.AnalyzerOptions);

        public override AnalyzerConfigOptions GlobalOptions => global;

        public override AnalyzerConfigOptions GetOptions(SyntaxTree tree) =>
            new Options(Merge(set.GetOptionsForSourcePath(tree.FilePath).AnalyzerOptions));

        public override AnalyzerConfigOptions GetOptions(AdditionalText textFile) =>
            new Options(Merge(set.GetOptionsForSourcePath(textFile.Path).AnalyzerOptions));

        private ImmutableDictionary<string, string> Merge(ImmutableDictionary<string, string> own)
        {
            var merged = set.GlobalConfigOptions.AnalyzerOptions.ToBuilder();
            foreach (var kv in own) merged[kv.Key] = kv.Value;
            return merged.ToImmutable();
        }

        private sealed class Options(ImmutableDictionary<string, string> values) : AnalyzerConfigOptions
        {
            public override bool TryGetValue(string key, [System.Diagnostics.CodeAnalysis.NotNullWhen(true)] out string? value) =>
                values.TryGetValue(key, out value);
        }
    }
}
