import json,subprocess,glob,os,sys
S=sys.argv[1]; B=S+'/probe'
root='/nix/store/dz2vxcby43mhbi0wq3nmwkmirdk2f86y-dotnet-combined/share/dotnet'
pk=sorted(glob.glob(root+'/packs/Microsoft.NETCore.App.Ref/10.*/ref/net10.0'))[-1]
fsc=S+'/fcsd/FSharp.Core.dll'
dlls=[{"dll":os.path.realpath(p)} for p in sorted(glob.glob(pk+'/*.dll'))]+[{"dll":fsc}]
def proj(i,srcs,refs,t='library'): return {"id":i,"assemblyName":i,"target":t,"langVersion":"10.0","sources":srcs,"defines":[],"references":refs}
lib=proj('Lib',[B+'/lib/Sig.fsi',B+'/lib/Sig.fs',B+'/lib/Plain.fs'],dlls)
use=[B+'/app/Use.fs']
reqs=[{"op":"compile","project":lib,"outDir":B+'/out'},
 {"op":"check","projects":[lib],"check":"Lib"},
 {"op":"check","projects":[lib,proj('App',use,dlls+[{"project":"Lib"}])],"check":"App"},
 {"op":"check","projects":[proj('App',use,dlls+[{"dll":B+'/out/Lib.dll'}])],"check":"App"}]
p=subprocess.run([S+'/fcs-dump.sh','uses-project-graph-batch'],input='\n'.join(map(json.dumps,reqs))+'\n',capture_output=True,text=True)
print(p.stderr[-600:])
out=[json.loads(l) for l in p.stdout.splitlines()]
for o in out: print({k:(v if k!='Files' else len(v)) for k,v in o.items() if k in('Output','BatchError','Diagnostics','Files')} if isinstance(o,dict) else str(o)[:300])
json.dump(out,open(B+'/out.json','w'))
