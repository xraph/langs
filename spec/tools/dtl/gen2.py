import json,itertools,subprocess,os,sys
_DTL_DIR=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(_DTL_DIR)
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import DEFAULT_CASES_DIR,offline_go_env,write_canonical_case_file
HERE=os.environ.get('DTL_GO_HARNESS',_DTL_DIR)
OUT=os.path.join(os.environ.get('CASE_OUT_DIR',str(DEFAULT_CASES_DIR)),'dtl')
RUN_BIN=os.environ.get('DTL_RUN_BIN',os.path.join(HERE,'run160'))
STATS_PATH=os.environ.get('DTL_STATS_PATH',os.path.join(HERE,'stats.json'))
U={'$unknown':'missing_fact'}
def isu(v): return isinstance(v,dict) and '$unknown' in v
B={'yes':True,'no':False,'unknown':U}; NB={'yes':True,'no':False}
cs=[]
def add(name,source,facts,ans,**k): cs.append(dict(name=name,source=source,facts=facts,answer=ans,**k))
def AND(a,b): return 'no' if 'no' in(a,b) else 'unknown' if 'unknown' in(a,b) else 'yes'
def OR(a,b): return 'yes' if 'yes' in(a,b) else 'unknown' if 'unknown' in(a,b) else 'no'
NOT={'yes':'no','no':'yes','unknown':'unknown'}
for a in B:
    add('not '+a,'not a',{'a':B[a]},NOT[a]); add('! '+a,'!a',{'a':B[a]},NOT[a])
    for b in B:
        add(f'{a} and {b}','a and b',{'a':B[a],'b':B[b]},AND(a,b)); add(f'{a} or {b}','a or b',{'a':B[a],'b':B[b]},OR(a,b))
        add(f'not ({a} and {b})','not (a and b)',{'a':B[a],'b':B[b]},NOT[AND(a,b)])
        add(f'{a} ?? {b}','a ?? b',{'a':B[a],'b':B[b]},a)
        for c in B: add(f'if {a} then {b} else {c}','if a then b else c',{'a':B[a],'b':B[b],'c':B[c]},'unknown' if a=='unknown' else b if a=='yes' else c)
    add(f'empty ?? {a}','a ?? b',{'a':None,'b':B[a]},a)
    add(f'if {a} then yes','if a then true',{'a':B[a]},{'yes':'yes','no':'no','unknown':'unknown'}[a])
ops={'==':lambda a,b:a==b,'!=':lambda a,b:a!=b,'<':lambda a,b:a<b,'<=':lambda a,b:a<=b,'>':lambda a,b:a>b,'>=':lambda a,b:a>=b}
for o,f in ops.items():
    add(f'1 {o} 2',f'x {o} y',{'x':1,'y':2},'yes' if f(1,2) else 'no'); add(f'1 {o} 1',f'x {o} y',{'x':1,'y':1},'yes' if f(1,1) else 'no')
    add(f'unknown {o} 1',f'x {o} y',{'x':U,'y':1},'unknown'); add(f'1 {o} unknown',f'x {o} y',{'x':1,'y':U},'unknown'); add(f'unknown {o} unknown',f'x {o} y',{'x':U,'y':U},'unknown'); add(f'the same unknown {o} itself',f'x {o} x',{'x':U},'unknown')
    if o in('==','!='):
        add(f'empty {o} empty',f'x {o} y',{'x':None,'y':None},'yes' if o=='==' else 'no'); add(f'empty {o} 1',f'x {o} y',{'x':None,'y':1},'no' if o=='==' else 'yes'); add(f'unknown {o} empty',f'x {o} null',{'x':U},'unknown')
    else: add(f'empty {o} 1 is an error, so unknown',f'x {o} y',{'x':None,'y':1},'unknown')
E={'match':1,'other':2,'unknown':U}
for a in E:
    for b in E: add(f'in [{a}, {b}]','x in [a, b]',{'x':1,'a':E[a],'b':E[b]},'yes' if 'match' in(a,b) else 'unknown' if 'unknown' in(a,b) else 'no')
    add(f'unknown in [{a}]','x in [a]',{'x':U,'a':E[a]},'unknown')
