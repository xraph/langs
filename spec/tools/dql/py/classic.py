import json,subprocess,random,os,sys
_PY_DIR=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(os.path.dirname(_PY_DIR))
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import offline_go_env
from dqltext import *
from cases import TABLES
ROOT=os.environ.get('DQL_GO_HARNESS',os.path.abspath(os.path.join(_PY_DIR,'..')))+'/'
def cols(w):
    if 'field' in w: return {w['field']}
    return set().union(*(cols(x) for k in('and','or') for x in w.get(k,[])),cols(w['not']) if 'not' in w else set())
def hasexpr(w): return 'expr' in w or any(hasexpr(x) for k in('and','or') for x in w.get(k,[])) or ('not' in w and hasexpr(w['not']))
def to_pipe(q):
    out={'mode':'pipe'}; p=[]
    for k in('projectId','parameters','params','viz','expand','withFormulas','withFunctions','omit_pipe_stats'):
        if k in q: out[k]=q[k]
    out['from']=q['from'] if isinstance(q['from'],dict) else {'dataset':q['from']}
    for j in q.get('join',[]):
        t=(j.get('type') or 'inner').lower()
        s={'op':'crossJoin','dataset':j['dataset']} if t=='cross' else {'op':'join','type':t,'dataset':j['dataset'],'on':j['on']}
        p.append(s)
    w=norm_where(q['where']) if 'where' in q else None; comp=[c['name'] for c in q.get('computed',[])]
    late=w and (hasexpr(w) or cols(w)&set(comp))
    if w and not late: p.append({'op':'filter','where':w})
    for c in q.get('computed',[]): p.append({'op':'compute','as':c['name'],'expr':c['expr']})
    if late: p.append({'op':'filter','where':w})
    agg=q.get('aggregate')
    if agg:
        p.append(dict({'op':'aggregate','aggs':agg},**({'keys':q['groupBy']} if q.get('groupBy') else {})))
        if 'having' in q: p.append({'op':'filter','where':q['having']})
    if q.get('orderBy'): p.append({'op':'sort','by':q['orderBy']})
    if q.get('offset'): p.append({'op':'skip','n':q['offset']})
    p.append({'op':'limit','n':q.get('limit',100)})
    if q.get('select') and not agg:
        s=[{'field':x} if isinstance(x,str) else x for x in q['select']]
        have={x.get('as') or x.get('field') for x in s}; s+=[{'field':c} for c in comp if c not in have]
        p.append({'op':'project','select':s})
    out['pipe']=p; return norm(out)
if __name__=='__main__':
    R=random.Random(3); A='asset'
    f=lambda:R.choice(['id','price','site','weight'])
    def wh(d=0,num=('id','price')):
        r=R.random()
        if d<2 and r<.35: return {R.choice(['and','or']):[wh(d+1,num),wh(d+1,num)]}
        if r<.5: return {'field':R.choice(num),'op':R.choice(['is_null','is_not_null'])}
        return {'field':R.choice(num),'op':R.choice(['==','!=','>','<','>=','<=']),'value':R.choice([1,2,3,5,10])}
    docs=[]
    for i in range(1500):
        q={'from':A}
        if R.random()<.6:q['where']=wh()
        if R.random()<.3:q['computed']=[{'name':'d','expr':'id * 2'}]
        if 'where' in q and R.random()<.15:q['where']={'expr':'id > 1'}
        if R.random()<.4:
            q['aggregate']=[{'fn':'COUNT','as':'c'},{'fn':R.choice(['MIN','MAX','AVG','COUNT']),'field':'price','as':'x'}]
            if R.random()<.7:q['groupBy']=[R.choice(['site','price'])]
            if R.random()<.4:q['having']=wh(1,('c','x'))
            q['orderBy']=[{'field':R.choice(['c','x']),'dir':R.choice(['asc','desc'])}]
            q.pop('computed',0)
        else:
            if R.random()<.7:q['select']=R.sample(['id','price','site','weight'],2)
            q['orderBy']=[{'field':'id','dir':R.choice(['asc','desc'])}]
        if R.random()<.5 and not q.get('groupBy'):q['limit']=R.randint(1,4)
        if R.random()<.3 and not q.get('groupBy') and not q.get('aggregate'):q['offset']=R.randint(1,2)
        docs.append(q)
    T={k:{'columns':[{'name':a,'type':b} for a,b in TABLES[k]['columns']],'rows':[dict(zip([x[0] for x in TABLES[k]['columns']],r)) for r in TABLES[k]['rows']]} for k in ('asset',)}
    inp=[x for q in docs for x in ({'doc':q,'tables':T},{'doc':to_pipe(q),'tables':T})]
    json.dump(inp,open(ROOT+'c.json','w')); subprocess.run([ROOT+'h/h','gen',ROOT+'c.json',ROOT+'c.out.json'],check=True,env=offline_go_env())
    G=json.load(open(ROOT+'c.out.json')); bad=0
    key=lambda rs:sorted(json.dumps({k:v for k,v in r.items() if v is not None},sort_keys=True) for r in rs)
    for i,q in enumerate(docs):
        a,b=G[2*i]['sql'],G[2*i+1]['mem']
        gb=q.get('groupBy'); ok=('err' in a)==('err' in b) and ('err' in a or key(a['rows'])==key(b['rows']) and (gb or [r.get('id') for r in a['rows']]==[r.get('id') for r in b['rows']]))
        if not ok:
            bad+=1
            if bad<5: print(json.dumps(q),'\n  classic',json.dumps(a)[:300],'\n  pipe',json.dumps(b)[:300])
    print('compared',len(docs),'different',bad)
