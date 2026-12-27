"""Issue programs outside the model's declarations, as text, put to F#. `lib:` files are compiled to a DLL first."""
import json,subprocess,os,sys
P={
'60 a module abbreviation of an earlier file':('',{'Lib.fs':'module Lib\nlet x = 1\n','A.fs':'module A\nmodule L = Lib\nlet own = L.x\n','B.fs':'module B\nopen A\nlet a = L.x\nlet b = A.L.x\n'}),
'2156 an active pattern with a function for a body':('',{'P.fs':'module P\nlet (|Prefix|_|) (p : string) = function (s : string) when s.StartsWith p -> Some () | _ -> None\nlet f (wanted : string) z =\n    match z with\n    | Prefix wanted -> wanted.Length\n    | _ -> 0\n'}),
'1847 a module-level pattern that takes its name as an argument':('',{'P.fs':'module P\nlet (|Near|_|) (d: int) (x: int) = if x = d then Some () else None\nlet x = 3\nlet (Near x) = 3\nlet probe = x\n'}),
'2155 the argument of a nameof pattern':('',{'P.fs':'module P\nlet describe (width : int) (key : string) =\n    match key with\n    | nameof width -> width\n    | _ -> 0\n'}),
'2171 two functions of one compiled name':('namespace Lost\nmodule Sums =\n    [<CompiledName("Add")>]\n    let addInts (a : int) (b : int) = a + b\n    [<CompiledName("Add")>]\n    let addTexts (a : string) (b : string) = a + b\n',{'Old.fs':'module Old\nlet addInts = "old"\n','Use.fs':'module Use\nopen Old\nopen Lost.Sums\nlet a = addInts 1 2\n'}),
'2104 a private case of a library':('namespace A\ntype Cases = | Hd | Spare\nnamespace B\ntype Token = private | Hd | Other\n',{'P.fs':'module P\nopen A\nopen B\nlet x () = Hd\n'}),
'2097 a unit of measure over a case':('namespace A\ntype Cases = | Hd | Spare\nnamespace B\n[<Measure>]\ntype Hd\n',{'P.fs':'module P\nopen A\nopen B\nlet x () = Hd\n'}),
'2103 an exception as a type':('',{'P.fs':'module P\nopen System\nexception TimeoutException of string\nlet f (x : obj) = match x with | :? TimeoutException -> 1 | _ -> 0\nlet g (x : TimeoutException) = 0\n'}),
'2119 a project type called AutoOpenAttribute':('',{'H.fs':'namespace Own\n[<AutoOpen>]\nmodule Held =\n    let List = {| length = 1 |}\ntype AutoOpenAttribute = class end\n','P.fs':'module P\nopen Own\nlet a () = List.length\n'}),
'2114 an overload of a base class':('',{'L.fs':'module L\ntype Base() =\n    static member Tail (arg : string) = "base"\ntype H() =\n    inherit Base()\n    static member Tail (arg : int) = "type"\n','P.fs':'module P\nopen L\nlet r = H.Tail "abc"\nlet s = H.Tail 1\n'}),
'2198 a property through its accessor':('namespace A\ntype Accessed () =\n    static member Prop = "A"\nnamespace B\ntype Accessed () =\n    static member get_Prop () = 4\n',{'P.fs':'module P\nopen B\nopen A\nlet a () = Accessed.get_Prop ()\n'}),
'2197 a renamed property':('namespace A\ntype Widget () =\n    [<CompiledName("Alias")>]\n    static member Prop = "A"\nnamespace B\ntype Widget () =\n    static member Prop = 4\n    static member Alias = 4\n',{'P.fs':'module P\nopen B\nopen A\nlet a () = Widget.Prop\nlet b () = Widget.Alias\n'}),
'2224 an abbreviation refused by Obsolete':('namespace Lib\ntype Target () =\n    static member Lf = 1\n[<System.Obsolete("x", true)>]\ntype Ab = Target\n',{'P.fs':'module P\nopen Lib\nlet a () = Ab.Lf\nlet b () = Lib.Ab.Lf\n'}),
'1403 an exception abbreviation of a value':('',{'P.fs':'module P\nlet x = 1\nexception E = x\nlet a = E\n'}),
'2216 the framework\'s two Comparers':('',{'P.fs':'module P\nopen System.Collections\nopen System.Collections.Generic\nlet a () = Comparer.Default\nlet b () = System.Nullable 1\n'}),
'2212 open FSharp.Collections':('',{'P.fs':'module P\nopen System.Collections.Generic\nopen FSharp.Collections\nlet a (x : List<int>) = x\nlet b () = List.map\n'}),
'2205 a library that adds to Microsoft.FSharp.Collections':('namespace Microsoft.FSharp.Collections\nmodule LazyList =\n    let empty = 1\n',{'P.fs':'module P\nlet a () = LazyList.empty\n'}),
'1957-like: a value named like a type, applied across a private module':('',{'P.fs':'module P\n[<AutoOpen>]\nmodule private H =\n    let X = 1\ntype X() = class end\nlet a () = X\n'}),
}
o=subprocess.Popen([os.environ['D']+'/dotnet',os.environ['W']+'/oracle-bin/oracle.dll'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
def ask(j): o.stdin.write(json.dumps(j)+'\n'); o.stdin.flush(); return json.loads(o.stdout.readline())
for i,(k,(lib,files)) in enumerate(P.items()):
    refs=[]
    if lib:
        out=f"{os.environ['W']}/libs/t{i}.dll"; r=ask({'id':0,'files':[{'name':'lib.fs','text':lib}],'compile':out}); refs=[out]
        if r.get('Errors') or r.get('Fail'): print(k,r); continue
    r=ask({'id':0,'files':[{'name':n,'text':t} for n,t in files.items()],'refs':refs})
    print('##',k)
    last=list(files)[-1]; L=files[last].split('\n')
    for u in r['Uses']:
        if u['F']==last and not u['Def'] and u['K']!='ns' and not L[u['L']-1].startswith('open'):
            print(f"   {last}:{u['L']} `{L[u['L']-1][u['C']:u['E']]}` -> {u['K']} {u['Full'] or u['N']} @{u['DF']}:{u['DL']}")
    for e in r['Errors']: print('   error',e['F'],e['L'],'FS%04d'%e['Code'],e['M'][:110].replace('\n',' '))