for n,s,f,a in [('in unknown list','x in xs',{'x':1,'xs':U},'unknown'),('unknown in empty list','x in xs',{'x':U,'xs':[]},'unknown'),('in empty list','x in xs',{'x':1,'xs':[]},'no'),('in empty value','x in xs',{'x':1,'xs':None},'no'),('not (in unknown list)','not (x in xs)',{'x':1,'xs':U},'unknown'),('key in object','"a" in o',{'o':{'a':U}},'yes'),
 ('match hit before an unknown pattern','match x: when 1 => true when y => false when _ => false',{'x':1,'y':U},'yes'),('match reaches an unknown pattern','match x: when y => true when _ => true',{'x':1,'y':U},'unknown'),('match on an unknown','match x: when 1 => true when _ => true',{'x':U},'unknown'),('match on an unknown, first arm _','match x: when _ => true',{'x':U},'unknown'),('match picks an unknown result','match x: when 1 => y when _ => false',{'x':1,'y':U},'unknown'),('match skips an unknown result','match x: when 2 => y when _ => false',{'x':1,'y':U},'no'),
 ('is_null of unknown','is_null(x)',{'x':U},'unknown'),('is_null of empty','is_null(x)',{'x':None},'yes'),('is_blank of unknown','is_blank(x)',{'x':U},'unknown'),('function of unknown','len(x) > 0',{'x':U},'unknown'),('text with unknown','"{x}" == ""',{'x':U},'unknown'),('sum with unknown','x + 1 > 0',{'x':U},'unknown'),('coalesce function','coalesce(1, x) == 1',{'x':U},'unknown'),
 ('field that is known beside one that is not','p.a == 1',{'p':{'a':1,'b':U}},'yes'),('field that is not known','p.b == 1',{'p':{'a':1,'b':U}},'unknown'),('optional field that is not known','p?.b == 1',{'p':{'a':1,'b':U}},'unknown'),('object holding an unknown','p == p',{'p':{'a':1,'b':U}},'unknown'),('list holding an unknown, known entry','xs[0] == 1',{'xs':[1,U]},'yes'),('list holding an unknown, its length','len(xs) == 2',{'xs':[1,U]},'unknown'),
 ('some with a yes','some(xs, x => x == 1)',{'xs':[U,1]},'yes'),('some without a yes','some(xs, x => x == 1)',{'xs':[U,2]},'unknown'),('some all no','some(xs, x => x == 1)',{'xs':[2,3]},'no'),('every with a no','every(xs, x => x == 1)',{'xs':[U,2]},'no'),('every without a no','every(xs, x => x == 1)',{'xs':[U,1]},'unknown'),('some of unknown list','some(xs, x => true)',{'xs':U},'unknown'),('filter with an unknown test','len(filter(xs, x => x == 1)) == 1',{'xs':[U,1]},'unknown'),
 ('try does not catch an unknown','try x catch true',{'x':U},'unknown'),('try without catch does not turn it into empty','(try x) == null',{'x':U},'unknown'),('try catches an error','try (1 / 0 > 1) catch true',{},'yes'),('try around an or','try (1 / 0 > 1 or a) catch false',{'a':True},'no'),
 ('error','1 / 0 > 1',{},'unknown'),('not error','not (1 / 0 > 1)',{},'unknown'),('error or yes','1 / 0 > 1 or a',{'a':True},'yes'),('yes or error','a or 1 / 0 > 1',{'a':True},'yes'),('error or no','1 / 0 > 1 or a',{'a':False},'unknown'),('error and no','1 / 0 > 1 and a',{'a':False},'no'),('error and yes','1 / 0 > 1 and a',{'a':True},'unknown'),('raise','raise "x"',{},'unknown'),('error ?? yes','(1 / 0 > 1) ?? true',{},'unknown'),
 ('not blocked, fact missing','not person.blocked',{'person':{'blocked':U}},'unknown'),('level default does not hide a missing fact','(person.level ?? 0) < 5',{'person':{'level':U}},'unknown'),('level default for an empty column','(level ?? 0) < 5',{'level':None},'yes'),('site differs from empty','site != "A"',{'site':None},'yes'),('empty site on both sides','site == person.site',{'site':None,'person':{'site':None}},'yes'),
 ('let carries an unknown','let y = x in y == 1',{'x':U},'unknown'),('unused unknown','let y = x in true',{'x':U},'yes')]: add(n,s,f,a)
