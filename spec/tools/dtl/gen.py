import json,subprocess,os,re,sys,collections
from calls import *
_DTL_DIR=os.path.dirname(os.path.abspath(__file__))
_TOOLS_DIR=os.path.dirname(_DTL_DIR)
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import DEFAULT_CASES_DIR,offline_go_env,tag_nondeterministic,write_canonical_case_file
HERE=os.environ.get('DTL_GO_HARNESS',_DTL_DIR)
OUT=os.path.join(os.environ.get('CASE_OUT_DIR',str(DEFAULT_CASES_DIR)),'dtl')
REG_PATH=os.environ.get('DTL_REGISTRY_JSON',os.path.join(_DTL_DIR,'registry.json'))
STATS_PATH=os.environ.get('DTL_STATS_PATH',os.path.join(HERE,'stats.json'))
GOKEYS=('source','input','call','functions','datasets','globals','free','max_depth','timeout_ms')
def go(cases,exe):
    if exe=='run160' and 'DTL_RUN_BIN' in os.environ: cmd=[os.environ['DTL_RUN_BIN']]
    elif exe=='runfix' and 'DTL_FIX_BIN' in os.environ: cmd=[os.environ['DTL_FIX_BIN']]
    else: cmd=[os.path.join(HERE,exe)]
    inp='\n'.join(json.dumps({k:c[k] for k in GOKEYS if k in c}) for c in cases)+'\n'
    p=subprocess.run(cmd,input=inp,capture_output=True,text=True,env=offline_go_env())
    if p.returncode: print(p.stderr[:3000],file=sys.stderr); raise SystemExit(1)
    return [json.loads(l) for l in p.stdout.splitlines()]
def F(x): return {'$float':str(x)}
def D_(x): return {'$datetime':x}
def I(x): return {'$int':str(x)}
def err(kind,stage='run',line=None,col=None):
    e={'stage':stage,'kind':kind}
    if line: e['line'],e['column']=line,col
    return {'error':e}
def val(v): return {'value':v}
files=collections.OrderedDict()
def add(f,name,source,**k):
    c={'name':name,'source':source}; c.update(k); files.setdefault(f,[]).append(c); return c

# ---------- lexical
L='lexical'
for n,s in {
 'int':'42','int_max':'9223372036854775807','int_too_big':'9223372036854775808','int_min_literal':'-9223372036854775808','int_min_sum':'-9223372036854775807 - 1',
 'float':'1.5','float_exp':'1e5','float_exp_sign':'1E+2','float_exp_neg':'25e-1','float_no_leading_digit':'.5','float_no_trailing_digit':'5.','float_huge':'1e400','leading_zeros':'007',
 'text':'"abc"','text_empty':'""','text_unicode':'"héllo 日本"','text_escapes':r'"\n\t\r\\\"\{"','text_unknown_escape_kept':r'"\q\u00e9"',
 'text_single_quotes':"'x'",'text_unterminated':'"abc','text_raw_newline':'"a\nb"',
 'interp':'"a{1 + 1}b"','interp_null':'"a{null}b"','interp_float':'"{2.0}|{2.5}"','interp_adjacent':'"{x}{y}"','interp_adjacent_three':'"{x}{y}{x} end"','interp_adjacent_literal':'"{x}{2}"','interp_digits_never_interpolate':'"{1}{2}"','interp_nested_name':'"{upper("x{y}y")}"',
 'interp_object':'"{ {a: 1}.a }"','interp_empty':'"{}"','interp_digits_literal':'"{4}{2,}{2,5}"','interp_digits_spaced':'"{ 4 }"','interp_escaped':r'"\{1}"','brace_close_alone':'"a}b"',
 'interp_unterminated':'"a{1"','interp_list':'"{[1, 2.0, "x"]}"',
 'true':'true','false':'false','null':'null','keyword_case':'True','comment_line':'-- first\n1','comment_after':'1 -- after','comment_minus_minus':'5--3','comment_block':'{- a {- b -} c -} 1',
 'comment_block_open':'{- a','comment_only':'-- nothing','empty_source':'','blank_lines_after':'1\n\n\n','indent_first_line':'  1',
 'crlf':'1 +\r\n2','cr_ends_comment':'1 + -- c\r2','amp_alone':'1 & 2','semicolon':'1; 2','hash':'#','backtick':'`a`','dollar_alone':'$','dollar_name':'$rate * 2',
 'name_underscore':'_a1','name_unicode':'größe','underscore_in_number':'1_000','hex':'0x10','range_token':'1..3'}.items():
    add(L,n,s,**({'input':{'x':1,'y':'b'}} if n in ('interp_adjacent','interp_adjacent_three','interp_nested_name','interp_adjacent_literal') else {}),**({'input':{'_a1':1,'größe':2,'$rate':3}} if n in('name_underscore','name_unicode','dollar_name') else {}))
