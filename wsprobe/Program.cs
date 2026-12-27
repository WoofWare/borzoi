// wsprobe PROJECT [k=v ...]: open PROJECT with MSBuildWorkspace and the given
// global properties, and print its preprocessor symbols. BORZOI_MSBUILD_PATH
// registers that SDK directory in this process.
using System;
using System.Collections.Generic;
using System.Linq;
var path = Environment.GetEnvironmentVariable("BORZOI_MSBUILD_PATH");
if (path != null) Microsoft.Build.Locator.MSBuildLocator.RegisterMSBuildPath(path);
else Microsoft.Build.Locator.MSBuildLocator.RegisterDefaults();
await Open.Run(args);

static class Open
{
    public static async System.Threading.Tasks.Task Run(string[] args)
    {
        var props = args.Skip(1).Select(a => a.Split('=', 2)).ToDictionary(a => a[0], a => a[1]);
        using var ws = Microsoft.CodeAnalysis.MSBuild.MSBuildWorkspace.Create(props);
        ws.RegisterWorkspaceFailedHandler(e => Console.Error.WriteLine($"workspace: {e.Diagnostic.Message}"));
        var project = await ws.OpenProjectAsync(args[0]);
        var parse = (Microsoft.CodeAnalysis.CSharp.CSharpParseOptions)project.ParseOptions!;
        Console.WriteLine("symbols: " + string.Join(";", parse.PreprocessorSymbolNames.OrderBy(s => s)));
    }
}
