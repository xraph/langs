import random
from dqltext import *
import sys
R=random.Random(int(sys.argv[1]) if len(sys.argv)>1 else 7)
N=['a','b_c','kg.x','geo::f','select','AND','not','a b','1x','q"t','it\'s','back`tick','ünï','x\\y','tab\there','','$x','to','*','expr','json','from','a:','end']
def nm(): 
    n=R.choice(N); return n or 'e'
def nms(k=3): return R.sample([n for n in N if n],R.randint(1,k))
S=['','x','a|b','it"s','it\'s','a\\','\\n','l\nm','$x','$5 off','{"a":1}','é','`q`','--c','true','\x01','"','tail\\"']
def txt():
    s=R.choice(S); return {'$text':s} if PARAM.match(s) and R.random()<.5 else s
def val(o=True):
    c=R.randint(0,8)
    return [None,True,False,R.randint(-9,9),R.choice([1.5,-0.25,1e-20,1e300,2.0]),txt(),'$p',txt(),{'k':[1,'x']} if o else 3][c]
def ex(): return R.choice(['a + 1','split(u, "/")[2]','a `b`','``','x | y','(((',' lead'])
def cond(d=0):
    c=R.randint(0,9)
    if d<3 and c<2: return {R.choice(['and','or']):[cond(d+1) for _ in range(R.randint(2,3))]}
    if d<3 and c==2: return {'not':cond(d+1)}
    if c==3: return {'expr':ex()}
    o=R.choice(list(CMP)+list(WORDOPS)); r={'field':nm(),'op':o}
    if o in('in','not_in'): r['value']=R.choice(['$p',[val() for _ in range(R.randint(0,3))]])
    elif o=='between': r['value']=[val(),val()]
    elif o not in('is_null','is_not_null'): r['value']=val()
    return r
def order():
    o=[]
    for _ in range(R.randint(1,2)):
        k={'expr':ex()} if R.random()<.3 else {'field':nm()}
        k['dir']=R.choice(['asc','desc'])
        if R.random()<.3:k['nulls']=R.choice(['first','last'])
        o.append(k)
    return o
def opt(d,**kw):
    for k,f in kw.items():
        if R.random()<.5: d[k]=f()
    return d
T=lambda:True
n=lambda:R.choice([R.randint(0,9),'$k'])
def obj(): return {'a':R.choice(S),'b':[1,{'c':'}'}]}
def pipe(d): return [stage(d+1) for _ in range(R.randint(0,2))]
def pipe1(d): return [stage(d+1) for _ in range(R.randint(1,2))]
def side(d): return opt(d,**{'as':nm,'select':nms,'where':cond,'limit':n})
def agg():
    c=R.randint(0,5); a={'as':nm()}
    if c==0: a.update(fn='EXPR',expr=ex())
    elif c==1: a.update(fn='COUNT',field='*')
    elif c==2: a.update(fn='PERCENTILE',field=nm(),args=[90])
    elif c==3: a.update(fn='STRING_AGG',field=nm(),args=['-'])
    elif c==4: a.update(fn='SUMIF',field=nm(),expr=ex())
    else: a.update(fn='COUNTIF',expr=ex())
    return a
