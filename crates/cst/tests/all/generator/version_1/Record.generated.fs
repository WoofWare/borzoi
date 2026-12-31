namespace Some.Project
[<RequireQualifiedAccess; CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module Settings =
  type Short = { Retries : (int); Name : (string); Weights : (Map<(string), ((float) * ((int)[]))>); Tags : (list<(string)>) }
  let shorten ((input) : (Settings)) = (({ Retries = ((input.Retries) |> (Option.defaultWith (Settings.DefaultRetries))); Name = (input.Name); Weights = ((input.Weights) |> (Option.defaultWith (Settings.DefaultWeights))); Tags = (input.Tags) }) : (Short))
namespace Some.Project
[<RequireQualifiedAccess; CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module Empty =
  type Short = { Only : (bool) }
  let shorten ((input) : (Empty)) = (({ Only = (input.Only) }) : (Short))
