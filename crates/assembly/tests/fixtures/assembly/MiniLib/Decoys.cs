// An attribute that shares `System.Reflection.DefaultMemberAttribute`'s
// simple name and constructor shape but lives in another namespace, applied
// to a type that carries no real `[DefaultMember]`: a decoder that matched
// attributes by simple name alone would read `"Decoy"` off it.
namespace MiniLib.Decoys;

[System.AttributeUsage(System.AttributeTargets.Class)]
public sealed class DefaultMemberAttribute : System.Attribute
{
    public DefaultMemberAttribute(string memberName)
    {
        MemberName = memberName;
    }

    public string MemberName { get; }
}

[DefaultMember("Decoy")]
public class ForeignDefaultMember
{
    public string Decoy => "x";
}
