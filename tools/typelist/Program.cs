using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using var fs = File.OpenRead(args[0]);
using var pe = new PEReader(fs);
var md = pe.GetMetadataReader();
var lines = new List<string>();
foreach (var h in md.TypeDefinitions) {
  var t = md.GetTypeDefinition(h);
  string Name(TypeDefinition td) {
    var n = md.GetString(td.Namespace) + "." + md.GetString(td.Name);
    var dt = td.GetDeclaringType();
    if (!dt.IsNil) n = Name(md.GetTypeDefinition(dt)) + "+" + md.GetString(td.Name);
    return n;
  }
  var tn = Name(t);
  string bt = "";
  if (!t.BaseType.IsNil) {
    if (t.BaseType.Kind == HandleKind.TypeDefinition) bt = Name(md.GetTypeDefinition((TypeDefinitionHandle)t.BaseType));
    else if (t.BaseType.Kind == HandleKind.TypeReference) { var r = md.GetTypeReference((TypeReferenceHandle)t.BaseType); bt = md.GetString(r.Namespace)+"."+md.GetString(r.Name); }
    else bt = "spec";
  }
  lines.Add($"T {tn} {t.Attributes} : {bt}");
  foreach (var m in t.GetMethods()) { var md2 = md.GetMethodDefinition(m); lines.Add($"  M {tn}::{md.GetString(md2.Name)} {md2.Attributes} sig{md.GetBlobBytes(md2.Signature).Length}"); }
  foreach (var f in t.GetFields()) { var fd = md.GetFieldDefinition(f); lines.Add($"  F {tn}::{md.GetString(fd.Name)} {fd.Attributes}"); }
}
lines.Sort(StringComparer.Ordinal);
foreach (var l in lines) Console.WriteLine(l);