# ---------- grammar
G='grammar'; GI={'a':1,'b':2,'xs':[1,2,3],'t':True,'f':False,'n':None,'s':'text','o':{'x':1,'type':5,'query':6}}
for n,s in {
 'order_mul_add':'2 + 3 * 4','order_left_sub':'10 - 3 - 4','order_left_div':'100 / 5 / 2','order_unary_mul':'-2 * 3','order_neg_index':'-xs[1]','order_not_compare':'!a == 2','order_not_word_compare':'not a == 2',
 'order_not_after_eq':'a == !t','order_notword_after_eq':'a == not t','order_not_and':'not t and f','order_and_or':'t or f and f','order_or_coalesce':'n ?? f or t','order_coalesce_left':'n ?? n ?? 3','order_coalesce_add':'n ?? 1 + 2',
 'order_pipe_last':'a + 1 | to_string','order_concat_add':'"a" ++ "b" + "c"','order_compare_add':'a + 1 == b','order_in_and':'a in xs and t','order_if_takes_pipe':'if t then 1 else 2 | to_string','order_lambda_takes_all':'xs | map(x => x + 1 | to_string)',
 'not_not':'not not t','bang_bang':'!!t','minus_minus_spaced':'- - a','minus_bang':'-!t','bang_minus':'!-a','minus_notword':'-not t','words_and_symbols':'t && f || t',
 'chain_eq':'a == 1 == t','chain_lt':'a < 2 < 3','chain_in':'a in xs == t','paren_chain':'(a == 1) == t',
 'field':'o.x','field_keyword':'o.type','field_keyword_query':'o.query','field_by_text':'o["query"]','field_optional':'n?.x','field_optional_chain':'n?.x.y.z','index_optional':'n?.[0]','index':'xs[0]','index_expr':'xs[a + 1]',
 'call_no_args':'len()','call_trailing_comma':'max(1, 2,)','call_multiline':'max(\n  1,\n  2\n)','call_on_value':'xs[0](1)','call_unknown':'nope(1)','call_near_miss':'uper("a")','call_keyword':'if(1)',
 'unit':'()','group':'(1)','group_multiline':'(1 +\n2)','group_newline_first':'(\n1)','list_empty':'[]','list_trailing_comma':'[1, 2,]','list_only_comma':'[,]','list_multiline':'[\n  1,\n  2\n]','list_spread':'[0, ...xs, 4]','list_spread_null':'[...n, 1]','list_spread_text':'[...s]','list_spread_object':'[...o]',
 'object_empty':'{}','object':'{a: 1, "b c": 2}','object_short':'{a, b}','object_short_text':'{"a"}','object_keyword_keys':'{if: 1, true: 2, null: 3}','object_repeat_key':'{a: 1, a: 2}','object_spread':'{...o, x: 9}','object_spread_last':'{x: 9, ...o}','object_spread_null':'{...n, a: 1}','object_spread_list':'{...xs}','object_number_key':'{1: 2}','object_multiline':'{\n  a: 1,\n  b: {\n    c: 2,\n  },\n}',
 'if_else':'if t then 1 else 2','if_no_else':'if f then 1','if_else_if':'if f then 1 else if t then 2 else 3','if_lazy':'if t then 1 else 1 / 0','if_nested_dangling':'if t then if f then 1 else 2','if_missing_then':'if t 1',
 'try_catch':'try 1 / 0 catch 5','try_no_catch':'try 1 / 0','try_ok':'try 1 catch 2','try_unknown_name':'try nope catch 3','try_raise':'try raise "x" catch "c"','try_nested':'try (try 1 / 0 catch raise "y") catch 7',
 'raise_text':'raise "boom"','raise_number':'raise 42','raise_null':'raise null','raise_nothing':'raise','raise_unreached':'if t then 1 else raise "no"',
 'let_in':'let y = 3 in y * 2','let_nested':'let y = 1 in let z = y + 1 in z','let_shadow':'let y = 1 in let y = 2 in y','let_input_name':'let a = 5 in a','let_value_in_needs_parens':'let y = a in xs in y','let_value_in_parens':'let y = (a in xs) in y','let_no_in':'let y = 3',
 'for_inline':'for x in xs: x * 2','for_index':'for x, i in xs: x * i','for_empty':'for x in []: x','for_object':'for x in o: x','for_null':'for x in n: x','for_text':'for x in s: x',
 'for_does_not_leak':'[for x in xs: x, 1]','lambda_one':'(x => x + 1)','lambda_pipe':'a | (x => x + 1)','lambda_two':'let g = ((x, y) => x + y) in g(1, 2)','lambda_none':'let g = (() => 7) in g()','lambda_fn':'a | fn(x) => x + 1','lambda_fn_block_inline':'a | fn(x): let y = x * 2 return y + 1','lambda_params_bare':'let g = (x, y => x) in 1','lambda_typed':'let g = (x: int => x) in 1',
 'pipe_name':'xs | len','pipe_call':'xs | head(2)','pipe_chain':'xs | map(x => x * 2) | sum','pipe_multiline':'xs |\nmap(x => x * 2) |\nsum','pipe_into_text':'xs | "abc"','pipe_into_number':'1 | 2','pipe_into_bare_lambda':'xs | v => v','pipe_result_operator':'(xs | len) > 2',
 'implicit_gt':'xs | filter(> 1)','implicit_eq':'xs | filter(== 2)','implicit_ne':'xs | filter(!= 2)','implicit_le':'xs | filter(<= 2)','implicit_takes_whole':'xs | filter(> 1 and t)','implicit_in':'xs | filter(in [1])','implicit_outside_call':'> 1','implicit_arith':'xs | filter(> 1 + 1)',
 'in_list':'a in xs','in_literal':'s in ["a", "text"]','in_object_key':'"x" in o','in_text':'"a" in "abc"','in_null':'a in n','not_in_parens':'not (a in xs)','not_in_bare':'not a in xs',
 'newline_after_op':'a +\nb','newline_before_op':'a\n+ b','newline_op_indented':'a +\n  b','close_missing':'(1','bracket_missing':'[1','extra_close':'1)','assign':'a = 1','double_dot':'1 .. 2','ternary':'t ? 1 : 2',
 'dataset_missing':'query("orders")'}.items(): add(G,n,s,input=GI)
add(G,'query','query("orders") | pluck("v")',datasets={'orders':[{'v':1},{'v':2}]})
add(G,'query_long_name','dataset::query("orders") | len',datasets={'orders':[{'v':1},{'v':2}]})
for n,s,i in [('free_simple','price * qty > 10',{'price':3,'qty':4}),('free_lambda','xs | filter(x => x > low)',{'xs':[1,5],'low':2}),('free_let','let a = b in a + c',{'b':1,'c':2}),('free_field','user.site.id',{'user':{'site':{'id':1}}}),('free_dollar','$rate + x',{'$rate':1,'x':2}),('free_global','global.env',{}),('free_none','1 + 1',{}),('free_in_text','"{a} and {b}"',{'a':1,'b':2})]:
    add(G,n,s,input=i,free=True)
