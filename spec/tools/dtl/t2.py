from calls import *; from probe import go,show
cs=[{'source':s} for s in EXTRA]
a=go(cs); b=go(cs,'./runfix')
for c,x,y in zip(cs,a,b): print(c['source'],' => ',show(x),'' if x==y else '   FIX '+show(y))
