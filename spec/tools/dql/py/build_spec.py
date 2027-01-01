import json,re,sys,glob,os,subprocess
HERE=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(os.path.dirname(HERE))
for _p in (HERE,_TOOLS_DIR):
    if _p not in sys.path: sys.path.insert(0,_p)
from common import DEFAULT_CASES_DIR,offline_go_env
from dqltext import *
from cases import TABLES
R=os.environ.get('DQL_GO_HARNESS',os.path.abspath(os.path.join(HERE,'..')))+'/'; O=os.path.dirname(os.environ.get('CASE_OUT_DIR',str(DEFAULT_CASES_DIR)))+'/'
D={os.path.basename(f)[:-5]:json.load(open(f)) for f in glob.glob(O+'cases/dql/*.json')}
def cell(v):
    if v is None: return '`null`'
    if isinstance(v,(dict,list,bool)): return '`'+json.dumps(v,ensure_ascii=False)+'`'
    if isinstance(v,str): return v if v else '`""`'
    if isinstance(v,float): return repr(round(v,6)) if not v.is_integer() else str(int(v))
    return str(v)
def table(cols,rows): return '| '+' | '.join(f'`{c}`' if c else '`""`' for c in cols)+' |\n|'+'---|'*len(cols)+'\n'+'\n'.join('| '+' | '.join(cell(r.get(c)) for c in cols)+' |' for r in rows)
def snake(s): return re.sub('(?<!^)([A-Z])',r'_\1',s).lower()
def case(m):
    st,name=m[1].split('/',1); c=[c for c in D[snake(st)]['cases'] if c['name']==name]; assert c,m[1]
    c=c[0]; rows=c['expect']['rows']; last=c['document']['pipe'][-1]
    cols=[]
    if last['op']=='project' and 'select' in last: cols=[x.get('as') or x['field'] if isinstance(x,dict) else x for x in last['select']]
    for r in rows:
        for k in r:
            if k not in cols: cols.append(k)
    src=c['document']['from']; src=TABLES[src if isinstance(src,str) else src.get('dataset','x')]['columns'] if (src if isinstance(src,str) else src.get('dataset','x')) in TABLES else []
    if not(last['op']=='project'): cols=[x[0] for x in src if x[0] in cols]+[k for k in cols if k not in [x[0] for x in src]]
    used.add(m[1]); return '```dql\n'+c['text'].strip()+'\n```\n\n'+table(cols,rows)
used=set()
t='\n'.join(open(R+f'tmpl/{i}.md').read().rstrip('\n')+'\n' for i in ('1','2','2b','3','4','5','6'))
t=re.sub(r'@@case (.*?)@@',case,t)
t=re.sub(r'@@table (\w+)@@',lambda m:f'**`{m[1]}`**\n\n'+table([c[0] for c in TABLES[m[1]]['columns']],[dict(zip([c[0] for c in TABLES[m[1]]['columns']],r)) for r in TABLES[m[1]]['rows']]),t)
import random
lw=lambda s:s
canon='limit orderBy partitionBy keepEmpty onError groupBy'.split()
t=t.replace('@@reserved@@',', '.join(f'`{w}`' for w in sorted(RESERVED)))
tot=sum(len(d['cases']) for d in D.values()); t=t.replace('@@total@@',str(tot))
def files():
    o='| File | Cases | Go the same | Go differs | Go skips |\n|---|---|---|---|---|\n'; s=[0]*4
    for f in sorted(D):
        g=[c['go'] for c in D[f]['cases']]; v=[len(g)]+[g.count(x) for x in('same','differs','skip')]; s=[a+b for a,b in zip(s,v)]
        o+=f'| `{f}.json` | '+' | '.join(map(str,v))+' |\n'
    return o+'| **All** | '+' | '.join(f'**{x}**' for x in s)+' |'
