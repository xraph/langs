from probe import go,show
import time
R='let abs = fn(m) => if m <= 0 then "done" else abs(m - 1) in abs('
cs=[{'source':R+'998)'},{'source':R+'999)'},{'source':R+'1000)'},{'source':R+'9)','max_depth':10},{'source':R+'10)','max_depth':10},{'source':R+'100000)','max_depth':-1},
{'source':'try '+R+'5000) catch 1'},
{'source':'let slow = 1 in range(0, 100000) | map(x => range(0, 1000) | sum) | len','timeout_ms':50},
{'source':'try (range(0, 100000) | map(x => range(0, 1000) | sum) | len) catch 0','timeout_ms':50},
{'source':'('*254+'1'+')'*254},{'source':'('*255+'1'+')'*255},{'source':'('*256+'1'+')'*256},{'source':'('*300+'1'+')'*300},
{'source':'-'*254+'1'},{'source':'-'*255+'1'},{'source':'-'*256+'1'},{'source':'-'*300+'1'},{'source':'!'*300+'true'},
{'source':'+'.join(['1']*200)},{'source':'+'.join(['1']*255)},{'source':'+'.join(['1']*256)},{'source':'+'.join(['1']*257)},{'source':'+'.join(['1']*5000)},
{'source':'['*300+']'*300},
{'source':'let s = repeat("a", 16777216) in len(s ++ "")'},{'source':'let s = repeat("a", 16777216) in s ++ "b"'},{'source':'let s = repeat("a", 16777216) in s + "b"'},{'source':'let s = repeat("a", 16777216) in "{s}b"'},
{'source':'let r = range(0, 6000000) in len([...r, ...r])'},
{'source':'let r = range(0, 6000000) in len(concat(r, r))'},
{'source':'len(repeat("a", 16777216))'},{'source':'pad_left("a", 20000000)'},{'source':'replace(repeat("a", 5000), "a", repeat("b", 5000)) | len'},{'source':'join(range(0,10), repeat("a",4000000)) | len'},
{'source':'json::parse(repeat("[", 64) ++ repeat("]", 64)) | len'},{'source':'json::parse(repeat("[", 65) ++ repeat("]", 65))'},
{'source':'path::set({}, repeat("a.", 63) ++ "a", 1) | len'},{'source':'path::set({}, repeat("a.", 64) ++ "a", 1)'},
{'source':'x'*200000},{'source':' '*3000000+'1'},
]
for c in cs:
    t=time.time(); x=go([c])[0]; y=go([c],'./runfix')[0]; print(c['source'][:70],{k:v for k,v in c.items() if k!='source'},' => ',show(x)[:200], '' if x==y else ' FIX '+show(y)[:200], round(time.time()-t,2))
