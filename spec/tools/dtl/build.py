import json,re,collections,os,sys
from gen import base,al,T,OUT,HERE
import subprocess
_TOOLS_DIR=os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import offline_go_env
subprocess.run(['python3',HERE+'/gen2.py'],check=True,stdout=subprocess.DEVNULL,cwd=HERE,env=offline_go_env())
C={}
for f in ('stdlib','stdlib_arguments'):
    for x in json.load(open(f'{OUT}/{f}.json'))['cases']: C[(f,x['name'])]=x
reg={e['Name']:e for e in base}
others=collections.defaultdict(list)
for a,b in al.items(): others[b].append(a)
def show(o):
    if 'error' in o: return 'error `'+o['error']['kind']+'`'
    v=o['value']
    def d(v):
        if isinstance(v,dict):
            if '$float' in v: return v['$float']
            if '$datetime' in v: return v['$datetime']
            if '$bytes' in v: return 'broken bytes'
            return '{'+', '.join(k+': '+d(x) for k,x in v.items())+'}'
        if isinstance(v,list): return '['+', '.join(map(d,v))+']'
        return json.dumps(v,ensure_ascii=False)
    s=d(v)
    return '`'+(s if len(s)<60 else s[:57]+'...')+'`'
errs=collections.defaultdict(set)
for (f,n),x in C.items():
    m=re.match(r'(?:type_of\()?([A-Za-z0-9_:]+)\(',x['source'])
    if m and 'error' in x['go'] and x['go']['error']['kind']!='wrong_arity':
        k=al.get(m.group(1),m.group(1))
        if k in reg and m.group(1)==x['source'].split('(')[0]: errs[k].add(x['go']['error']['kind'])