from forms import *
for i,x in enumerate(FORMS): add(G,f'form {i+1}: '+x.replace('\\n',' / ')[:60],x.replace('\\n','\n'),input={'a':1,'xs':[1,2,3],'t':True,'f':False,'o':{'b':{'c':5}}})
for i,x in enumerate(FFORMS): add('functions',f'form {i+1}',x,call='t::f')
# ---------- operators
O='operators'
V={'null':(None,None),'bool':(True,False),'int':(7,2),'float':(F(7.5),F(2.5)),'text':('abc','b'),'list':([1,2],[2]),'object':({'x':1},{'x':2}),'datetime':(D_('2026-03-15T13:45:30Z'),D_('2026-01-01T00:00:00Z'))}
OPS=['+','-','*','/','%','++','==','!=','<','<=','>','>=','in','and','or','??']
names=list(V)+['function']
for op in OPS:
    for x in names:
        for y in names:
            inp={}; pre=''
            if x=='function': pre+='let a = (v => v) in '
            else: inp['a']=V[x][0]
            if y=='function': pre+='let b = (v => v) in '
            else: inp['b']=V[y][1]
            add(O,f'{x} {op} {y}',f'{pre}a {op} b',input=inp)
for op in ['==','!=','<','<=','>','>=','+','-']:
    for x in V: add(O,f'same {x} {op} {x}',f'a {op} a',input={'a':V[x][0]})
for x in names:
    pre,inp=('let a = (v => v) in ',{}) if x=='function' else ('',{'a':V[x][0]})
    add(O,f'- {x}',pre+'-a',input=inp); add(O,f'not {x}',pre+'not a',input=inp); add(O,f'! {x}',pre+'!a',input=inp)
W='operators_written'
LIT={'null':'null','bool':'true','int':'3','float':'1.5','text':'"abc"','list':'[1]','object':'{x: 1}'}
for op in ['+','-','*','/','%','<','==']:
    for x in LIT:
        for y in LIT: add(W,f'written {x} {op} {y}',f'{LIT[x]} {op} {LIT[y]}')
# numbers
N='numbers'
for n,s in {'div_int':'7 / 2','div_neg':'-7 / 2','rem_neg':'-7 % 2','rem_neg_right':'7 % -2','div_exact':'6 / 2','div_float':'7.0 / 2','div_zero':'1 / 0','div_zero_float':'1.0 / 0.0','rem_zero':'1 % 0','rem_float':'5.5 % 2','rem_float_zero':'5.5 % 0',
 'overflow_add':'9223372036854775807 + 1','overflow_sub':'-9223372036854775807 - 2','overflow_mul':'9223372036854775807 * 2','overflow_neg':'-(-9223372036854775807 - 1)','overflow_div':'(-9223372036854775807 - 1) / -1','overflow_rem':'(-9223372036854775807 - 1) % -1',
 'float_overflow':'1e308 * 10','float_neg_zero':'0 * -1.0','neg_zero_equal':'0.0 == -0.0','float_sum':'0.1 + 0.2','int_eq_float':'1 == 1.0','text_eq_int':'"5" == 5','bool_eq_int':'true == 1',
 'big_eq':'9007199254740993 == 9007199254740992','big_eq_float':'9007199254740993 == 9007199254740992.0','big_ne':'9007199254740993 != 9007199254740992','big_gt':'9007199254740993 > 9007199254740992','big_lt':'9007199254740992 < 9007199254740993','big_ge':'9007199254740992 >= 9007199254740993','big_le':'9007199254740993 <= 9007199254740992','big_gt_float':'9007199254740993 > 9007199254740992.0','big_sort':'sort([9007199254740993, 9007199254740992])','big_in':'9007199254740993 in [9007199254740992]',
 'nan_eq':'as_float("nan") == as_float("nan")','nan_lt':'as_float("nan") < 1','nan_truthy':'if as_float("nan") then 1 else 2','null_plus':'null + 1','null_minus':'let n = null in 5 - n','bool_plus':'let t = true in t + 1','list_plus':'let l = [1] in l + [2]',
 'text_plus_int':'let s = "a" in s + 1','text_plus_float':'let s = "a" in s + 1.0','int_plus_text':'let s = "a" in 1 + s','text_plus_null':'let s = "a" in s + null','text_minus':'let s = "5" in s - 1','concat_ints':'1 ++ 2','concat_null':'null ++ "a"','nan sorted first':'sort([2, as_float("nan"), 1])','nan sorted middle':'sort([3, 1, as_float("nan"), 2])','nan in max first':'max([as_float("nan"), 1, 2])','nan in min':'min([1, as_float("nan"), 2])','nan alone in max':'max([as_float("nan")])','nan in max middle':'max([1, as_float("nan"), 2])'}.items(): add(N,n,s)
# ---------- index and field
X='index_and_field'
IDX=dict(V); IDXV={'null':None,'bool':True,'int':1,'float whole':F(1.0),'float fraction':F(1.9),'text':'x','text digit':'1','list':[1],'object':{'x':1},'datetime':V['datetime'][0]}
CON={'null':None,'bool':True,'int':5,'float':F(1.5),'text':'abc','list':[10,20,30],'object':{'x':1,'1':2,'true':3},'datetime':V['datetime'][0]}
for c in CON:
    for i in IDXV: add(X,f'{c}[{i}]','a[i]',input={'a':CON[c],'i':IDXV[i]})
    add(X,f'{c}?.[int]','a?.[1]',input={'a':CON[c]}); add(X,f'{c}.x','a.x',input={'a':CON[c]}); add(X,f'{c}?.x','a?.x',input={'a':CON[c]}); add(X,f'{c}.missing','a.missing',input={'a':CON[c]})
