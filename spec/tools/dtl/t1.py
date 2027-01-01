import json
from calls import *; from probe import go,show
r=json.load(open('registry.json')); al={}
import re
for l in open('aliases.txt'):
    for a,b in re.findall(r'alias\(m, "([^"]+)", "([^"]+)"',l): al[a]=b
base=[e['Name'] for e in r if e['Name'] not in al]
print(set(base)-set(T),set(T)-set(base))
cs=[{'source':n+'('+', '.join(T[n])+')'} for n in base]
for c,x in zip(cs,go(cs)): print(c['source'],' => ',show(x))