grp=json.load(open(HERE+'/groups.json'))
AREA=[('Conversions and basics',['casting','core','globals']),('Numbers',['math','math_extra']),('Statistics',['stats','stats_extra']),('Texts',['text','text_case','formatting']),('Lists',['collections','collections_extra']),('Objects and paths',['objects','path']),('Dates',['datetime','datetime_extra']),('Regular expressions, JSON, encoding, hashes, IDs',['regex','json','encoding','hash','namespace_helpers'])]
CLOCK={'now','today','time::now'}; RAND={'random','random_int','id::uuid'}
NOTE={ # corrections to the registry's own wording, all from the cases
'max':'Largest value, as a float when it is a number. Texts and moments work too. `null` is skipped','min':'Smallest value, as a float when it is a number. Texts and moments work too. `null` is skipped',
'abs':'Absolute value. An int stays an int, and the smallest int becomes a float','as_bool':'By what counts as true, so `"false"` is true','as_int':'Cuts off a fraction. Accepts `"1.5"`, `"1e3"` and `"1_000"`, not `" 7 "` or `"0x10"`','as_float':'Accepts `"inf"`, `"nan"`, `"0x1p4"` and `"1_0"` too',
'sum':'Adds up a list, always as a float. Entries count as in arithmetic, so a text is 0 and `true` is 1','count':'Number of entries. 1 for a text that is not empty, and the number of keys for an object',
'extract_number':'First number in the text, without its sign, or `null`','format_percent':'As a percentage. Multiplies by 100 only from -1 to 1, both left out','top_n':'The n entries with the largest number, or the largest number under `key`. Texts count as 0','seq':'Whole numbers from start to end, end left out. Goes down when start is larger. Cut at 10,000 entries (P7)',
'random_int':'A whole number from min to max, both included. Gives min when max is not larger','contains':'Is the second text in the first. With a list first: is the value one of its entries. An object is turned into text','dt_format':'Replaces `YYYY`, `YY`, `MM`, `DD`, `HH`, `mm`, `ss`. See open point 15','merge':'Later values win. One level deep','to_string':'See Turning a value into text','as_string':'The same as `to_string`',
'stdev':'Standard deviation of the whole population','variance':'Variance of the whole population','mask':'Hides all but the last characters (4 unless given). A shorter text is hidden whole','pad_left':'Fills up the start to a length. **Cuts a longer text**, keeping its end','pad_right':'Fills up the end to a length. **Cuts a longer text**, keeping its start','truncate':'Shortens to a length, with a suffix (`...` unless given). The result can be longer than the length when the suffix is','from_entries':'An object from `{key, value}` entries. Others are skipped','has_key':'Is the key there, even with `null` in it',
'round':'Rounds half away from zero. Always a float','slice':'From start up to end, end left out. Negative counts from the end','split':'Cuts at a separator. An empty one gives single characters','histogram':'Counts in equal steps, as `{bin, count, range_start, range_end}`. 10 steps unless given','diff':'Whole seconds, minutes, hours or days between two moments, cut towards zero','duration_between':'Time between two moments as a float: millisecond, second, minute, hour, day or week','dt_add':'Adds seconds, minutes, hours, days, weeks, months or years. 31 January plus a month is 3 March','start_of':'Start of the minute, hour, day, week, month or year. Weeks start on Sunday','end_of':'Last nanosecond of the minute, hour, day, week, month or year','time_bucket':'The same as `start_of`','every':'Does the lambda say yes for all entries. True for an empty list, false for anything that is not a list','DEBUG':'Records its arguments and returns the last one','PRINT':'The same as `DEBUG`, without a label',
'len':'Characters in a text, entries in a list, keys in an object','index_of':'Position of the first match, or -1. Works on texts and lists','regex::groups':'The groups of the first match by number and by name, or `null`. A group that took no part is `""`','json::stringify':'As JSON, keys sorted. Whole floats lose their `.0`. The second argument is the indent','json::parse':'From JSON. Whole numbers are ints, and too large ones are floats','path::get':'The value at a path such as `a.0.b`, or the default when nothing is there','id::slug':'A slug for a URL. `untitled` when nothing is left','slugify':'A slug for a URL. Letters that are not ASCII are dropped','business_days_between':'Weekdays between two moments. 0 when the second is earlier','type_of':'The name of the type. A lambda is `"unknown"`','sort':'Sorts upwards, or downwards with `"desc"`. See the rules above','clamp':'Keeps a number between min and max, as a float'}
def esc(s): return s.replace('|','\\|')
rows=[]; n=0
for title,gs in AREA:
    names=[e['Name'] for e in base if grp[e['Name']] in gs]
    rows.append(f'\n#### {title} ({len(names)})\n'); rows.append('| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |\n|---|---|---|---|---|---|')
    for x in names:
        n+=1; e=reg[x]; doc=e['Doc']; sig,_,text=doc.partition(' -- ')
        text=NOTE.get(x,text)
        r=[C.get(('stdlib_arguments',f'{x} argument 1 {w}')) for w in ('null','empty text','empty list')]
        if r[0] is None: em='Takes nothing'
        elif x in RAND: em='`null` counts as 0'
        else:
            v=[show(c['go']) for c in r]; em=v[0] if len(set(v))==1 else ', '.join(v)
            if v.count(v[0])==3 and True: em='All: '+v[0]
        ek=', '.join(f'`{k}`' for k in sorted(errs[x])) or 'None'
        mk='Clock' if x in CLOCK else 'Random' if x in RAND else 'Stable'
        rows.append('| `'+esc(sig)+'` | '+(', '.join(f'`{o}`' for o in others[x]) or '')+' | '+esc(text)+' | '+esc(em)+' | '+ek+' | '+mk+' |')
assert n==len(base)==224,(n,len(base))
Y={'yes':'Y','no':'N','unknown':'?'}
def tab(head,f): 
    k=['yes','no','unknown']
    return f'| {head} | Y | N | ? |\n|---|---|---|---|\n'+'\n'.join(f'| **{Y[a]}** | '+' | '.join(Y[f(a,b)] for b in k)+' |' for a in k)