for n,s in {'negative':'[1, 2][-1]','past_end':'[1, 2][5]','missing_then_field':'{x: 1}.y.z','missing_then_optional':'{x: 1}.y?.z','key_float':'{"1.0": 5}[1.0]','key_null':'{"": 5}[null]','function_index':'(v => v)[0]','function_field':'(v => v).x'}.items(): add(X,n,s)
# ---------- values
Y='values'
TR={'null':'null','false':'false','true':'true','zero':'0','zero float':'0.0','neg zero':'-0.0','one':'1','negative':'-1','empty text':'""','space':'" "','text false':'"false"','text zero':'"0"','empty list':'[]','list of null':'[null]','empty object':'{}','object':'{a: 1}','datetime':D,'function':'(x => x)'}
for n,e in TR.items(): add(Y,'truthy '+n,f'if {e} then "yes" else "no"')
SS={'null':'null','bool':'true','int':'-7','whole float':'2.0','float':'2.5','million':'1000000.0','fraction over a million':'1000000.5','fraction under a million':'999999.5','big whole':'1e20','1e21':'1e21','small':'0.0001','smaller':'0.00001','sum':'0.1 + 0.2','nan':'as_float("nan")','inf':'as_float("inf")','minus inf':'as_float("-inf")','text':'"a"','list':'[1, 2.0, 2.5, "a b", null, true]','list big float':'[1000000.0, 123456.7]','nested':'{b: [1], a: {c: null}}','empty list':'[]','empty object':'{}','datetime':D,'datetime fraction':'as_datetime("2026-03-15T13:45:30.5Z")','datetime offset':'as_datetime("2026-03-15T13:45:30+02:00")','datetime zone':f'dt_in_zone({D}, "America/New_York")','function':'(x => x)'}
for n,e in SS.items(): add(Y,'as text '+n,f'to_string({e})'); 
for n,s in {'eq list deep':'[1, [2.0]] == [1.0, [2]]','eq object order':'{a: 1, b: 2} == {b: 2, a: 1}','eq object missing vs null':'{a: null} == {}','eq datetime offset':'as_datetime("2026-03-15T13:45:30+02:00") == as_datetime("2026-03-15T11:45:30Z")','eq text normal forms':'"\u00e9" == "e\u0301"','eq function self':'let g = (x => x) in g == g','lt text bytes':'"Z" < "a"','lt text accent':'"é" > "z"','lt text prefix':'"a" < "ab"','lt bool':'let t = true in t > false','coalesce keeps false':'false ?? 1','coalesce keeps empty text':'"" ?? 1','coalesce no catch':'(1 / 0) ?? 5','coalesce lazy':'1 ?? (1 / 0)','and lazy':'false and (1 / 0)','or lazy':'true or (1 / 0)','and gives bool':'1 and "a"','or gives bool':'"a" or 0','and error left':'(1 / 0) and false','or error right':'false or (1 / 0)','in datetime':'as_datetime("2026-01-01") in [as_datetime("2026-01-01T00:00:00Z")]','in number widths':'1.0 in [1]','in null list':'null in [null]','in null missing':'null in [1]','in object number key':'1 in {"1": 5}','in empty':'1 in []'}.items(): add(Y,n,s)
# ---------- match
M='match'
PV={'null':None,'bool':True,'int':5,'float':F(5.0),'text':'m','list':[1],'object':{'x':1},'datetime':V['datetime'][0]}
PS={'_':'_','literal null':'null','literal true':'true','literal 5':'5','literal -5':'-5','literal 5.0':'5.0','literal text':'"m"','== 5':'== 5','== null':'== null','!= null':'!= null','== true':'== true','!= 5':'!= 5','< 6':'< 6','>= 5':'>= 5','> "a"':'> "a"','range 1..5':'1..5','range text':'"a".."z"','range -5..0':'-5..0','name':'p','name other':'q','group':'(2 + 3)','list':'[1]','object':'{x: 1}'}
for v in PV:
    for p in PS: add(M,f'{v} when {p}',f'match v: when {PS[p]} => "hit" when _ => "miss"',input={'v':PV[v],'p':PV[v],'q':'other'})