t=t.replace('@@files@@',files())
bad=[]
if '\u2014' in t or '\u2013' in t: bad.append('dash')
if re.search('clau'+'de|anthropic|openai|chatgpt',t,re.I): bad.append('name')
if '@@' in t: bad.append('left '+t[t.index('@@'):][:60])
# every example
for m in re.finditer(r'```dql\n(.*?)\n```(\n\n```json\n(.*?)\n```)?',t,re.S):
    try:
        d=norm(parse(m[1]))
        if m[3] and norm(json.loads(m[3]))!=d: bad.append('doc '+m[1])
    except Err as e: bad.append(f'{e} {m[1]}')
for m in re.finditer(r'```json\n(.*?)\n```',t,re.S): json.loads(m[1])
# text forms named in the step sections
STEPWORDS={k for k in STEPS}
n=0
for sec in re.split(r'\n(?=###+ )',t):
    for m in re.finditer(r'\*\*Text:\*\*(.*?)(?=\n\*\*|\n\n|$)',sec,re.S):
        for q in re.finditer(r'(`+)(.+?)(?<!`)\1(?!`)',m[1],re.S):
            x=q[2].strip()
            w=x.split()[0].lower() if x.split() else ''
            if w in STEPWORDS or w=='source':
                if x in('where condition',): continue
                y=x if w=='source' else ('insert' if w in('rows',) else 'source')+' t | '+x
                n+=1
                try: parse(y)
                except Err as e: bad.append(f'form {x} -> {e}')
    for m in re.finditer(r'\*\*Document[^*]*\*\*(.*?)(?=\n\*\*Text|\*\*Text)',sec,re.S): pass
heads={re.sub(r'[^\w\- ]','',h.lower().replace('`','')).strip().replace(' ','-') for h in re.findall(r'^#+ (.*)$',t,re.M)}
hl=[re.sub(r'[^\w\- ]','',h.lower().replace('`','')).strip().replace(' ','-') for h in re.findall(r'^#+ (.*)$',t,re.M)]
for a in re.findall(r'\]\(#([^)]+)\)',t):
    b=re.sub(r'-\d+$','',a)
    if a not in heads and not (b in heads and hl.count(b)>int(a[len(b)+1:] or 0)): bad.append('link '+a)
dt=open(O+'dtl.md').read(); dh={re.sub(r'[^\w\- ]','',h.lower().replace('`','')).strip().replace(' ','-') for h in re.findall(r'^#+ (.*)$',dt,re.M)}
for a in re.findall(r'\]\(dtl\.md#([^)]+)\)',t):
    if a not in dh: bad.append('dtl link '+a)
ops=subprocess.run([R+'h/h','ops'],capture_output=True,text=True,env=offline_go_env()).stdout.split('\n')[1].split()
for o in ops+['asOf','match','near','walk','with','join','set','rows','returning']:
    if not re.search(rf'^####? .*`{o}`',t,re.M): bad.append('no section '+o)
kinds=set()
for d in D.values():
    for c in d['cases']:
        for e in (c.get('error'),c['expect'].get('error') if 'expect' in c else None,c.get('lotaki',{}).get('error')): kinds.add(e)
for k in kinds-{None}:
    if not re.search(rf'^\| .*`{k}`.*\| LK',t,re.M) and k not in dt: bad.append('kind '+k)
for k in set(re.findall(r'`([a-z]+(?:_[a-z]+)+)`',t)):
    pass
# tables: same number of cells
for blk in re.findall(r'(?:^\|.*\n)+',re.sub(r'```.*?```','',t,flags=re.S),re.M):
    c={len(re.findall(r'(?<!\\)\|',l)) for l in blk.strip().split('\n')}
    if len(c)>1: bad.append('table '+blk[:80]+str(c))
open(O+'dql.md','w').write(t)
print('lines',t.count('\n'),'words',len(t.split()),'forms',n,'examples',len(re.findall('```dql',t)),'cases',tot); print('\n'.join(bad))
