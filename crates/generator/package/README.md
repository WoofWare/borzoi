# WoofWare.Doggerel

Doggerel generates F# source files from others. A project says which files are generated, and
how, in a manifest beside it; a generator is a WebAssembly module, which reads the syntax trees
of the files that it is given and can do nothing else.

**None of this is promised yet**: the manifest's format, and what a generator and Doggerel say
to each other, may change in any version.

## Using it

Refer to the package from the project. `dotnet add package WoofWare.Doggerel` writes this, and
the last part keeps it from whoever refers to yours:

```xml
<PackageReference Include="WoofWare.Doggerel" Version="…" PrivateAssets="all" />
```

Write `Foo.fsproj.doggerel.toml` beside `Foo.fsproj`:

```toml
version = 1
directory = "Generated"

[[output]]
file = "Record.fs"
generator = "generators/remove-options.wasm"

[output.inputs]
source = "RecordFile.fs"
```

List each generated file in the project, as any other: `<Compile Include="Generated/Record.fs" />`.

`dotnet build` then generates whatever is missing or out of date before it compiles. The files
may be committed or not.

- `dotnet build -t:DoggerelCheck` writes nothing, and fails if a generated file is missing or
  out of date, or something else is in the directory. It suits a project that commits them.
- `<DoggerelGenerateOnBuild>false</DoggerelGenerateOnBuild>` keeps a build from generating.
  `dotnet build -t:DoggerelGenerate` does it when asked.

**Everything in `directory` is Doggerel's**: a file there with a generated file's name is
written over, whoever wrote it.

It runs on Linux (x64 and arm64) and on macOS 14 and later (Apple silicon). On another system,
set `DoggerelCommand` to the path of a `doggerel` that you have built.

[The manifest](https://github.com/WoofWare/borzoi/blob/main/docs/generator-manifest.md) is
described in full in the repository.