for n,s in {'first wins':'match 5: when > 1 => "a" when > 2 => "b" when _ => "c"','wildcard first':'match 5: when _ => "a" when 5 => "b"','no wildcard':'match 5: when 5 => "a"','no wildcard bools':'match true: when true => 1 when false => 0','no arms':'match 5:','block':'match 5:\n  when 1 => "a"\n  when _ => "b"','big int ==':'match 9007199254740993: when == 9007199254740992 => "hit" when _ => "miss"','big int literal':'match 9007199254740993: when 9007199254740992 => "hit" when _ => "miss"','pattern operator':'match 5: when 2 + 3 => 1 when _ => 0','pattern error':'match 5: when (1 / 0) => 1 when _ => 0','pattern after hit not run':'match 5: when 5 => 1 when (1 / 0) => 2 when _ => 0','arm lazy':'match 5: when 6 => 1 / 0 when _ => 0','guard':'match 5: when 5 if true => 1 when _ => 0','subject once':'match 5 | (x => x + 1): when 6 => "six" when _ => "no"','range reversed':'match 3: when 5..1 => 1 when _ => 0'}.items(): add(M,n,s)
# ---------- functions
U='functions'
def fn(n,s,**k): add(U,n,s,call=k.pop('call','t::f'),**k)
fn('arrow','fn f(x: int) -> int => x + 1',input={'x':1}); fn('arrow_newline','fn f() -> int =>\n  1 + 1'); fn('arrow_block','fn f() -> int =>\n  let a = 1\n  a + 1')
fn('block','fn f(x: int) -> int:\n  let y = x * 2\n  y + 1',input={'x':3}); fn('block_return','fn f() -> int:\n  return 1\n  2'); fn('block_last_value','fn f() -> int:\n  1\n  2'); fn('block_ends_with_let','fn f() -> int:\n  let x = 1'); fn('block_empty','fn f() -> int:'); fn('no_return_type','fn f() => 1'); fn('no_param_type','fn f(x) -> int => x')
fn('tab_indent','fn f() -> int:\n\t1'); fn('bad_dedent','fn f() -> int:\n    1\n  2'); fn('two_statements_one_line','fn f() -> int:\n  1 2'); fn('two_values_arrow','fn f() -> int => 1 2'); fn('let_then_return_one_line','fn f() -> int:\n  let x = 1 return x'); fn('check_then_return_one_line','fn f() -> int:\n  1 == 2 return 7')
fn('return_in_if','fn f() -> int:\n  if true then return 1\n  2'); fn('let_twice','fn f() -> int:\n  let x = 1\n  let x = 2\n  x'); fn('let_param_name','fn f(x: int) -> int:\n  let x = 2\n  x',input={'x':1}); fn('let_global','fn f() -> int:\n  let global = 1\n  global'); fn('undefined_name','fn f() -> int => y'); fn('undefined_near','fn f(price: int) -> int => prise',input={'price':1}); fn('assign_again','fn f() -> int:\n  let x = 1\n  x = 2\n  x')
fn('missing_argument','fn f(a: int) -> any => a'); fn('annotation_not_checked','fn f(a: int) -> any => a',input={'a':'5'}); fn('return_type_not_checked','fn f() -> int => "x"'); fn('typed_number_plus_text','fn f(a: int, b: string) -> string => a + b'); fn('typed_text_minus','fn f(a: string) -> int => a - 1'); fn('any_minus','fn f(a: any) -> any => a - 1',input={'a':'5'})
fn('default','fn f(a: int = 1, b: int = a + 1) -> any => [a, b]'); fn('default_given','fn f(a: int = 1, b: int = a + 1) -> any => [a, b]',input={'a':5}); fn('default_later_param','fn f(b: int = a + 1, a: int = 1) -> any => [a, b]'); fn('default_given_null','fn f(a: int = 1) -> any => a',input={'a':None}); fn('rest','fn f(...r: int) -> any => r',input={'r':[1,2]}); fn('rest_none','fn f(...r: int) -> any => r'); fn('rest_one_value','fn f(...r: int) -> any => r',input={'r':5}); fn('rest_from_call','fn h(a: int, ...r: int) -> any => [a, r]\nfn f() -> any => h(1, 2, 3)'); fn('rest_not_last','fn f(...r: int, b: int) -> any => b'); fn('trailing_comma','fn f(a: int,) -> any => a',input={'a':1}); fn('params_multiline','fn f(\n  a: int = 1,\n  b: int = 2\n) -> any => a + b'); fn('param_named_type','fn f(type: int) -> any => type',input={'type':3}); fn('param_named_match','fn f(match: int) -> any => 1'); fn('fn_named_keyword','fn match() -> any => 1')
R='type P = record { name: string, age?: int, ok?: bool, tags?: string[], at?: datetime, score?: float, extra?: object }\nfn f(p: P) -> any => p'
for n,v in {'ok':{'name':'x'},'all':{'name':'x','age':1,'ok':True,'tags':['a'],'at':D_('2026-01-01T00:00:00Z'),'score':1,'extra':{}},'missing':{},'null_field':{'name':None},'wrong_text':{'name':5},'wrong_int':{'name':'x','age':'y'},'int_takes_float':{'name':'x','age':F(1.5)},'int_takes_bool':{'name':'x','age':True},'wrong_bool':{'name':'x','ok':1},'wrong_float':{'name':'x','score':'1'},'wrong_list_entry':{'name':'x','tags':[1]},'wrong_list':{'name':'x','tags':'a'},'wrong_object':{'name':'x','extra':[1]},'datetime_any':{'name':'x','at':'soon'},'optional_null':{'name':'x','age':None},'unknown_field':{'name':'x','zzz':1},'null':None,'text':'x','list':[1]}.items(): fn('record_'+n,R,input={'p':v})
fn('record_not_given',R); fn('record_inline','fn f(p: record { a: int }) -> any => p.a',input={'p':{'a':'x'}}); fn('record_list_of','type P = record { name: string }\nfn f(p: P[]) -> any => p',input={'p':[{'name':1}]}); fn('record_nested','fn f(p: record { q: record { a: int } }) -> any => p',input={'p':{'q':{}}}); fn('record_multiline','fn f(p: record {\n  a: int\n}) -> any => p.a',input={'p':{'a':1}}); fn('record_unknown_type','fn f(p: record { a: banana }) -> any => p.a',input={'p':{'a':1}}); fn('type_plain','type T = int\nfn f(x: T) -> any => x',input={'x':'s'}); fn('type_list_twice','fn f(x: int[][]) -> any => x'); fn('scalar_list_not_checked','fn f(x: int[]) -> any => x',input={'x':['a']})
fn('helper','fn helper(a: int) -> int => a * 2\nfn f() -> int => helper(4)'); fn('helper_first_is_main','fn f() -> int => helper(4)\nfn helper(a: int) -> int => a * 2'); fn('helpers_chain','fn a() -> int => 1\nfn b() -> int => a() + 1\nfn f() -> int => b() + 1'); fn('helper_below','fn h() -> int => h2()\nfn h2() -> int => 5\nfn f() -> int => h()'); fn('helper_too_many','fn h(a: int) -> int => a\nfn f() -> int => h(1, 2)'); fn('helper_too_few','fn h(a: int) -> int => a\nfn f() -> int => h()'); fn('helper_hides_builtin','fn len(a: any) -> any => "mine"\nfn f() -> any => len([1])'); fn('self_call','fn f() -> int => f()'); fn('helper_clean_scope','fn h() -> any => global.env\nfn f() -> any:\n  let x = 1\n  h()')
fn('return_in_for','fn f() -> any:\n  for x in [1, 2]:\n    return x * 2\n  9'); fn('for_block','fn f() -> any:\n  for x in [1, 2, 3]:\n    let y = x * 2\n    y + 1'); fn('for_name_gone','fn f() -> any:\n  for x in [1, 2]:\n    x\n  x'); fn('block_name_gone','fn f() -> any:\n  let g = for x in [1]:\n    let y = x\n    y\n  y')
fn('lambda_block','fn f() -> any:\n  let r = [1, 2] | map(fn(x):\n    let y = x * 2\n    return y + 1\n  )\n  r'); fn('lambda_block_arrow','fn f() -> any:\n  let g = fn(x) =>\n    let y = x * 2\n    y + 1\n  g(2)'); fn('lambda_rest_of_block','fn f() -> any:\n  let g = fn(x): return x\n  9'); fn('lambda_captures','fn f() -> any:\n  let y = 10\n  let g = x => x + y\n  g(1)'); fn('lambda_result','fn f() -> any => fn(x) => x')
fn('lambda_missing_arg','fn f() -> any:\n  let g = ((x, y) => y)\n  g(1)'); fn('lambda_missing_arg_outer_name','fn f() -> any:\n  let y = 5\n  let g = ((x, y) => y)\n  g(1)'); fn('lambda_extra_arg','fn f() -> any:\n  let g = (x => x)\n  g(1, 2)'); fn('lambda_recursion','fn f() -> any:\n  let g = (n => if n <= 0 then 0 else g(n - 1))\n  g(3)'); fn('lambda_recursion_hidden_builtin','fn f() -> any:\n  let abs = (n => if n <= 0 then "done" else abs(n - 1))\n  abs(3)'); fn('value_does_not_hide_function','fn f() -> any:\n  let len = 3\n  len([1]) + len'); fn('lambda_hides_function','fn f() -> any:\n  let len = (x => 99)\n  len([1])'); fn('lambda_param_called','fn f() -> any => [1] | map(h => h(1))'); fn('function_name_as_value','fn f() -> any => map(["a"], upper)')
H={'t::g':'fn g(a: int, b: int = 5) -> int => a + b'}
fn('host_function','fn f() -> any => [g(1), g(1, 2), 1 | g, 1 | g(3)]',functions=H); fn('host_function_full_name','fn f() -> any => t::g(1)',functions=H); fn('host_function_too_few','fn f() -> any => g()',functions=H); fn('host_function_too_many','fn f() -> any => g(1, 2, 3)',functions=H); fn('host_function_other_namespace','fn f() -> any => g(1)',functions={'lib::g':'fn g(a: int) -> int => a'}); fn('use','fn f() -> any:\n  use lib\n  g(1)',functions={'lib::g':'fn g(a: int) -> int => a * 7'}); fn('use_dotted','fn f() -> any:\n  use com.my-app.query\n  g()',functions={'app:com.my-app.query::g':'fn g() -> int => 5'}); fn('use_hides_builtin','fn f() -> any:\n  use lib\n  sign(1)',functions={'lib::sign':'fn sign(a: any) -> any => "mine"'}); fn('use_from_there_on','fn f() -> any:\n  let a = sign(1)\n  use lib\n  [a, sign(1)]',functions={'lib::sign':'fn sign(a: any) -> any => "mine"'}); fn('use_nothing_found','fn f() -> any:\n  use nowhere\n  sign(1)'); fn('scoped_name','fn f() -> any => team:an::score(3)',functions={'team:an::score':'fn score(a: any) -> any => a'}); fn('removed_function','fn f() -> any => http_get("x")')
fn('global_default','fn f() -> any => global'); fn('global_given','fn f() -> any => [global.env.A, global.region]',globals={'env':{'A':'b'},'region':'eu'}); fn('global_missing_key','fn f() -> any => global.nope')
fn('debug','fn f() -> any:\n  DEBUG("a", 1, 2)\n  print("b", 3)\n  debug(4)\n  Debug("only")'); fn('debug_returns_last','fn f() -> any => DEBUG("a", 1) + 1'); fn('debug_nothing','fn f() -> any => DEBUG()'); fn('debug_in_pipe','fn f() -> any => [1, 2] | DEBUG | len'); fn('debug_before_error','fn f() -> any:\n  DEBUG("x", 1)\n  1 / 0')
fn('file_starts_with_let','let x = 1'); fn('file_empty',''); fn('position_second_line','fn f() -> any:\n  let x = 1\n  x +'); fn('position_unknown','fn f() -> any:\n  let x = 1\n  nope(x)'); fn('spec_readme_example','fn classify(temp: float, unit: string = "celsius") -> string:\n    let normalized = if unit == "fahrenheit" then (temp - 32) / 1.8 else temp\n\n    match normalized:\n        when < 0    => "freezing"\n        when < 15   => "cold"\n        when _      => "hot"',input={'temp':50,'unit':'fahrenheit'})
# ---------- leftover text
Z='leftover'
ZI={'user':{'site':'A','role':'guest','roles':['member']},'site':'A','active':False,'role':'guest','a':1,'b':2,'c':3,'x':5,'low':1,'high':3,'rows':[1,2,3,4],'t':True,'f':False,'n':None}
for n,s,cor in [('AND','user.site == site AND active','and'),('OR','t OR f','or'),('NOT','NOT t','not'),('not in','role not in ["guest"]',None),('NOT IN','role NOT IN ["guest"]',None),('IN','role IN ["guest"]','in'),('And','a == 1 And b == 2','and'),('and on a new line','a == 1\nand b == 2',None),('plus on a new line','a\n+ b',None),('chain','low < x < high',None),('chain eq','a == b == c',None),('two values','a b',None),('two numbers','1 2',None),('assign','a = 2',None),('is null','n is null',None),('between','x between 1 and 3',None),('like','role like "g%"',None),('call on index','rows[0](1)',None),('pipe then compare','rows | len > 3',None),('pipe then plus','rows | len() + 1',None),('extra paren','(a == 1))',None),('extra bracket','rows[0]]',None),('else alone','a else b',None),('comma','a, b',None),('comment is fine','a -- AND b',None),('newlines are fine','a\n\n-- c\n',None),('AND inside lambda','rows | filter(r => r > 1 AND r < 3)',None),('AND in text part','"{a AND b}"',None),('two ANDs','a == 1 AND b == 2 AND c == 3',None),('OR with a list index','role == "owner" OR user.roles["admin"]',None),('OR with a text','role == "owner" OR "admin"',None),('exclamation in','role !in ["guest"]',None),('double equals word','a equals b',None),('unless','t unless f',None),('if with operator below','if t then a\n+ b',None),('arrow','rows | r => r',None),('sql <>','a <> b',None),('question mark','t ? a : b',None)]:
    add(Z,n,s,input=ZI,_cor=cor)
