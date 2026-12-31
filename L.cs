using System; using System.Collections; using System.Collections.Generic; using System.IO; using System.Text.Json; using Microsoft.Build.Framework;
public class ResultLogger3 : ILogger {
  public LoggerVerbosity Verbosity { get; set; } = LoggerVerbosity.Diagnostic;
  public string? Parameters { get; set; }
  TextWriter? o;
  void W(object x) => o!.WriteLine(JsonSerializer.Serialize(x));
  public void Initialize(IEventSource s) {
    o = new StreamWriter(Parameters!);
    var names = new Dictionary<int,(string?,string?,IDictionary<string,string>?)>();
    s.ProjectStarted += (_, p) => { names[p.BuildEventContext!.ProjectContextId] = (p.ProjectFile, p.TargetNames, p.GlobalProperties); };
    s.ProjectFinished += (_, p) => { var n = names[p.BuildEventContext!.ProjectContextId]; W(new { finished = n.Item1, targets = n.Item2, globals = n.Item3, ok = p.Succeeded }); };
    s.TargetFinished += (_, t) => { if (t.TargetOutputs != null && (t.TargetName is "GetTargetPath" or "Build" or "ResolveReferences" or "FindReferenceAssembliesForReferences" or "GetTargetPathWithTargetPlatformMoniker")) { var l = new List<object>(); foreach (ITaskItem i in t.TargetOutputs) l.Add(new { path = i.ItemSpec, refasm = i.GetMetadata("ReferenceAssembly") }); W(new { target = t.TargetName, project = t.ProjectFile, ok = t.Succeeded, outputs = l }); } };
    s.TaskFinished += (_, t) => { if (!t.Succeeded) W(new { taskfailed = t.TaskName, project = t.ProjectFile, target = t.BuildEventContext?.TargetId }); };
    s.TargetStarted += (_, t) => { if (t.TargetName == "CoreCompile") W(new { corecompile = t.ProjectFile }); };
    s.ErrorRaised += (_, e) => W(new { error = e.Message, project = e.ProjectFile, code = e.Code });
  }
  public void Shutdown() => o?.Dispose();
}