L='let abs = (m => if m <= 0 then true else abs(m - 1)) in abs(5000)'
add('limit stops the whole rule',f'({L}) or a',{'a':True},'unknown'); add('limit not reached',f'a or ({L})',{'a':True},'yes')
for r in cs: r['only']='lotaki'
rules=[]
for al in ([],['yes'],['no'],['unknown'],['no','yes'],['unknown','yes'],['no','unknown']):
    for rq in ([],['yes'],['no'],['unknown'],['yes','yes'],['yes','no'],['yes','unknown']):
        rules.append({'name':f'allow {al or "none"} require {rq or "none"}'.replace("'",'').replace('[','').replace(']',''),'allow':al,'require':rq,'open':'yes' in al and all(x=='yes' for x in rq),'only':'lotaki'})
# ---- check against Go: whatever is put in place of an unknown, Go must not contradict a yes or a no
POOL=[True,False,None,1,2,'x',[1]]
def holes(v,p=()):
    if isu(v): yield p
    elif isinstance(v,dict):
        for k in v: yield from holes(v[k],p+(k,))
    elif isinstance(v,list):
        for i,x in enumerate(v): yield from holes(x,p+(i,))
def put(v,h,x):
    v=json.loads(json.dumps(v)); t=v
    for k in h[:-1]: t=t[k]
    t[h[-1]]=x; return v
tests=[];own=[]
for c in cs:
    hs=list(holes(c['facts']))
    for combo in itertools.product(POOL,repeat=len(hs)):
        f=c['facts']
        for h,x in zip(hs,combo): f=put(f,h,x)
        tests.append({'source':c['source'],'input':f}); own.append(c)
p=subprocess.run([RUN_BIN],input='\n'.join(map(json.dumps,tests))+'\n',capture_output=True,text=True,env=offline_go_env())
if p.returncode:
    print(p.stderr[:3000],file=sys.stderr)
    raise SystemExit(1)
res=[json.loads(l) for l in p.stdout.splitlines()]
if len(res)!=len(own):
    print(f'result count mismatch: expected {len(own)}, got {len(res)}',file=sys.stderr)
    raise SystemExit(1)
agree=contra=errs=0; seen={}
for c,t,r in zip(own,tests,res):
    if 'error' in r: errs+=1; continue
    v=r['value']; a='yes' if v is True else 'no' if v in(False,None) else 'other'
    seen.setdefault(c['name'],set()).add(a)
    if c['answer']!='unknown':
        if a!=c['answer']: contra+=1; print('CONTRA',c['name'],t,r)
        else: agree+=1
print('access cases',len(cs),'rules',len(rules),'go runs',len(tests),'agree',agree,'contra',contra,'errors',errs)
if contra:
    print(f'{contra} contradictions against Go',file=sys.stderr)
    raise SystemExit(1)