A={c['name']:c['answer'] for c in json.load(open(OUT+'/access_rules.json'))['cases']}
tt=[]
for op in('and','or'): tt.append(f'**`a {op} b`**, `a` down, `b` across:\n\n'+tab('',lambda a,b,op=op:A[f'{a} {op} {b}']))
tt.append('**`not a`** (and `!a`):\n\n| Y | N | ? |\n|---|---|---|\n| '+' | '.join(Y[A['not '+a]] for a in('yes','no','unknown'))+' |')
ops=['==','!=','<','<=','>','>=']
tt.append('**Comparisons.** `null` is a column that\'s empty, 1 and 2 stand for any two values in that order:\n\n| Left | Right | '+' | '.join(f'`{o}`' for o in ops)+' |\n|---|---|'+'---|'*6+'\n'+'\n'.join('| '+l+' | '+r+' | '+' | '.join(Y[A[k(o)]] for o in ops)+' |' for l,r,k in [('1','1',lambda o:f'1 {o} 1'),('1','2',lambda o:f'1 {o} 2'),('1','?',lambda o:f'1 {o} unknown'),('?','1',lambda o:f'unknown {o} 1'),('?','?',lambda o:f'unknown {o} unknown'),('?','the same ?',lambda o:f'the same unknown {o} itself'),('`null`','1',lambda o:f'empty {o} 1' if o in('==','!=') else f'empty {o} 1 is an error, so unknown')])+'\n\n`null == null` is yes and `null != null` is no. `?` against `null` is unknown for both. Ordering a `null` is an error, so unknown. With a schema that\'s refused when you save it.')
E=['match','other','unknown']; EN={'match':'equal','other':'different','unknown':'?'}
tt.append('**`x in [a, b]`**, where each entry is equal to `x`, different, or unknown:\n\n| `a` | `b` equal | `b` different | `b` ? |\n|---|---|---|---|\n'+'\n'.join(f'| {EN[a]} | '+' | '.join(Y[A[f"in [{a}, {b}]"]] for b in E)+' |' for a in E)+'\n\nWhen `x` itself is unknown, or the whole list is, the answer is unknown, even for an empty list. `x in []` and `x in null` are no. A key in an object is yes or no by the key, even if its value is unknown.')
tt.append('**`a ?? b`**. An unknown isn\'t empty, so `b` never replaces it:\n\n| `a` | Result |\n|---|---|\n| Y, N or any other value | `a` |\n| `null` | `b`, which may be Y, N or ? |\n| ? | ? |')
k=['yes','no','unknown']
tt.append('**`if c then a else b`**. All 27 combinations:\n\n| `c` | `a` | `b` = Y | `b` = N | `b` = ? |\n|---|---|---|---|---|\n'+'\n'.join(f'| {Y[c]} | {Y[a]} | '+' | '.join(Y[A[f"if {c} then {a} else {b}"]] for b in k)+' |' for c in k for a in k)+'\n\nWithout `else`, a no gives `null`, which ends as no.')
tt.append('**`match`**:\n\n| What happens | Result |\n|---|---|\n| The value being matched is unknown | ?, even if the first arm is `_` |\n| An arm fits before any unknown pattern is reached | That arm\'s result, which may be ? |\n| An unknown pattern is reached | ? |\n| An unknown result in an arm that isn\'t chosen | It doesn\'t matter |')
st=json.load(open(HERE+'/stats.json'))
AB={'lexical':'Characters, numbers, texts, comments','grammar':'Every form, order of operators, line breaks, names used','functions':'Named functions, scope, lambdas, records, namespaces, `DEBUG`','operators':'16 operators with each pair of the 9 types, and 3 in front','operators_written':'The same with values written in the source, for the check before running','numbers':'Division, overflow, very large numbers, NaN, mixing types','index_and_field':'`a[i]`, `a.x` and `?.` on every type','values':'What counts as true, values as text, equality','match':'Each pattern on each type','leftover':'Leftover text, and when to offer a correction','stdlib':'Each function with an ordinary input, all 40 other names, and special cases','stdlib_arguments':'Each function with each argument replaced by 7 others, and with too few and too many','limits':'Each limit in Go','access_rules':'The three answers, and 49 combinations of `allow` and `require`. Lotaki only','schema':'Expressions checked against columns. Lotaki only'}
files='\n'.join(f'| `{f}.json` | {v[0]:,} | {v[1]} | {AB[f]} |' for f,v in st.items())
tot=sum(v[0] for v in st.values()); files+=f'\n| **All** | **{tot:,}** | **{sum(v[1] for v in st.values())}** | |'
s=open(HERE+'/spec.tpl.md').read()
stab=f'| Mark | How many | Which |\n|---|---|---|\n| Stable | {len(base)-6} | All others |\n| Clock | 3 | `now`, `today`, `time::now` |\n| Random | 3 | `random`, `random_int`, `id::uuid` |'
rep={'FUZZ':'240,000','NFN':str(len(base)),'NAL':str(len(al)),'NTOT':str(len(base)+len(al)),'NCASES':f'{tot:,}','TT':'\n\n'.join(tt),'STAB':stab,'TABLE':'\n'.join(rows),'FILES':files,'SAMECODE':'Some of them still do the same thing under two names, such as `as_string` and `to_string`, `now` and `time::now`, or `time_bucket` and `start_of`.'}
for a,b in rep.items(): s=s.replace('{{'+a+'}}',b)
assert '{{' not in re.sub(r'`[^`]*`','',s).replace('"{{a}}"',''),re.findall(r'\{\{\w+\}\}',s)
open(OUT.replace('/cases/dtl','')+'/dtl.md','w').write(s)
print(len(s.split()),'words',s.count('\n'),'lines','em',s.count('\u2014'),'en',s.count('\u2013'))
