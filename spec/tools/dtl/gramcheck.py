import re,json,subprocess,glob,sys,threading,collections,os
_TOOLS_DIR=os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import offline_go_env
sys.setrecursionlimit(400000); threading.stack_size(512<<20)
S=os.path.abspath(os.path.join(os.path.dirname(__file__),'..','..'))+'/'
def load():
    t=open(S+'dtl.md').read(); g=t[t.index('```ebnf')+7:]; g=g[:g.index('```')]
    g=re.sub(r'\(\*.*?\*\)','',g,flags=re.S)
    tk=re.findall(r'"[^"]*"|[A-Za-z_]+|[-=;|\[\]{}()]',g); rules={}; i=0
    def alt():
        nonlocal i
        a=[seq()]
        while tk[i]=='|': i+=1; a.append(seq())
        return ('alt',a) if len(a)>1 else a[0]
    def seq():
        nonlocal i
        s=[]
        while tk[i] not in('|',';',']','}',')'):
            x=tk[i]; i+=1
            if x in '[{(' and len(x)==1:
                y=alt(); i+=1; s.append({'[':('opt',y),'{':('rep',y),'(':y}[x])
            elif x[0]=='"': s.append(('t',x[1:-1]))
            elif x=='-': s[-1]=('not',s[-1],tk[i][1:-1]); i+=1
            else: s.append(('n',x))
        return ('seq',s)
    while i<len(tk):
        n=tk[i]; assert tk[i+1]=='=',tk[i:i+3]; i+=2; rules[n]=alt(); assert tk[i]==';'; i+=1
    return rules
KW='fn let return if then else when match try catch and or not true false null query for in raise use record type'.split()
R=load()
TERM={'END','NL','nl','NLI','INDENT','DEDENT','EOF','NAME','KEYWORD','INT','FLOAT','CHARS','STRING_START','STRING_END'}
used=set()
def walk(x):
    if x[0]=='n': used.add(x[1])
    elif x[0] in('opt','rep','not'): walk(x[1])
    elif x[0]!='t': [walk(y) for y in x[1]]
for v in R.values(): walk(v)
print('undefined names in the grammar:',used-set(R)-TERM,'unused:',set(R)-used)
def vals(toks):
    o=[]
    for t,v in toks: o+=[v]*(3 if t=='STRING' else 2 if t in('STRING_START','STRING_END') else 1)
    return o+['']*3
def conv(toks):
    o=[]
    for t,v in toks:
        if t=='STRING': o+=['STRING_START','CHARS','STRING_END']
        elif t=='STRING_START': o+=['STRING_START','CHARS']
        elif t=='STRING_PART': o.append('CHARS')
        elif t=='STRING_END': o+=['CHARS','STRING_END']
        elif t=='INTERP_START': o.append('"{')
        elif t=='INTERP_END': o.append('"}')
        elif t=='IDENT': o.append('NAME')
        elif t=='NEWLINE': o.append('NL')
        elif t in('INT','FLOAT','INDENT','DEDENT','EOF'): o.append(t)
        else: o.append('"'+t)
    return o
def lam(T,p):
    if T[p:p+1]!=['"(']: return False
    p+=1
    while p<len(T) and T[p] in('NAME','",'): p+=1
    return T[p:p+2]==['")','"=>']
def accepts(start,T,V):
    memo={}
    def m(x,p):
        k=x[0]
        if k=='t' and x[1]=='_': return {p+1} if p<len(T) and V[p]=='_' and T[p]=='NAME' else set()
        if k=='t': return {p+1} if p<len(T) and T[p]=='"'+x[1] else set()
        if k=='n': return rule(x[1],p)
        if k=='seq':
            ps={p}
            for y in x[1]:
                ps=set().union(*[m(y,q) for q in ps]) if ps else ps
                if not ps: break
            return ps
        if k=='alt': return set().union(*[m(y,p) for y in x[1]])
        if k=='not': return set() if p<len(T) and T[p]=='"'+x[2] else m(x[1],p)
        if k=='opt': return {p}|m(x[1],p)
        if k=='rep':
            done={p}; todo=[p]
            while todo:
                for r in m(x[1],todo.pop()):
                    if r not in done: done.add(r); todo.append(r)
            return done
    def rule(n,p):
        if (n,p) in memo: return memo[(n,p)]
        memo[(n,p)]=set()
        t=T[p] if p<len(T) else None
        if n in('NL','nl','NLI'):
            r=set(); q=p
            if n!='NL' or (p and T[p-1]=='DEDENT'): r.add(p)
            while q<len(T) and (T[q]=='NL' or (n=='NLI' and T[q] in('INDENT','DEDENT'))): q+=1; r.add(q)
        elif n=='END': r={p+1} if t=='DEDENT' else {p} if t in('")','EOF') else set()
        elif n=='pattern' and t=='NAME' and V[p]=='_': r={p+1}
        elif n=='operand' and lam(T,p+(t=='"-')): r=set()
        elif n=='KEYWORD': r={p+1} if t and t[0]=='"' and t[1:] in KW else set()
        elif n in TERM-{'END'}: r={p+1} if t==n else set()
        elif n=='stage' and t=='NAME': r=m(R[n][1][0],p)
        else: r=m(R[n],p)
        memo[(n,p)]=r; return r
    return len(T) in rule(start,0)
def main():
    seen={}
    for f in sorted(glob.glob(S+'cases/dtl/*.json')):
        if 'access' in f or 'schema' in f or 'stdlib_arg' in f: continue
        for c in json.load(open(f))['cases']:
            if len(c['source'])>600: continue
            seen.setdefault((c['source'],'call' in c),f.split('/')[-1]+': '+c['name'])
            for fn in (c.get('functions') or {}).values():
                if isinstance(fn,str): seen.setdefault((fn,True),'function in '+c['name'])
    ks=list(seen); out=subprocess.run(['./gram'],input='\n'.join(json.dumps({'Source':s,'File':b}) for s,b in ks),capture_output=True,text=True,env=offline_go_env()).stdout.splitlines()
    n=collections.Counter()
    for (s,b),l in zip(ks,out):
        d=json.loads(l)
        if d['lexbad']: n['lexer refuses']+=1; continue
        g=accepts('file' if b else 'standalone',conv(d['toks']),vals(d['toks'])); p=not d['err']
        n[('accept' if p else 'refuse')]+=1
        if g!=p: n['DIFFERENT']+=1; print('grammar' if g else 'parser ','accepts only |',repr(s)[:150],'|',d['err'][:90])
    print(dict(n),len(ks))
t=threading.Thread(target=main); t.start(); t.join()
