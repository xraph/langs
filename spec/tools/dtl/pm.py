import sys,json
from probe import go,show
# blocks separated by lines '###' ; first line may be  @@ {json opts}
cs=[]
for b in sys.stdin.read().split('###\n'):
    if not b.strip(): continue
    opts={}
    if b.startswith('@@'):
        l,b=b.split('\n',1); opts=json.loads(l[2:])
    c={'source':b.rstrip('\n'),'call':opts.pop('call','t::f'),'input':opts.pop('input',{})}
    c.update(opts); cs.append(c)
a=go(cs); b=go(cs,'./runfix')
for c,x,y in zip(cs,a,b):
    print('-----\n'+c['source'],c['input'] or ''); print('   =>',show(x)); 
    if show(x)!=show(y): print('  FIX>',show(y))
