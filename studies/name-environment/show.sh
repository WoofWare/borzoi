. <study>/env.sh
python3 -I $W/req.py $1 "${2:-{\}}" | $D/dotnet $W/oracle-bin/oracle.dll | python3 -I -c '
import json,sys
for l in sys.stdin:
    j=json.loads(l)
    if "Fail" in j: print(j["Fail"]); continue
    for u in j["Uses"]:
        if u["Def"]: continue
        print("%s:%d:%d-%d %s %s -> %s"%(u["F"],u["L"],u["C"],u["E"],u["K"],u["N"], ("%s:%d"%(u["DF"],u["DL"]) if not u["Full"] else u["A"]+"!"+u["Full"])))
    for e in j["Errors"]: print("ERR",e["F"],e["L"],"FS%04d"%e["Code"],e["M"][:150])
    for e in j["Envs"] or []:
        print("ENV",e["File"],e["Line"])
        for t,rows in e["Tables"].items() if isinstance(e["Tables"],dict) else []:
            for r in rows: print("   ",t,r["Key"],"=",r["Items"])'
