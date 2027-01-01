import json,subprocess,os,sys,math
_PY_DIR=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(os.path.dirname(_PY_DIR))
for _p in (_PY_DIR,_TOOLS_DIR):
    if _p not in sys.path: sys.path.insert(0,_p)
from common import offline_go_env
from dqltext import *
from cases import C,TABLES
ROOT=os.environ.get('DQL_GO_HARNESS',os.path.abspath(os.path.join(_PY_DIR,'..')))+'/'
def tabs(q,t):
    need=[k for k in TABLES if k in json.dumps(q or '')+(t or '')]
    return {k:{'columns':[{'name':a,'type':b} for a,b in TABLES[k]['columns']],'rows':[dict(zip([x[0] for x in TABLES[k]['columns']],r)) for r in TABLES[k]['rows']]} for k in need}
def clean(rows): return [{k:v for k,v in r.items() if v is not None} for r in rows]
def close(a,b):
    if isinstance(a,bool) or isinstance(b,bool): return a is b
    if isinstance(a,(int,float)) and isinstance(b,(int,float)): return a==b or math.isclose(a,b,rel_tol=1e-9)
    if isinstance(a,dict) and isinstance(b,dict): return a.keys()==b.keys() and all(close(a[k],b[k]) for k in a)
    if isinstance(a,list) and isinstance(b,list): return len(a)==len(b) and all(map(close,a,b))
    return a==b
def same(a,b,ordered=True):
    a,b=clean(a),clean(b)
    if not ordered: a,b=(sorted(x,key=lambda r:json.dumps(r,sort_keys=True)) for x in (a,b))
    return close(a,b)
inp=[{k:v for k,v in (('text',c['text'] or ''),('doc',c['doc']),('tables',tabs(c['doc'],c['text']))) if v is not None} for c in C]
open(ROOT+'in.json','w').write(json.dumps(inp))
p=subprocess.run([ROOT+'h/h','gen',ROOT+'in.json',ROOT+'out.json'],capture_output=True,text=True,env=offline_go_env()); 
if p.returncode: print(p.stderr[:3000],file=sys.stderr); sys.exit(1)
G=json.load(open(ROOT+'out.json')); bad=0; out=[]
def say(c,*m):
    global bad; bad+=1; print(c['step'],'/',c['name'],':',*m)
for c,g in zip(C,G):
    o={'name':c['name'],'kind':c['kind']}; ordered=c.get('ordered',True); sq,me=g['sql'],g['mem']
    text=c['text']; doc=c['doc']; classic=doc is not None and doc.get('mode')!='pipe'
    # text and document, both ways
    if text is not None:
        try: d=parse(text); perr=None
        except Err as e: d=None; perr=e
        if d:
            nd=norm(d)
            if parse(write(nd))!=nd: say(c,'round trip')
            if 'text_doc' in g and norm(g['text_doc'])!=nd: say(c,'document differs from Go',norm(g['text_doc']),nd)
            if 'text_doc' not in g and c.get('go')!='skip' and not c.get('error'): say(c,'Go cannot read the text',g.get('text_err'))
            doc=nd
        elif perr.kind!=c.get('error'): say(c,'reader says',perr,'wanted',c.get('error'))
        if perr: o['stops_at']='reading'
    elif not classic and c.get('error') and not c.get('new_text'): o['stops_at']='reading'
    elif not classic:
        try:
            nd=norm(doc); text=write(nd)
            if parse(text)!=nd: say(c,'round trip',text)
        except Exception as e:
            text=None
            if not c.get('error'): say(c,'no text',repr(e))
            else: o['stops_at']='reading'
    if text is not None: o['text']=text
    if doc is not None: o['document']=doc
    o['tables']=sorted(inp[len(out)]['tables'])
    if c.get('host'): o['host']=True
    if not ordered: o['ordered']=False
    ge=lambda x:{'error':x['err']} if 'err' in x else {'rows':x['rows']}
    if c.get('go')=='skip':
        o['go']='skip'; exp={'error':c['error']} if 'error' in c else {'rows':c['want']}
    elif 'error' in c:
        exp={'error':c['error']}
        a,b='err' in sq,'err' in me
        o['go']='same' if a and b else 'differs'
        if c.get('why') is None and o['go']!='same': c['why']='Go accepts it.' if not a and not b else 'Go refuses it in only one of its two ways to run it.'
    elif 'want' in c:
        exp={'rows':c['want']}
        a='rows' in sq and same(sq['rows'],c['want'],ordered); b='rows' in me and same(me['rows'],c['want'],ordered)
        o['go']='same' if a and b else 'differs'
        if a and b: say(c,'marked as different but Go agrees')
    else:
        if 'err' in sq and 'err' in me: say(c,'Go fails',sq,me); continue
        eq='rows' in sq and 'rows' in me and same(sq['rows'],me['rows'],ordered)
        if eq:
            if 'follow' in c: say(c,'follow not needed')
            exp={'rows':me['rows']}; o['go']='same'
        elif 'follow' not in c: say(c,'Go disagrees with itself',json.dumps(sq)[:300],json.dumps(me)[:300]); continue
        else:
            exp={'rows':(sq if c['follow']=='sql' else me).get('rows')}; o['go']='differs'
            c['why']=c.get('why') or ('Follows the SQL that Go writes.' if c['follow']=='sql' else 'Follows the order of the steps, as Go does in memory.')
    o['expect']=exp
    if 'lotaki_error' in c: o['lotaki']={'error':c['lotaki_error']}
    if o['go']=='differs': o['go_in_memory']=ge(me); o['go_through_sql']=ge(sq)
    if c.get('why') and o['go']!='same': o['why']=c['why']
    if o['go']=='same' and 'error' in exp: o['go_says']=me.get('err') or sq.get('err')
    out.append(o); c['_o']=o
print('problems',bad,'cases',len(out),'of',len(C))
if bad:
    print(f'{bad} problems',file=sys.stderr)
    raise SystemExit(1)
json.dump([[c['step'],c['_o']] for c in C if '_o' in c],open(ROOT+'cases.out.json','w'),ensure_ascii=False)
