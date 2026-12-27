// probe replay BINLOG: print each project start in a binary log.
// probe query ENTRY [TFM]: run ResolveProjectReferences on ENTRY in process,
// without building references, and print each project start a logger sees.
// Each start: one JSON object a line (id, parent, project, targets, globals).
using System;
using System.Collections.Generic;
using System.Text.Json;
// BORZOI_MSBUILD_PATH: an SDK directory to load MSBuild from, in place of
// the locator's default.
var path = Environment.GetEnvironmentVariable("BORZOI_MSBUILD_PATH");
if (path != null)
{
    Microsoft.Build.Locator.MSBuildLocator.RegisterMSBuildPath(path);
    Console.Error.WriteLine($"msbuild from {path}");
}
else
{
    var instance = Microsoft.Build.Locator.MSBuildLocator.RegisterDefaults();
    Console.Error.WriteLine($"msbuild {instance.Version} from {instance.MSBuildPath}");
}
if (args[0] == "replay") Probe.Replay(args[1]); else Probe.Query(args[1], args.Length > 2 ? args[2] : null);

static class Probe
{
    public static System.IO.TextWriter Out = Console.Out;
    public static void Print(Microsoft.Build.Framework.ProjectStartedEventArgs p)
    {
        var globals = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        if (p.GlobalProperties != null)
            foreach (var kv in p.GlobalProperties) globals[kv.Key] = kv.Value;
        Out.WriteLine(JsonSerializer.Serialize(new
        {
            id = p.BuildEventContext?.ProjectInstanceId,
            parent = p.ParentProjectBuildEventContext?.ProjectInstanceId,
            project = p.ProjectFile,
            targets = p.TargetNames,
            globals,
        }));
    }

    public static void Replay(string binlog)
    {
        var source = new Microsoft.Build.Logging.BinaryLogReplayEventSource();
        source.AnyEventRaised += (_, e) =>
        {
            if (e is Microsoft.Build.Framework.ProjectStartedEventArgs p) Print(p);
        };
        source.Replay(binlog);
    }

    public static void Query(string entry, string? tfm)
    {
        var globals = new Dictionary<string, string> { ["BuildProjectReferences"] = "false" };
        if (tfm != null) globals["TargetFramework"] = tfm;
        var sw = System.Diagnostics.Stopwatch.StartNew();
        var parameters = new Microsoft.Build.Execution.BuildParameters
        {
            Loggers = new Microsoft.Build.Framework.ILogger[] { new StartLogger() },
            MaxNodeCount = 1,
            DisableInProcNode = false,
            EnableNodeReuse = false,
        };
        var request = new Microsoft.Build.Execution.BuildRequestData(
            entry, globals, null, new[] { "ResolveProjectReferences" }, null);
        var result = Microsoft.Build.Execution.BuildManager.DefaultBuildManager.Build(parameters, request);
        Console.Error.WriteLine($"result {result.OverallResult} in {sw.ElapsedMilliseconds} ms");
    }
}

public class StartLogger : Microsoft.Build.Framework.ILogger
{
    public Microsoft.Build.Framework.LoggerVerbosity Verbosity { get; set; }
    public string? Parameters { get; set; }
    public void Initialize(Microsoft.Build.Framework.IEventSource source)
    {
        if (Parameters != null) Probe.Out = new System.IO.StreamWriter(Parameters);
        source.ProjectStarted += (_, p) => Probe.Print(p);
    }
    public void Shutdown() { Probe.Out.Flush(); }
}
