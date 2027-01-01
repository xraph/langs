import random,sys
src=open('gramcheck.py').read().replace("t=threading.Thread(target=main); t.start(); t.join()","")
exec(src)
random.seed(int(sys.argv[1]))
def fuzz():
    ss=[]
    for f in glob.glob(S+'cases/dtl/*.json'):
        if any(x in f for x in('access','schema','stdlib','operators')): continue
        for c in json.load(open(f))['cases']:
            if len(c['source'])<200: ss.append((c['source'],'call' in c))
    pool=[]
    for s,_ in ss: pool+=re.findall(r'\n *|\w+|"[^"]*"|\s|[^\w\s]+',s)
    todo=set()
    while len(todo)<int(sys.argv[2]):
        s,b=random.choice(ss); p=re.findall(r'\n *|\w+|"[^"]*"|\s|[^\w\s]+',s)
        for _ in range(random.choice([1,1,2])):
            if not p: break
            i=random.randrange(len(p)); k=random.random()
            if k<.3: del p[i]
            elif k<.6: p.insert(i,random.choice(pool))
            elif k<.8: p[i]=random.choice(pool)
            else: j=random.randrange(len(p)); p[i],p[j]=p[j],p[i]
        todo.add((''.join(p),b))
    ks=list(todo); out=subprocess.run(['./gram'],input='\n'.join(json.dumps({'Source':s,'File':b}) for s,b in ks),capture_output=True,text=True,env=offline_go_env()).stdout.splitlines()
    n=collections.Counter()
    for (s,b),l in zip(ks,out):
        d=json.loads(l)
        if d['lexbad']: n['lexer']+=1; continue
        g=accepts('file' if b else 'standalone',conv(d['toks']),vals(d['toks'])); p=not d['err']
        n['accept' if p else 'refuse']+=1
        if g!=p and 'invalid ' not in d['err']: n['DIFFERENT']+=1; print('G' if g else 'P',repr(s)[:130],'|',d['err'][:80])
    print(dict(n))
t=threading.Thread(target=fuzz); t.start(); t.join()
