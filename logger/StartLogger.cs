// Writes each project start MSBuild reports (its file, targets and global
// properties) as one JSON object a line, to the file named by the logger's
// parameters.
using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using Microsoft.Build.Framework;

public class StartLogger : ILogger
{
    public LoggerVerbosity Verbosity { get; set; }
    public string? Parameters { get; set; }
    private TextWriter? output;

    public void Initialize(IEventSource source)
    {
        output = new StreamWriter(Parameters ?? throw new ArgumentException("a file to write"));
        Commands(source);
        source.ProjectStarted += (_, p) =>
        {
            var globals = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            if (p.GlobalProperties != null)
                foreach (var kv in p.GlobalProperties) globals[kv.Key] = kv.Value;
            output.WriteLine(JsonSerializer.Serialize(new
            {
                id = p.BuildEventContext?.ProjectInstanceId,
                parent = p.ParentProjectBuildEventContext?.ProjectInstanceId,
                project = p.ProjectFile,
                targets = p.TargetNames,
                globals,
            }));
        };
    }

    public void Shutdown() => output?.Flush();

    private void Commands(IEventSource source)
    {
        source.MessageRaised += (_, m) =>
        {
            if (m is TaskCommandLineEventArgs c)
                output!.WriteLine(JsonSerializer.Serialize(new
                {
                    task = c.TaskName,
                    project = c.ProjectFile,
                    commandLine = c.CommandLine,
                }));
        };
    }
}