fn2=lambda n,s,cor=None: add(Z,n,s,input={'role':'guest','roles':['member']},call='t::f',_cor=cor)
fn2('typed list index','fn f(role: string, roles: string[]) -> any => role == "owner" OR roles["admin"]'); fn2('statement then statement','fn f(role: string, roles: string[]) -> any:\n  role == "owner" return true'); fn2('after a block comment','fn f(role: string, roles: string[]) -> any:\n  role == "x" {- a\n  b -} role == "y"'); fn2('operator starts a line in a block','fn f(role: string, roles: string[]) -> any:\n  role == "owner"\n  and role == "x"'); fn2('AND in a block','fn f(role: string, roles: string[]) -> any:\n  return role == "guest" AND role == "x"','and'); fn2('text after the function','fn f(role: string, roles: string[]) -> any => true\ngarbage')
# ---------- stdlib
reg=json.load(open(REG_PATH,encoding='utf-8')); al={}
for l in open(os.path.join(_DTL_DIR,'aliases.txt'),encoding='utf-8'):
    for a,b in re.findall(r'alias\(m, "([^"]+)", "([^"]+)"',l): al[a]=b
base=[e for e in reg if e['Name'] not in al]; byname={e['Name']:e for e in reg}
UNST={'now','time::now','today','random','random_int','id::uuid'}
S='stdlib'
for e in base:
    n=e['Name']; src=n+'('+', '.join(T[n])+')'
    if n in UNST: src='type_of('+src+')'
    add(S,n+' ordinary',src)
