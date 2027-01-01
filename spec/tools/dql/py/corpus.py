import subprocess, json, sys, os
_PY_DIR=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(os.path.dirname(_PY_DIR))
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import offline_go_env
from dqltext import *
H=os.path.join(os.environ.get('DQL_GO_HARNESS',os.path.abspath(os.path.join(_PY_DIR,'..'))),'h')+'/'
def go(texts):
    p=subprocess.run([H+'h','textjson'],input='\n'.join(texts),capture_output=True,text=True,env=offline_go_env())
    if p.returncode:
        print(p.stderr[:2000],file=sys.stderr)
        raise SystemExit(1)
    res=[json.loads(l) for l in p.stdout.splitlines()]
    if len(res)!=len(texts):
        print(f'result count mismatch: expected {len(texts)}, got {len(res)}',file=sys.stderr)
        raise SystemExit(1)
    return res
if __name__=='__main__':
    T=[l for l in open(H+'p8.txt').read().split('\n') if l.strip()]
    T+=["source a | SELECT x AS y, z","source a | SORT x DESC","source a | aggregate COUNT(*) AS c, Sum(x) as S","source a | GroupBy x | TOPPERGROUP 1 BY x ORDERBY y DESC","source a | NEST BY x INTO y INCLUDE z","source a | fillNulls method zero","source a | fillNulls x METHOD LASTVALUE","source a | dropNulls x ANY","source a | where a in ($x)","source a | where a in ('x')","source a | where a IS NOT NULL","source a | where a IN (1)","source a | dropNulls","source a | tap","source a | distinct BY x","source a | callFunction f PURE MODE perRow","source a | callFunction f mode PERROW","source a | unpivot x TO (a,b)","source a | sample ratio 1","source a | where x == \"\"","source a | where not == 1","source a | where not is null","source a | where not","source a | where x is null y","source a | pivot x, y","source a | pivot x, sum(y","source a | rename \"a b\" -> c","source a | select a as \"b c\"","source a | aggregate count(*) as \"n n\"","source a | sort \"a b\"","source a | where x == \"tail\\\"\"","source a | where x == \"a\\\\\""]
    G=go(T); same=0; ign=[]; new=[]; diff=[]; both=0
    for t,g in zip(T,G):
        try: m=parse(t); e=None
        except Err as x: m=None; e=x
        if g.get('err') and not m: both+=1
        elif g.get('err'): new.append((t,g['err']))
        elif not m: ign.append((t,str(e),[p for p in g['doc']['pipe']]))
        elif norm(g['doc'])==norm(m):
            same+=1; w=write(norm(m)); 
            assert parse(w)==norm(m),(t,w,parse(w),norm(m))
        else: diff.append((t,norm(g['doc']),norm(m)))
    print('same',same,'both refuse',both)
    print('\nACCEPTED BY GO, REFUSED HERE'); [print(' ',*x) for x in ign]
    print('\nREFUSED BY GO, ACCEPTED HERE'); [print(' ',*x) for x in new]
    print('\nDIFFERENT'); [print(' ',*x) for x in diff]
