# hand-written expectations: the only values that don't come from running Go
OV=err('overflow'); BV=err('bad_value'); WI=err('wrong_index'); LS=err('limit_size'); WT=err('wrong_type')
for x in list(V)+['function']:
    mark('operators',f'function ++ {x}','P4',WT)
    if x!='function': mark('operators',f'{x} ++ function','P4',WT)
mark('operators','text + function','P4',WT); mark('operators','function + text','P4',WT); mark('values','as text function','P4',WT)
for n in ['add','sub','mul','neg','div']: mark('numbers','overflow_'+n,'D3',OV)
for n,v in {'big_gt':True,'big_lt':True,'big_ge':False,'big_le':False,'big_gt_float':True,'big_sort':[9007199254740992,I(9007199254740993)]}.items(): mark('numbers',n,'P1',val(v))
mark('match','big int ==','P1',val('miss'))
for i in IDXV:
    if i.startswith('text'): mark('index_and_field',f'list[{i}]','D2',WI)
    elif i not in('int','float whole'): mark('index_and_field',f'list[{i}]','P2',WI)
def kind(v): return 'number' if v in('int','float') else v
for v in PV:
    def m3(p,hit,go):
        if hit!=go: mark('match',f'{v} when {p}','P3',val('hit' if hit else 'miss'))
    k=kind(v); num=k=='number'
    m3('== null',k=='null',False); m3('!= null',k!='null',False); m3('== true',k=='bool',False); m3('!= 5',not num,False)
    for p in ('name',): m3(p,True,k in('number','text','datetime'))
    m3('list',k=='list',False); m3('object',k=='object',False)
mark('functions','lambda_missing_arg_outer_name','P8',err('undefined_var'))
exs={s:f'{re.match(r"[A-Za-z0-9_:]+",s).group(0)} more {i+1}' for i,s in enumerate(EXTRA)}
mark('stdlib',exs['len(seq(1, 20000))'],'P7',LS)
for s in ['as_int(1e300)','as_int(as_float("nan"))']: mark('stdlib',exs[s],'P6',OV)
mark('stdlib','int text too big','P6',OV)
for s in ['date far away','unix far away','date past 9999']: mark('stdlib',s,'P6',BV)
for s in ['encoding::base64_decode("/w==")','encoding::hex_decode("ff")']: mark('stdlib',exs[s],'P5',BV)
mark('stdlib','replace over the text limit','P9',LS)
EMPTY={'avg','avg_by','median','percentile','quantile','stdev','variance','cv','moving_avg','ewma','covariance','correlation','z_score'}
for s,n in exs.items():
    if s.split('(')[0] in EMPTY and '[]' in s: mark('stdlib',n,'D8',lotaki=val(None))
mark('stdlib',exs['outlier_bounds([])'],'D8',lotaki=val({'lower':None,'upper':None}))
mark('stdlib',exs['linreg([], [])'],'D8',lotaki=val({'intercept':None,'r2':None,'slope':None}))
for e in base:
    n=e['Name']
    if n in EMPTY:
        for i in range(len(T[n])):
            if T[n][i].startswith('['): mark('stdlib_arguments',f'{n} argument {i+1} empty list','D8',lotaki=val(None))
mark('stdlib_arguments','outlier_bounds argument 1 empty list','D8',lotaki=val({'lower':None,'upper':None}))
for i in (1,2): mark('stdlib_arguments',f'linreg argument {i} empty list','D8',lotaki=val({'intercept':None,'r2':None,'slope':None}))

