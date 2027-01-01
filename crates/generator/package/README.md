# WoofWare.Doggerel

Doggerel is a source generator for F#: it creates F# source files based on other files in
your project, which can be F# or anything else, such as JSON. You list the files to generate in a manifest next to the project file.
Each one is produced by a *generator*, which is a WebAssembly module. Generators are sandboxed:
a generator can read the files you give it, and nothing else.

**This is an early version.** Any release may change the manifest format. However, upgrading Doggerel
doesn't stop your generators from working: one that was built for Doggerel 0.2 or later also works
with every later release. Generators for Doggerel 0.1 have to be built again.

## Getting started

Add the package with `dotnet add package WoofWare.Doggerel`, or by editing the project file:

```xml
<PackageReference Include="WoofWare.Doggerel" Version="…" PrivateAssets="all" />
```

`PrivateAssets="all"` stops projects that reference yours from picking up Doggerel too.

Next to `Foo.fsproj`, create a manifest called `Foo.fsproj.doggerel.toml`:

```toml
version = 1
directory = "Generated"

[[output]]
file = "Record.fs"
generator = "generators/remove-options.wasm"

[output.inputs]
source = "RecordFile.fs"
```

This manifest runs the generator `generators/remove-options.wasm` on `RecordFile.fs`, and
writes the result to `Generated/Record.fs`. This package doesn't include any generators, so
you need to supply the `.wasm` file yourself, or use a generator from another NuGet package. For
example, if your project references a package called `Some.Plugin` that contains a generator,
write `generator = { package = "Some.Plugin" }`.

Finally, add each generated file to the project, just as you would any other source file:

```xml
<Compile Include="Generated/Record.fs" />
```

`dotnet build` now creates or updates the generated files before it compiles the project. You
can commit the generated files or ignore them, as you prefer. If you don't want to commit them, you
can put them in `obj`, for example with `directory = "obj/Generated"`.

**Don't keep your own files in the generated directory.** Doggerel overwrites any file there
that has the same name as a generated file, and reports an error if it finds any other file.

## Checking and generating separately

- `dotnet build -t:DoggerelCheck` fails if a generated file is missing or out of date, or if
  there is an unexpected file in the generated directory. It doesn't change any files. This is
  useful in CI if you commit your generated files.
- `dotnet build -t:DoggerelGenerate` generates the files without compiling the project.
- To stop `dotnet build` from generating files, set
  `<DoggerelGenerateOnBuild>false</DoggerelGenerateOnBuild>` in the project file.

## Supported platforms

The package includes programs for Linux (x64 and arm64) and for macOS 14 or later (Apple
silicon). On another 64-bit Linux or macOS system, such as an Intel Mac, you can build `doggerel`
yourself and set the MSBuild property `DoggerelCommand` to its path. Doggerel doesn't support
Windows or 32-bit systems.

## More information

The [manifest documentation](https://github.com/WoofWare/borzoi/blob/main/docs/generator-manifest.md)
describes every setting.

To write a generator of your own, start with the
[protocol documentation](https://github.com/WoofWare/borzoi/blob/main/docs/generator-protocol.md).