strict=[c['name'] for c in cs if c['answer']=='unknown' and len(seen.get(c['name'],()))==1 and list(holes(c['facts']))]
print('unknown although every value gives one answer:',strict)
# ---- expressions checked against columns
COL={'price':'float?','cost':'float','qty':'int','amount':'decimal','maybe_amount':'decimal?','name':'text','note':'text?','active':'bool','maybe':'bool?','tags':'text[]','maybe_tags':'text[]?','due':'timestamp?','made':'timestamp','day':'date','data':'json','big':'int'}
sc=[]
def S(name,where,source,**out): sc.append({'name':name,'where':where,'source':source,'lotaki':out,'status':out.pop('status','decided'),'only':'lotaki'})
def T(t): return {'type':t}
def R(k,line=1,column=None): return {'error':{'stage':'save','kind':k}}
def sch(name,where,source,res,status='decided'): sc.append({'name':name,'where':where,'source':source,'lotaki':res,'status':status,'only':'lotaki'})
for n,w,s,r in [
 ('number against text','filter','cost > "ten"',R('type_mismatch')),('text equals number','filter','name == 5',R('type_mismatch')),('text equals text','filter','name == "a"',T('bool')),('int equals float','filter','qty == 1.0',T('bool')),
 ('ordering a column that can be empty','filter','price > 10',R('may_be_empty')),('ordering with a default','filter','(price ?? 0) > 10',T('bool')),('sum with a column that can be empty','computed_column','price + 1',R('may_be_empty')),('sum with a default','computed_column','(price ?? 0) + 1',T('float')),
 ('equality with a column that can be empty','filter','note != "x"',T('bool')),('is it empty','filter','note == null',T('bool')),
 ('query in a check','check','count(query("orders")) < 5',R('not_allowed_here')),('query in an access rule','access_rule','count(query("orders")) < 5',R('not_allowed_here')),('query in an index','index','count(query("orders"))',R('not_allowed_here')),('query in a stored column','stored_column','count(query("orders"))',R('not_allowed_here')),('query in a filter','filter','count(query("orders")) < 5',T('bool')),('query in a saved function','saved_function','count(query("orders"))',T('int')),('query by its long name in a check','check','count(dataset::query("orders")) < 5',R('not_allowed_here')),('query through a helper function in a check','check','order_count() < 5',R('not_allowed_here')),
 ('clock in an index','index','made < now()',R('not_stable')),('clock in a check','check','made < now()',R('not_stable')),('clock in a stored column','stored_column','year(today())',R('not_stable')),('clock in a bound','bound','to_unix(now())',R('not_stable')),('clock in an access rule','access_rule','made < now()',T('bool')),('clock in a filter','filter','made < now()',T('bool')),('random in an index','index','random()',R('not_stable')),('random in a check','check','random() < 0.5',R('not_stable')),('uuid in a stored column','stored_column','id::uuid()',R('not_stable')),('stable in an index','index','lower(name)',T('text')),('zone data in an index','index','hour(dt_in_zone(made, "Africa/Lagos"))',T('int')),
 ('leftover text','access_rule','active AND qty > 1',{'error':{'stage':'save','kind':'syntax','line':1,'column':8,'correction':'and'}}),('not in','access_rule','name not in ["guest"]',{'error':{'stage':'save','kind':'syntax','line':1,'column':6}}),
 ('text index on a list','access_rule','tags["admin"] == "x"',R('type_mismatch')),('unknown column','filter','prise > 1',R('undefined_var')),('dividing whole numbers','computed_column','qty / 2',T('int')),('dividing decimals','computed_column','amount / 2',T('decimal')),('sum of decimals','computed_column','amount + amount',T('decimal')),('decimal with a whole number','computed_column','amount * qty',T('decimal')),
 ('average over no rows','computed_column','avg([])',T('float?')),('sum over no rows','computed_column','sum([])',T('float')),('outside service in a filter','filter','convert_currency(cost) > 1',R('not_allowed_here')),('outside service in a background job','background_job','convert_currency(cost) > 1',T('bool')),
]: sch(n,w,s,r)
for n,w,s,r in [
 ('decimal with a float','computed_column','amount * cost',R('type_mismatch')),('decimal equals a float literal','filter','amount == 1.5',T('bool')),('condition that is a text','access_rule','name',R('not_a_condition')),('and with a text','access_rule','active and name',R('not_a_condition')),('not of a number','check','not qty',R('not_a_condition')),('condition that can be empty','access_rule','not maybe',R('may_be_empty')),('condition with a default','access_rule','not (maybe ?? false)',T('bool')),('in on a text','filter','"a" in name',R('type_mismatch')),('in on a list that can be empty','filter','"a" in maybe_tags',R('may_be_empty')),('in on a list','filter','"a" in tags',T('bool')),('in with another type','filter','qty in ["1"]',R('type_mismatch')),
 ('text plus number','computed_column','name + qty',R('type_mismatch')),('text ++ number','computed_column','name ++ qty',T('text')),('list plus list','computed_column','tags + tags',R('type_mismatch')),('datetime minus datetime','computed_column','made - made',R('type_mismatch')),('match without _ on bool','computed_column','match active: when true => 1 when false => 0',R('match_not_exhaustive')),('json is checked while running','filter','data.level > 3',T('bool')),('field that does not exist','filter','name.first == "a"',R('type_mismatch')),
]: sch(n,w,s,r,'proposed')
def w(path,obj):
    head={k:v for k,v in obj.items() if k!='cases' and k!='rules'}
    write_canonical_case_file(path,head,obj['cases'],rules=obj.get('rules'))
w(os.path.join(OUT,'access_rules.json'),{'format':1,'cases':cs,'rules':rules})
w(os.path.join(OUT,'schema.json'),{'format':1,'columns':COL,'functions':{'order_count':{'source':'fn order_count() -> int => count(query("orders"))'},'convert_currency':{'outside_service':True,'takes':['float'],'returns':'float'}},'cases':sc})
st=json.load(open(STATS_PATH,encoding='utf-8')); st['access_rules']=(len(cs)+len(rules),len(cs)+len(rules)); st['schema']=(len(sc),len(sc)); json.dump(st,open(STATS_PATH,'w',encoding='utf-8'),sort_keys=True); print(st, sum(v[0] for v in st.values()))
