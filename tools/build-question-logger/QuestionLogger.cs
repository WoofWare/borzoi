// Reports, one JSON object a line, the events of a `dotnet build -question`
// that `crates/lsp/src/build_question.rs` decides by:
//
// - `taskfailed`: a task returned failure, even one `ContinueOnError` hid;
// - `targetstarted`: a target began (or was skipped by its condition, or as
//   up to date), with the project instance it is in;
// - `targetfailed`: a target failed;
// - `error`: an error was logged;
// - `itemchange`: a target added to or removed from an item, or a task wrote
//   one, with the item's type.
//
// The file to write is the logger's whole parameter string.

using System;
using System.Collections;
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
            if (source is IEventSource3 three)
            {
                // Item adds, removes and task outputs are logged only when
                // task inputs are.
                three.IncludeTaskInputs();
            }
            else
            {
                throw new LoggerException("BuildQuestionLogger needs an MSBuild that logs task inputs.");
            }

            source.TaskFinished += (_, e) =>
            {
                if (!e.Succeeded)
                {
                    Write("taskfailed", e.BuildEventContext, ("task", e.TaskName), ("file", e.ProjectFile));
                }
            };
            source.TargetStarted += (_, e) =>
                Write("targetstarted", e.BuildEventContext, ("target", e.TargetName), ("file", e.ProjectFile));
            source.TargetFinished += (_, e) =>
            {
                if (!e.Succeeded)
                {
                    Write("targetfailed", e.BuildEventContext, ("target", e.TargetName), ("file", e.ProjectFile));
                }
            };
            source.ErrorRaised += (_, e) =>
                Write("error", e.BuildEventContext, ("code", e.Code), ("file", e.ProjectFile), ("message", e.Message));
            source.MessageRaised += (_, e) =>
            {
                switch (e)
                {
                    case TargetSkippedEventArgs skipped:
                        Write("targetstarted", skipped.BuildEventContext, ("target", skipped.TargetName), ("file", skipped.ProjectFile));
                        break;
                    case TaskParameterEventArgs parameter
                        when parameter.Kind == TaskParameterMessageKind.AddItem
                          || parameter.Kind == TaskParameterMessageKind.RemoveItem
                          || parameter.Kind == TaskParameterMessageKind.TaskOutput:
                        if (parameter.ItemType is { Length: > 0 } && Count(parameter.Items) > 0)
                        {
                            Write("itemchange", parameter.BuildEventContext, ("item", parameter.ItemType), ("file", parameter.ProjectFile), ("how", parameter.Kind.ToString()));
                        }
                        break;
                }
            };
        }

        public void Shutdown()
        {
            lock (gate)
            {
                output?.Dispose();
                output = null;
            }
        }

        private static int Count(IList? items) => items?.Count ?? 0;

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
