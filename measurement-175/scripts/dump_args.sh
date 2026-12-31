source "$1/env.sh"; cd "$1/fsharp"
dump() { # name path extra
  dotnet msbuild "$2" -nologo -t:Restore -v:q >/dev/null 2>&1
  timeout 200 dotnet msbuild "$2" -nologo -t:CoreCompile -p:ProvideCommandLineArgs=true -p:SkipCompilerExecution=true -p:BuildProjectReferences=false -p:DesignTimeBuild=true -p:Configuration=Debug $3 -getItem:FscCommandLineArgs -getItem:PackageReference -getProperty:TargetFramework -getProperty:AssemblyName > "$1x" 2>&1
}
export -f dump
run() { dotnet msbuild "$2" -nologo -t:CoreCompile -p:ProvideCommandLineArgs=true -p:SkipCompilerExecution=true -p:BuildProjectReferences=false -p:DesignTimeBuild=true -p:Configuration=Debug $3 -getItem:FscCommandLineArgs -getItem:ProjectReference -getProperty:TargetFramework -getProperty:AssemblyName > "$S/args/$1.json" 2> "$S/args/$1.err"; echo "$1 $? $(wc -c < $S/args/$1.json) $(head -c 300 $S/args/$1.json | tr '\n' ' ' | cut -c1-200)"; }
N="-p:TargetFramework=net11.0"
run FSharp.Compiler.Service src/Compiler/FSharp.Compiler.Service.fsproj $N &
run fsc src/fsc/fscProject/fsc.fsproj $N &
run fsi src/fsi/fsiProject/fsi.fsproj $N &
wait
run FSharp.Test.Utilities tests/FSharp.Test.Utilities/FSharp.Test.Utilities.fsproj $N &
run FSharp.Compiler.ComponentTests tests/FSharp.Compiler.ComponentTests/FSharp.Compiler.ComponentTests.fsproj $N &
run FSharp.Compiler.Service.Tests tests/FSharp.Compiler.Service.Tests/FSharp.Compiler.Service.Tests.fsproj $N &
wait
run FSharp.Compiler.Private.Scripting.UnitTests tests/FSharp.Compiler.Private.Scripting.UnitTests/FSharp.Compiler.Private.Scripting.UnitTests.fsproj $N &
run FSharpSuite.Tests tests/fsharp/FSharpSuite.Tests.fsproj $N &
run FSharp.Compiler.Benchmarks tests/benchmarks/FCSBenchmarks/CompilerServiceBenchmarks/FSharp.Compiler.Benchmarks.fsproj "" &
wait
run FSharp.Build src/FSharp.Build/FSharp.Build.fsproj -p:TargetFramework=netstandard2.0 &
run FSharp.DependencyManager.Nuget src/FSharp.DependencyManager.Nuget/FSharp.DependencyManager.Nuget.fsproj -p:TargetFramework=netstandard2.0 &
run FSharp.Compiler.Interactive.Settings src/FSharp.Compiler.Interactive.Settings/FSharp.Compiler.Interactive.Settings.fsproj -p:TargetFramework=netstandard2.0 &
wait