for a,b in al.items(): add(S,f'{a} is {b}',a+'('+', '.join(T[b])+')')
for i,s in enumerate(EXTRA): add(S,f'{re.match(r"[A-Za-z0-9_:]+",s).group(0)} more {i+1}',s)
for n,s in {'case sharp s':'upper("straße")','case ligature':'upper("ﬁ")','case final sigma':'lower("ΑΣ")','case dotted I':'lower("İ")','case digraph':'title_case("ǆ")','len emoji family':'len("👨\u200d👩\u200d👧")','trim zero width':'trim("\u200ba")','zone fixed offset stays':'dt_add("2026-03-07T12:00:00-06:00", 1, "day")','zone named moves':'dt_add(dt_in_zone("2026-03-07T17:00:00Z", "America/New_York"), 1, "day")','zone named hours':'dt_add(dt_in_zone("2026-03-07T17:00:00Z", "America/New_York"), 24, "hours")','date past 9999':'dt_add("9999-12-31", 1, "day")','date far away':'dt_add("2026-01-01", 1e18, "days")','unix far away':'from_unix(1e18)','date leap second':'as_datetime("2016-12-31T23:59:60Z")','date five digits':'as_datetime("10000-01-01")','date short':'as_datetime("2026-1-5")','int text too big':'as_int("9223372036854775808")','replace over the text limit':'len(replace(repeat("a", 5000), "a", repeat("b", 5000)))'}.items(): add(S,n,s)
for n,s in {'windows limit':'windows(range(0, 100000), 50000)','format_percent decimals limit':'format_percent(0.5, 200)','pad_left limit':'pad_left("a", 20000000)','pad_right limit':'pad_right("a", 20000000)','join limit':'join(range(0, 10), repeat("a", 4000000))','path::delete limit':'path::delete({}, repeat("a.", 64) ++ "a")','path::flatten limit':'path::flatten(path::set(path::set({}, repeat("a.", 63) ++ "a", 1), "b", 1) | (o => {a: {a: o}}))','deep_merge limit':'let o = path::set({}, repeat("a.", 63) ++ "a", {b: {c: 1}}) in deep_merge({z: {z: o}}, {z: {z: o}})','json::stringify limit':'json::stringify({a: {a: path::set({}, repeat("a.", 63) ++ "a", 1)}})','json::stringify size limit':'json::stringify(repeat("a", 16777216))','concat of texts in join is fine':'join(["a"], repeat("a", 4000000))'}.items(): add(S,n,s)
A='stdlib_arguments'
WR={'null':'null','empty text':'""','empty list':'[]','empty object':'{}','text':'"abc"','bool':'true','negative':'-1.5'}
for e in base:
    n=e['Name']; args=T[n]
    for i in range(len(args)):
        for w,ws in WR.items():
            b=list(args); b[i]=ws; src=n+'('+', '.join(b)+')'
            if n in UNST: src='type_of('+src+')'
            add(A,f'{n} argument {i+1} {w}',src)
    if n not in('DEBUG','PRINT'):
        if e['Min']>0: add(A,f'{n} too few',n+'('+', '.join((args+['1']*9)[:e['Min']-1])+')')
        if e['Max']>=0: add(A,f'{n} too many',n+'('+', '.join((args+['1']*9)[:e['Max']+1])+')')
