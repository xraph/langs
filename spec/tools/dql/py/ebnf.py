import os,re,json,sys
from dqltext import *
DOCS=os.path.abspath(os.path.join(os.path.dirname(__file__),'../../../..'))
G=re.search(r'```ebnf\n(.*?)```',open(os.path.join(DOCS,'spec/dql.md')).read(),re.S)[1]
G=re.sub(r'\(\*.*?\*\)','',G)
T=re.findall(r'"[^"]*"|[A-Za-z_]+|[=,|;(){}\[\]]',G); i=0
def alt():
    global i; a=[seq()]
    while T[i]=='|': i+=1; a.append(seq())
    return ('alt',a)
def seq():
    global i; a=[term()]
    while T[i]==',': i+=1; a.append(term())
    return ('seq',a)
def term():
    global i; t=T[i]; i+=1
    if t in '([{': e=alt(); i+=1; return ({'(':'grp','[':'opt','{':'rep'}[t],e)
    return ('w',t[1:-1]) if t[0]=='"' else ('n',t)
R={}
while i<len(T): n=T[i]; i+=2; R[n]=alt(); assert T[i]==';',(n,T[i-3:i+3]); i+=1
TERM={'NAME','INT','NUMBER','TEXT','EXPR','OBJECT','LIST','PARAM','ID'}
und={x for x in re.findall(r'\b[A-Za-z]+\b',re.sub(r'"[^"]*"','',G))}-set(R)-TERM
def recog(src):
    t=lex(src); out=[]
    for x in t:                       # a name ends at ':' in params and arguments
        if x.k=='word' and x.v.endswith(':'): out+= [Tok('word',x.v[:-1],x.p,x.e-1),Tok('op',':',x.e-1,x.e)]
        else: out.append(x)
    t=out; memo={}
    def m(e,p):
        k=(id(e),p)
        if k in memo: return memo[k]
        memo[k]=frozenset(); o=e[0]; r=set(); c=t[p] if p<len(t) else t[-1]
        if o=='alt':
            for x in e[1]: r|=m(x,p)
        elif o=='seq':
            r={p}
            for x in e[1]: r=set().union(*(m(x,q) for q in r)) if r else r
        elif o=='grp': r=m(e[1],p)
        elif o=='opt': r={p}|m(e[1],p)
        elif o=='rep':
            r={p}; todo=[p]
            while todo:
                for q in m(e[1],todo.pop()):
                    if q not in r: r.add(q); todo.append(q)
        elif o=='w': r={p+1} if (c.k=='op' and c.v==e[1]) or (c.k=='word' and c.v.lower()==e[1].lower()) else set()
        elif e[1] in TERM:
            n=e[1]; ok={'NAME':c.k in('word','str','raw','lit'),'INT':c.k=='par' or c.k=='num' and isinstance(c.v,int),'NUMBER':c.k in('par','num'),'TEXT':c.k in('str','lit','par'),'EXPR':c.k=='raw','OBJECT':c.k=='json','PARAM':c.k=='par','ID':c.k=='word','LIST':False}[n]
            if ok: r={p+1}
            if n=='LIST' and c.k=='op' and c.v=='[':
                try: v,en=json.JSONDecoder().raw_decode(src,c.p); q=p
                except ValueError: q=None
                if q is not None:
                    while t[q].k!='end' and t[q].p<en: q+=1
                    r={q}
        else: r=m(R[e[1]],p)
        memo[k]=frozenset(r); return memo[k]
    return len(t)-1 in m(('n','query'),0)
if __name__=='__main__':
    sys.setrecursionlimit(20000); print('undefined',und)
    import glob; n=no=0; loose=[]
    for f in glob.glob(os.path.join(DOCS,'spec/cases/dql/*.json')):
        for c in json.load(open(f))['cases']:
            for x in filter(None,(c.get('text'),c.get('standard'))):
                try: parse(x); a=True
                except Err as e: a=False; ek=e
                try: b=recog(x)
                except Err: b=False
                except RecursionError: b='deep'
                n+=1
                if a and not b: no+=1; print('GRAMMAR REFUSES',x[:200])
                if b and not a: loose.append((ek.kind,x))
    print('texts',n,'refused wrongly',no,'accepted though the reader refuses',len(loose)); [print('  ',k,x.replace('\n',' ')[:110]) for k,x in loose]
    import fuzz; m=0; fuzz.R=random.Random(5) if 'random' in globals() else fuzz.R
    for i in range(3000):
        w=write(norm(fuzz.head()))
        if not recog(w): m+=1; m<4 and print('FUZZ REFUSED',w)
    print('fuzz refused',m,'of 3000')
