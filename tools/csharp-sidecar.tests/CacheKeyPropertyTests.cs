namespace CSharpSidecar.Tests;

using System.Net;
using System.Security.Cryptography;
using System.Text;

using Microsoft.CodeAnalysis.Emit;

using CSharpSidecar.Tests.TestHelpers;

using FsCheck;
using FsCheck.Xunit;

/// <summary>
/// FsCheck properties over <see cref="Cache.ComputeKey"/>. The
/// example-based tests in <c>CacheKeyTests</c> pin specific invariants;
/// these generalise the same shape across thousands of generated inputs
/// (gospel principle 4 — "cache-key is a function of inputs" is exactly the
/// kind of claim property tests buy more cheaply than example tests).
/// </summary>
public sealed class CacheKeyPropertyTests
{
    private static readonly EmitOptions EmitOpts = new(
        metadataOnly: true,
        includePrivateMembers: true,
        tolerateErrors: true);

    private const string MinimalCsproj =
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n"
        + "  <PropertyGroup>\n"
        + "    <TargetFramework>net10.0</TargetFramework>\n"
        + "  </PropertyGroup>\n"
        + "</Project>\n";

    /// <summary>
    /// Permuting <c>transitiveProjectKeys</c> must not change the cache key.
    /// <c>Cache.ComputeKey</c> sorts by path before hashing; for any list
    /// we generate, the forward and reverse orderings have to produce
    /// byte-identical hashes. Reversal is sufficient: it's a single
    /// non-trivial permutation, and the only way to satisfy it for every
    /// generated list is to be order-independent.
    /// </summary>
    [Property]
    public bool TransitiveKey_OrderInvariance(KeyValuePair<NonEmptyString, byte[]>[] rawKeys)
    {
        var pairs = NormaliseTransitivePairs(rawKeys);
        if (pairs.Count < 2)
        {
            // No meaningful permutation to test.
            return true;
        }

        using var csproj = new TempCsproj(MinimalCsproj);
        var built = AdhocCompilation.Build("order-inv", csproj.Path);

        var forward = Cache.ComputeKey(
            built.Project, built.Compilation, EmitOpts, csproj.Path, pairs);
        var reversed = Enumerable.Reverse(pairs).ToList();
        var backward = Cache.ComputeKey(
            built.Project, built.Compilation, EmitOpts, csproj.Path, reversed);

        return forward.SequenceEqual(backward);
    }

    /// <summary>
    /// Mutating any byte of any transitive project key must change the cache
    /// key. This is the "sensitivity" side of D6 — if it failed for any
    /// generated input, a leaf-project change could ride through unnoticed.
    /// </summary>
    [Property]
    public bool TransitiveKey_ByteMutationChangesKey(
        NonEmptyString depPath,
        NonEmptyArray<byte> depKey,
        byte mutateIndexRaw,
        byte newByte)
    {
        var path = depPath.Get;
        var key = depKey.Get;
        var mutateIndex = mutateIndexRaw % key.Length;
        if (key[mutateIndex] == newByte)
        {
            // The mutation would be a no-op; skip rather than weaken the
            // property to "==".
            return true;
        }

        var mutated = (byte[])key.Clone();
        mutated[mutateIndex] = newByte;

        using var csproj = new TempCsproj(MinimalCsproj);
        var built = AdhocCompilation.Build("mut", csproj.Path);

        var original = Cache.ComputeKey(
            built.Project, built.Compilation, EmitOpts, csproj.Path,
            new[] { (path, key) });
        var altered = Cache.ComputeKey(
            built.Project, built.Compilation, EmitOpts, csproj.Path,
            new[] { (path, mutated) });

        return !original.SequenceEqual(altered);
    }