# ---------- limits
Q='limits'
R0='let abs = (m => if m <= 0 then "done" else abs(m - 1)) in abs('
for n,s,k in [('nesting ok','('*255+'1'+')'*255,{}),('nesting too deep','('*256+'1'+')'*256,{}),('list nesting too deep','['*300+']'*300,{}),('not nesting too deep','!'*300+'true',{}),('chain of 256','+'.join(['1']*256),{}),('chain of 257','+'.join(['1']*257),{}),('or chain of 257',' or '.join(['false']*257),{}),('type nesting too deep','fn f(x: '+'record { a: '*300+'int'+' }'*300+') -> any => 1',{'call':'t::f'}),
 ('call depth default ok',R0+'999)',{}),('call depth default over',R0+'1000)',{}),('call depth set ok',R0+'9)',{'max_depth':10}),('call depth set over',R0+'10)',{'max_depth':10}),('try does not catch depth','try '+R0+'5000) catch 1',{}),
 ('time','range(0, 100000) | map(x => range(0, 1000) | sum) | len',{'timeout_ms':20}),('try does not catch time','try (range(0, 100000) | map(x => range(0, 1000) | sum) | len) catch 0',{'timeout_ms':20}),
 ('text at the limit','len(repeat("a", 16777216))',{}),('text over ++','repeat("a", 16777216) ++ "b"',{}),('text over +','repeat("a", 16777216) + "b"',{}),('text over in braces','let s = repeat("a", 16777216) in "{s}b"',{}),('try catches size','try (repeat("a", 16777216) ++ "b") catch "caught"',{}),
 ('list over spread','let r = range(0, 6000000) in len([...r, ...r])',{}),('list over concat','let r = range(0, 6000000) in len(concat(r, r))',{}),('range over','range(0, 10000001)',{}),('json depth ok','json::parse(repeat("[", 64) ++ repeat("]", 64)) | len',{}),('json depth over','json::parse(repeat("[", 65) ++ repeat("]", 65))',{}),('path depth over','path::set({}, repeat("a.", 64) ++ "a", 1)',{}),('text nesting ok','"{'*64+'1 + 1'+'}"'*64,{}),('text nesting over','"{'*65+'1 + 1'+'}"'*65,{})]: add(Q,n,s,**k)

# ================= run
MARK={}  # (file,name) -> dict(id,rust=,lotaki=)
def mark(f,n,id,rust=None,lotaki=None):
    MARK[(f,n)]=dict(id=id,**({'rust':rust} if rust else {}),**({'lotaki':lotaki} if lotaki else {}))
exec(open(os.path.join(_DTL_DIR,'marks.py'),encoding='utf-8').read())
total=0; marked=0; bad=[]; used=set(); FLT=re.compile(r'\b(correlation|covariance|cv|ewma|histogram|hypot|lerp|linreg|outlier_bounds|percentile|quantile|median|stdev|variance|sum_squares|z_score|sin|cos|tan|atan2|exp|log|log10|log2|power|sqrt|round|moving_avg|avg|avg_by|normalize|duration_between)\(')
os.makedirs(OUT,exist_ok=True)
def clean(o):
    o=json.loads(json.dumps(o))
    if 'error' in o: 
        o['error'].pop('message',None); o.pop('value',None)
        if o['error']['stage']=='run': o['error'].pop('line',None); o['error'].pop('column',None)
    return o
STATS={}
for f,cs in files.items():
    seen=set()
    r1,r2,r3=go(cs,'run160'),go(cs,'run160'),go(cs,'runfix')
    out=[]
    for c,a,b,x in zip(cs,r1,r2,r3):
        assert c['name'] not in seen,(f,c['name']); seen.add(c['name'])
        k=(f,c['name']); m=MARK.get(k); 
        if 'bad' in a or (a.get('error',{}).get('kind')=='UNCLASSIFIED'): bad.append((k,c['source'][:80],a)); continue
        a_,b_,x_=clean(a),clean(b),clean(x)
        o={kk:v for kk,v in c.items() if not kk.startswith('_')}
        stable=a_==b_
        if stable: o['go']=a_
        else: o['go']={'unstable':True}
        fixmsg=x.get('error',{}).get('message','')
        off=re.search(r'did you mean "(\w+)" instead',fixmsg)
        if stable and x_!=a_:
            id_=c.get('_id') or ('G1' if 'interp' in c['name'] else 'G2' if c['name']=='cr_ends_comment' else 'D1')
            o['differs']=id_; o['rust']=x_
        if f=='leftover':
            if off or c.get('_cor'):
                o.setdefault('rust',x_)
                if 'error' in o['rust']:
                    if c.get('_cor'): o['rust']['error']['correction']=c['_cor']
                if (off.group(1) if off else None)!=c.get('_cor'): c['_branch']=1; print('CORRECTION differs from branch:',c['name'],'branch',off and off.group(1),'spec',c.get('_cor'))
        if m:
            used.add(k); o['differs']=m['id']
            if 'rust' in m: o['rust']=m['rust']
            if 'lotaki' in m: o['lotaki']=m['lotaki']
        gj=json.dumps(o['go'])
        if '$bytes' in gj and not m: o['differs'],o['rust']='P5',err('bad_value')
        if re.search(r'"\$datetime": "(\d{5,}|-)',gj) and not m: o['differs'],o['rust']='P6',err('bad_value')
        if not stable and 'rust' not in o: bad.append((k,'UNSTABLE',a_,b_))
        if FLT.search(c['source']) and '$float' in json.dumps(o['go']): o['close']=1e-12
        if f=='stdlib':
            nondet=tag_nondeterministic(o)
            if nondet: o['nondeterministic']=nondet
        if 'differs' in o: marked+=1
        out.append(o)
    total+=len(out)
    path=os.path.join(OUT,f+'.json')
    write_canonical_case_file(path,{'format':1},out)
    STATS[f]=(len(out),sum('differs' in o for o in out))
for k in MARK:
    if k not in used: print('MARK NOT USED',k)
print(len(bad),'bad'); [print(str(b)[:300]) for b in bad[:60]]
if bad:
    print(f'{len(bad)} bad cases',file=sys.stderr)
    raise SystemExit(1)
print(STATS); print(total,marked)
json.dump(STATS,open(STATS_PATH,'w',encoding='utf-8'),sort_keys=True)
