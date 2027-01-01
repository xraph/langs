import random
from calls import *; from probe import go,show
random.seed(4)
fs=lambda n:'['+', '.join(repr(round(random.uniform(-50,50),random.choice([1,2,6]))) for _ in range(n))+']'
cs=[{'source':s} for s in EXTRA]+[{'source':n+'('+', '.join(a)+')'} for n,a in T.items()]
for _ in range(60):
    a,b=fs(6),fs(6)
    for f in ['avg','median','stdev','variance','cv','sum','sum_squares','ewma','outlier_bounds']: cs.append({'source':f'{f}({a})'})
    for f in ['correlation','covariance','linreg']: cs.append({'source':f'{f}({a},{b})'})
    x,y,z=[repr(round(random.uniform(-50,50),3)) for _ in range(3)]
    for f in ['lerp','normalize','clamp']: cs.append({'source':f'{f}({x},{y},{z})'})
    for f in ['sin','cos','tan','exp','floor']: cs.append({'source':f'{f}({x})'})
    cs.append({'source':f'{x} * {y} + {z}'}); cs.append({'source':f'round({x}, 2)'}); cs.append({'source':f'percentile({a}, 37)'}); cs.append({'source':f'power(abs({x}), {y})'}); cs.append({'source':f'log(abs({x}))'}); cs.append({'source':f'hypot({x},{y})'});cs.append({'source':f'atan2({x},{y})'}); cs.append({'source':f'z_score({x},{a})'})
a=go(cs); b=go(cs,'./run_nofma')
import collections
d=collections.Counter(); ex={}
for c,x,y in zip(cs,a,b):
    k=c['source'].split('(')[0] if '(' in c['source'] else 'x*y+z'
    if any(k.startswith(p) for p in['random','now','time::now','id::uuid']): continue
    if x!=y: d[k]+=1; ex[k]=(c['source'],show(x),show(y))
print(len(cs),d); [print(v) for v in ex.values()]