def few(f): return [f() for _ in range(R.randint(1,3))]
def bud(): return opt({'rows':5},bytes=n,ms=n)
G={
'filter':lambda d:{'where':cond()},
'project':lambda d:R.choice([{'drop':nms()},{'select':few(lambda:R.choice([{'field':nm()},{'field':nm(),'as':nm()},{'expr':ex(),'as':nm()},{'field':'*'}]))}]),
'rename':lambda d:{'map':dict(zip(nms(),['p','q','r r']))},'drop':lambda d:{'columns':nms()},
'compute':lambda d:R.choice([{'as':nm(),'expr':ex()},{'as':nm(),'kind':'formula','formula':ex()}]),
'sheet':lambda d:opt({'formulas':few(lambda:{'as':nm(),R.choice(['expr','reduce']):ex()})},onError=lambda:R.choice(['fail','null']),columnBudgetBytes=lambda:R.randint(1,9)),
'transform':lambda d:opt({'compute':few(lambda:R.choice([{'as':nm(),'expr':ex()},{'as':nm(),'from':nm()}]))},drop=nms,replace=T),
'cast':lambda d:{'casts':few(lambda:opt({'field':nm(),'to':R.choice(['int','bool','timestamp'])},onError=lambda:R.choice(['null','skip','fail'])))},
'dropNulls':lambda d:opt({},columns=nms,any=lambda:R.random()<.5),
'fillNulls':lambda d:opt(R.choice([{'method':'value','value':val()},{'method':'zero'},{'method':'lastValue'}]),columns=nms,partitionBy=nms,orderBy=order),
'flatten':lambda d:opt({'field':nm()},**{'as':nm,'indexAs':nm,'preserveEmpty':T}),
'unnestObject':lambda d:opt({'field':nm()},prefix=nm,drop=T),'nest':lambda d:opt({'by':nms(),'into':nm()},include=nms),
'pivot':lambda d:opt({'columnKey':nm(),'valueField':nm()},aggregate=lambda:'sum',rowKeys=nms,fillValue=lambda:R.choice([0,'x']),prefix=nm),
'unpivot':lambda d:opt({'nameAs':nm(),'valueAs':nm()},valueCols=nms,idCols=nms),'distinct':lambda d:opt({},by=nms),
'dedupe':lambda d:opt({'by':nms()},keep=lambda:'last',orderBy=order),
'sample':lambda d:opt(R.choice([{'n':n()},{'ratio':0.5}]),seed=n,method=lambda:'systematic'),
'assert':lambda d:opt({'expr':ex()},scope=lambda:'overall',message=txt),
'timeBucket':lambda d:opt({'field':nm(),'interval':'1h','as':nm()},tz=lambda:'Europe/Oslo',origin=lambda:'$o'),
'gapfill':lambda d:opt({'field':nm(),'interval':'1h'},start=txt,end=txt,groupBy=nms,carry=nms)|R.choice([{},{'method':'zero'},{'method':'value','value':val()}]),
'sort':lambda d:{'by':order()},'limit':lambda d:{'n':n()},'skip':lambda d:{'n':n()},
'topPerGroup':lambda d:opt({'n':n(),'by':order()},partitionBy=nms),'groupBy':lambda d:{'keys':nms()},
'aggregate':lambda d:opt({'aggs':few(agg)},keys=nms),
'histogram':lambda d:opt({'field':nm(),'bins':n()},min=lambda:-1.5,max=n,asCount=nm,asStart=nm,asEnd=nm),
'window':lambda d:opt({'fn':'lag','field':nm(),'as':nm()},offset=n,default=lambda:R.choice([0,'x','$p']),partitionBy=nms,orderBy=order),
'lookup':lambda d:side(opt({'dataset':nm(),'on':{'left':nm(),'right':nm()}},mode=lambda:'inner',cacheTtlMs=n)),
'join':lambda d:side({'type':'full','dataset':nm(),'on':{'left':nm(),'right':nm()}}),
'asofJoin':lambda d:side(opt({'dataset':nm(),'leftTime':nm(),'rightTime':nm()}|R.choice([{},{'leftKey':nm(),'rightKey':nm()}]),direction=lambda:'nearest',tolerance=lambda:'5m')),
'crossJoin':lambda d:side({'dataset':nm()}),
'intersect':lambda d:opt({'sources':[{'pipe':pipe(d)},{'pipe':pipe(d)}]},by=nms),'except':lambda d:opt({'left':{'pipe':pipe(d)},'right':{'pipe':pipe(d)}},by=nms),
'merge':lambda d:{'sources':few(lambda:{'pipe':pipe1(d)})},'branch':lambda d:opt({'when':ex(),'then':pipe1(d)},**{'else':lambda:pipe(d)}),
'tap':lambda d:opt({},label=nm),'callFunction':lambda d:opt({'name':nm()},mode=lambda:'batch',pure=T,args=obj,literalArgs=T,**{'as':nm}),
'callApp':lambda d:opt({'appId':'a.b'},method=nm,payload=obj,capability=nm,batch=lambda:False,dataset=nm),'algo':lambda d:opt({'name':nm()},params=obj),
'asOf':lambda d:{'at':R.choice(['$t','2026-01-01T00:00:00Z'])},'match':lambda d:opt({'columns':nms(),'for':txt()},**{'as':nm}),
'near':lambda d:opt({'field':nm(),'to':R.choice([txt(),[0.5,1],{'lat':59.5,'lon':-18.25}])},within=n,**{'as':nm}),
'walk':lambda d:opt({'links':nms()}|R.choice([{},{'depth':3},{'depthFrom':1,'depth':3}]),start=lambda:{'table':nm(),'ids':[val(False)]},direction=lambda:'both',to=nm,rule=nm,path=T,budget=bud,**{'as':nm}),
'with':lambda d:opt(side({'link':nm()}),orderBy=order),
'set':lambda d:{'set':{k:R.choice([{'expr':ex()},val(False),{'$json':{'a':1}}]) for k in nms()}},
'rows':lambda d:{'rows':R.choice(['$rows',[{'a':1}]])},'returning':lambda d:{'columns':R.choice([['*'],nms()])},
}
def stage(d=0):
    ops=[o for o in G if d<3 or o not in('intersect','except','merge','branch')]
    o=R.choice(ops); r={'op':o}
    if R.random()<.1: r['id']='s1'
    if R.random()<.1: r['from']='s0'
    r.update(G[o](d)); return r
def head():
    q={'mode':'pipe'}
    if R.random()<.3:q['params']=[opt({'name':'p','type':'int64'},required=T,default=lambda:val(False),description=txt)]
    if R.random()<.3:q['parameters']={nm():val(False),'l':[1,'x']}
    if R.random()<.2:q['viz']={'type':'chart','config':obj()}
    if R.random()<.2:q['projectId']='p-1'
    if R.random()<.2:q['expand']=['a']
    q['from']=R.choice([{'dataset':nm()},{'call':'kg.rel','args':['$id'],'named':{'depth':2}},{'walk':'asset','start':['a-1'],'links':nms(),'depth':2}])
    w=R.choice([None]*4+['update','delete','insert','upsert'])
    if w:
        q['write']=w; q['from']={'dataset':nm()}
        if w=='upsert':q['on']=nms()
        if w in('update','delete') and R.random()<.5:q['all']=True
    q['pipe']=[stage() for _ in range(R.randint(0,5))]
    return q
if __name__=='__main__':
    seen=set();bad=0
    for i in range(60000):
        q=norm(head())
        try:
            w=write(q); p=parse(w); ok=p==q and write(p)==w
        except Err as e: ok=False; p=e
        if not ok:
            bad+=1
            if bad<6: print(json.dumps(q,ensure_ascii=False),'\n',w,'\n',p if isinstance(p,Err) else json.dumps(p,ensure_ascii=False),'\n')
        for s in q['pipe']: seen.add(s['op'])
    print('bad',bad,'steps',len(seen), sorted(set(G)-seen), len(W))