    /// <summary>
    /// A substitution at any position preserves both UTF-16 and UTF-8 length.
    /// Exercise a length change independently on the same compilation.
    /// </summary>
    [Property]
    public bool TransitiveKey_PathMutationChangesKey(
        NonEmptyArray<byte> depPath,
        NonEmptyArray<byte> depKey,
        uint index)
    {
        var path = Convert.ToHexString(depPath.Get);
        var changed = path.ToCharArray();
        var at = index % path.Length;
        changed[at] = changed[at] == '0' ? '1' : '0';

        using var csproj = new TempCsproj(MinimalCsproj);
        var built = AdhocCompilation.Build("pathmut", csproj.Path);
        byte[] Key(string name) => Cache.ComputeKey(
            built.Project, built.Compilation, EmitOpts, csproj.Path,
            new[] { (name, depKey.Get) });

        var original = Key(path);
        return !original.SequenceEqual(Key(new string(changed)))
            && !original.SequenceEqual(Key(path + "0"));
    }

    /// <summary>
    /// Independently encode every record in one compilation. The project file
    /// and transitive key carry identical bytes under their respective tags.
    /// </summary>
    [Property]
    public bool TaggedRecords_MatchWireFormat(NonEmptyArray<byte> payload)
    {
        using var csproj = new TempCsproj(payload.Get);
        var built = AdhocCompilation.Build(
            "records", csproj.Path,
            additionalDocs: new[] { ("/extra.txt", "extra") },
            analyzerConfigDocs: new[] { ("/.editorconfig", "root = true") });
        var actual = Cache.ComputeKey(
            built.Project, built.Compilation, EmitOpts, csproj.Path,
            new[] { ("/leaf.csproj", payload.Get) });

        using var records = new MemoryStream();
        void Record(string tag, ReadOnlySpan<byte> data)
        {
            records.Write(BitConverter.GetBytes(IPAddress.HostToNetworkOrder(tag.Length)));
            records.Write(Encoding.ASCII.GetBytes(tag));
            records.Write(BitConverter.GetBytes(IPAddress.HostToNetworkOrder((long)data.Length)));
            records.Write(data);
        }
        Record("csproj", payload.Get);
        Record("roslyn-detkey", RoslynDeterministicKey.Compute(built.Compilation, EmitOpts));
        Record("add-path", "/extra.txt"u8);
        Record("add-bytes", "extra"u8);
        Record("cfg-path", "/.editorconfig"u8);
        Record("cfg-bytes", "root = true"u8);
        Record("proj-ref-path", "/leaf.csproj"u8);
        Record("proj-ref-key", payload.Get);
        return actual.SequenceEqual(SHA256.HashData(records.ToArray()));
    }

    /// <summary>
    /// <c>EmitOrCache</c> derives the cached DLL filename as
    /// <c>Cache.ToHexLower(key) + ".dll"</c>. The escape-attempt Rust
    /// integration test (a hostile <c>&lt;AssemblyName&gt;</c>) asserts the
    /// filename cannot contain a path separator or <c>..</c>; structurally
    /// that is true only because <c>ToHexLower</c> emits exclusively
    /// lowercase-hex characters. Pin the structural invariant here so
    /// future changes to the rendering catch a regression at the unit
    /// level rather than at the integration boundary.
    /// </summary>
    [Property]
    public bool ToHexLower_OutputsLowercaseHexOnly(byte[] bytes)
    {
        var hex = Cache.ToHexLower(bytes);
        return hex.Length == bytes.Length * 2
            && hex.All(c => (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'));
    }

    /// <summary>
    /// Convert FsCheck's raw input shape into the
    /// <c>(string, byte[])</c> tuple list <c>Cache.ComputeKey</c> expects,
    /// deduplicating by path so the forward/reverse comparison isn't
    /// confused by repeated keys colliding under the sort.
    /// </summary>
    private static List<(string ProjectPath, byte[] Key)> NormaliseTransitivePairs(
        KeyValuePair<NonEmptyString, byte[]>[] rawKeys)
    {
        var seen = new HashSet<string>(StringComparer.Ordinal);
        var pairs = new List<(string, byte[])>();
        foreach (var kvp in rawKeys)
        {
            var path = kvp.Key.Get;
            if (seen.Add(path))
            {
                pairs.Add((path, kvp.Value ?? Array.Empty<byte>()));
            }
        }
        return pairs;
    }
}
