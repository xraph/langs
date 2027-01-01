import fuzz,random
from dqltext import *
def sample():
    fuzz.R=random.Random(11); out=[];seen=set()
    for op in fuzz.G:
        for i in range(4):
            q=norm({'mode':'pipe','from':'asset','pipe':[dict({'op':op},**fuzz.G[op](2))]}); w=write(q)
            if w not in seen: seen.add(w); out.append(q)
    for i in range(60):
        q=norm(fuzz.head()); w=write(q)
        if w not in seen and len(w)<900: seen.add(w); out.append(q)
    return out
