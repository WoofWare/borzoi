// Reports, one JSON object a line, the events of a `dotnet build -question`
// that `crates/lsp/src/build_question.rs` decides by:
//
// - `project`: a project began to build, with its file;
// - `taskfailed`: a task returned failure, even one `ContinueOnError` hid;
// - `targetstarted`: a target began, with the project instance it is in and
//   the file that defines it. A target skipped as up to date begins too (its
//   outputs are inferred); one skipped by its condition, or built before, runs
//   nothing and isn't reported;
// - `targetfailed`: a target failed;
// - `error`: an error was logged.
//
// The file to write is the logger's whole parameter string.

using System;
using System.IO;
using System.Text;
using Microsoft.Build.Framework;

namespace BuildQuestionLogger
{
    public sealed class QuestionLogger : ILogger
    {
        public LoggerVerbosity Verbosity { get; set; } = LoggerVerbosity.Diagnostic;

        public string? Parameters { get; set; }

        private TextWriter? output;

        private readonly object gate = new object();

        public void Initialize(IEventSource source)
        {
            if (string.IsNullOrEmpty(Parameters))
            {
                throw new LoggerException("BuildQuestionLogger needs the path of its output file.");
            }

            output = new StreamWriter(Parameters!, false, new UTF8Encoding(false));
            source.ProjectStarted += (_, e) =>
                Write("project", e.BuildEventContext, ("file", e.ProjectFile));
            source.TaskFinished += (_, e) =>
            {
                if (!e.Succeeded)
                {
                    Write("taskfailed", e.BuildEventContext, ("task", e.TaskName), ("file", e.ProjectFile));
                }
            };
            source.TargetStarted += (_, e) =>
                Write("targetstarted", e.BuildEventContext, ("target", e.TargetName), ("file", e.ProjectFile), ("definedin", e.TargetFile));
            source.TargetFinished += (_, e) =>
            {
                if (!e.Succeeded)
                {
                    Write("targetfailed", e.BuildEventContext, ("target", e.TargetName), ("file", e.ProjectFile));
                }
            };
            source.ErrorRaised += (_, e) =>
                Write("error", e.BuildEventContext, ("code", e.Code), ("file", e.ProjectFile), ("message", e.Message));
        }

        public void Shutdown()
        {
            lock (gate)
            {
                output?.Dispose();
                output = null;
            }
        }

        private void Write(string kind, BuildEventContext? context, params (string Key, string? Value)[] fields)
        {
            var line = new StringBuilder();
            line.Append("{\"kind\":");
            Quote(line, kind);
            line.Append(",\"context\":").Append(context?.ProjectContextId ?? -1);
            foreach (var (key, value) in fields)
            {
                line.Append(',');
                Quote(line, key);
                line.Append(':');
                if (value is null)
                {
                    line.Append("null");
                }
                else
                {
                    Quote(line, value);
                }
            }

            line.Append('}');
            lock (gate)
            {
                output?.WriteLine(line.ToString());
            }
        }

        private static void Quote(StringBuilder line, string text)
        {
            line.Append('"');
            foreach (var c in text)
            {
                switch (c)
                {
                    case '"': line.Append("\\\""); break;
                    case '\\': line.Append("\\\\"); break;
                    default:
                        if (c < 0x20)
                        {
                            line.Append("\\u").Append(((int)c).ToString("x4"));
                        }
                        else
                        {
                            line.Append(c);
                        }
                        break;
                }
            }

            line.Append('"');
        }
    }
}
