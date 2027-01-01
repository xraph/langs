import os,sys
if os.environ.get('PYTHONHASHSEED')!='0': os.environ['PYTHONHASHSEED']='0'; os.execv(sys.executable,[sys.executable]+sys.argv)
import json,re,collections,subprocess
HERE=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(os.path.dirname(HERE))
for _p in (HERE,_TOOLS_DIR):
    if _p not in sys.path: sys.path.insert(0,_p)
from common import DEFAULT_CASES_DIR,offline_go_env,write_canonical_case_file
import classic
from dqltext import *
from corpus import go
from cases import TABLES
from newcases import N,SCHEMA,DATA,LINKS
ROOT=os.environ.get('DQL_GO_HARNESS',os.path.abspath(os.path.join(HERE,'..')))+'/'
OUT=os.path.join(os.environ.get('CASE_OUT_DIR',str(DEFAULT_CASES_DIR)),'dql')+os.sep
os.makedirs(OUT,exist_ok=True)
def dump(f,head,cases):
    names=[c['name'] for c in cases]; d=[x for x,k in collections.Counter(names).items() if k>1]; assert not d,(f,d)
    write_canonical_case_file(OUT+f+'.json',{'format':1,**head},cases); cnt[f]=cases
cnt={}; KIND={'duplicate_name':'name_taken','unknown_option':'unknown_word','repeated':'unexpected','bad_number':'bad_number'}
by=collections.OrderedDict()
for st,c in json.load(open(ROOT+'cases.out.json')): by.setdefault(st,[]).append(c)
for st,cs in by.items():
    need=sorted({t for c in cs for t in c['tables']})
    for c in cs:
        del c['tables']
        if st=='classic' and 'error' not in c['expect']: c['pipe']=classic.to_pipe(c['document']); c['text']=write(c['pipe']); assert parse(c['text'])==c['pipe']
        if 'go_says' in c: c['go_says']=c['go_says'].split(' \u2014')[0]
        if c['name']=='two swap':
            c['go_changes']=True
            c['go_in_memory']={'unstable':True}
            c['go_through_sql']={'unstable':True}
        for k in ('go_in_memory','go_through_sql'):
            if 'error' in c.get(k,{}): c[k]['error']=c[k]['error'].split(' \u2014')[0]
    dump(re.sub('(?<!^)([A-Z])',r'_\1',st).lower(),{'step':st,'tables':{k:{'columns':[{'name':a,'type':b} for a,b in TABLES[k]['columns']],'rows':TABLES[k]['rows']} for k in need}},cs)
# new ones
nf=collections.OrderedDict(); bad=0
for f,name,kind,text,why,e in N:
    c={'name':name,'kind':kind,'text':text}
    setup=e.pop('setup',None)
    try:
        d=parse(text); assert parse(write(norm(d)))==norm(d),text; c['document']=norm(d)
    except Err as x:
        k=KIND.get(x.kind,x.kind); c['stops_at']='reading'
        if k!=e.get('error'): bad+=1; print('NEW',f,name,k,e.get('error'),x)
    if setup: c['setup']=setup
    if e.get('ordered') is False: c['ordered']=e.pop('ordered')
    c['go']='skip'; c['only']='lotaki'; c['expect']=e
    if why: c['why']=why
    nf.setdefault(f,[]).append(c)
for f,cs in nf.items(): dump(f,{'step':f,'schema':SCHEMA,'data':DATA,'links':LINKS},cs)
# text
T=[l for l in open(ROOT+'h/p8.txt').read().split('\n') if l.strip()]
src=open(os.path.join(HERE,'corpus.py'),encoding='utf-8').read(); T+=eval(re.search(r'T\+=(\[.*?\])\n    G=',src,re.S)[1])
seen=set(); T=[t for t in T if not (t in seen or seen.add(t))]
tc=[]
for t,g in zip(T,go(T)):
    c={'name':t,'text':t}
    try: d=norm(parse(t)); c['document']=d; c['standard']=write(d); assert parse(c['standard'])==d
    except Err as x: c['error']=KIND.get(x.kind,x.kind); c['at']=x.pos
    gd=norm(g['doc']) if g.get('doc') else None
    if 'error' in c: c['go']='same' if not gd else 'differs'
    else: c['go']='same' if gd==c['document'] else 'differs'
    if c['go']=='differs': c['go_gives']={'document':g['doc']} if gd else {'error':g.get('err')}
    tc.append(c)
dump('text',{},tc)
import random,fuzz_docs
fd=fuzz_docs.sample()
rc=[]
for i,d in enumerate(fd): rc.append({'name':f'{i+1}','document':d,'standard':write(d),'go':'skip'})
for r in rc: assert parse(r['standard'])==r['document']
dump('round_trip',{},rc)
tot=sum(map(len,cnt.values())); print('files',len(cnt),'cases',tot,'bad',bad)
if bad:
    print(f'{bad} bad new cases',file=sys.stderr)
    raise SystemExit(1)
g=collections.Counter(c['go'] for f,cs in cnt.items() for c in cs); print(g)
print({f:len(c) for f,c in cnt.items()})
