FORMS=r'''1 + if t then 1 else 2 + 5
1 + let y = 2 in y * 3
1 + try 1/0 catch 2 + 3
1 + match a: when 1 => 5 when _ => 6
not if t then f else t
-if t then 1 else 2
xs | map(fn(x: int) => x)
if t: 1
for x in xs => x
match a: when 1, 2 => 5 when _ => 6
match a:\nwhen 1 => 5\nwhen _ => 6
match a:\n  when 1 =>\n    5\n  when _ => 6
match a:\n  when 1 => 5\n\n  -- c\n  when _ => 6
match a:\n  when _ => 6\n+ 1
(match a:\n  when _ => 6\n) + 1
{a: 1}.a
range(3)[1]
"abc"[0]
"abc".x
xs.0
o . b
o.\nb
a +\n\n\n1
if t\nthen 1 else 2
if t then\n1 else 2
if t then 1 else\n2
if t then 1\nelse 2
(if t then 1\nelse 2)
let y =\n2 in y
let y = 2 in\ny
let y = 2\nin y
let y = 2\ny
let y: int = 2 in y
let type = 2 in 1
max(1\n, 2)
max (1, 2)
o.b (1)
o ["b"]
{a: 1, ...}
{"{a}": 1}
{a: x => x}
{...o.b, ...{c: 6}}
max(...xs)
raise "a" ++ "b"
raise "x" | upper
try raise "x" | upper catch 2
query(\n"x")
query "x"
query()
query("a","b")
app::query("x")
a::b
xs | app::x::y(1)
xs | (len)
xs | if t then (x => 1) else (x => 2)
xs | len ?? 3
xs |> len
"{"
"a{ }"
"{a | to_string}"
"{if t then "x" else "y"}"
"{a}}"
"{{a}}"
{-1}
{- 1 -} 2
a and\nt
not\nt
-\na
a in\nxs
[1\n,2]
{a:\n1}
{a\n:1}
xs[\n0]
xs[0\n]
(1\n)
() == null
let g = () => 1 in g()
xs | filter(>1)
xs | filter(>= -1)
xs | map((x) => x)
match a: when a..a => 1 when _ => 0
match a: when 1.0..2 => 1 when _ => 0
match a: when o.b => 1 when _ => 0
match a: when len(xs) => 1 when _ => 0
match a: when -a => 1 when _ => 0
match a: when not 1 => 1 when _ => 0
max(1, 2,)
[1, 2,]
{a: 1,}
xs | (v => v)
1 @
"é" @
(x, y => x)
xs | filter(> 1 and t)
if t then f\nand t
map([1], (x, y) => y)'''.split('\n')
FFORMS=[x.strip('\n') for x in '''fn f() -> int: 1
#
fn f() -> int: return 1
#
fn f() -> int:

  -- c

  1

#
fn f() -> int:
  let x =
    1
  x
#
fn f() -> int:
  let r = for x in [1]:
    x
  r
#
fn f() -> int:
  return
#
fn f() -> int:
  if true then 1
  else 2
  3
#
fn f() -> any:
  use a::b
  1
#
fn f() -> any => 1

type T = int
#
fn f() -> any => 1
fn f() -> any => 2
#
fn f(x: a::b) -> any => 1
#
fn f(x: int?) -> any => 1
#
fn f(x: record {}) -> any => 1
#
fn f(x?: int) -> any => 1
#
fn a::f() -> any => 1
#
fn f(a: int = 1, b: int) -> any => b
#
fn f(a: int, a: int) -> any => a
#
fn f() -> any:
  [1, 2]
    | len
#
fn f() -> any:
  let a = 1  let b = 2  a + b
#
fn f() -> any:
  use lib let b = 2 return b
#
fn f() -> any:
  fn g(x: int) -> int => x
  1
#
fn f() -> any:
  let x = {
    a: 1
  }.a
  x
#
fn f() -> any:
   [
  1,
  2
   ]
'''.split('\n#\n')]

FFORMS+=['fn f(a: int,) -> any => a','fn f() -> any:\n\tlet x = 1\n    x','fn f() -> any:\n  let g = fn(x): return x\n  9']

FORMS+=[a for k in 'fn let return if then else when match try catch and or not true false null query for in raise use record type'.split() for a in (f'{{{k}: 1}}',f'{{{k}: 1}}.{k}')]
FORMS+=['[\\n  1,\\n  2]','max(1,\\n  2) +\\n  1','max(1,\\n  2) +\\n1','[1\\n,]']
FFORMS+=['fn f() -> any:\n  let a = [\n    1,\n    2]\n  a','fn f() -> any:\n  let a = [\n    1,\n    2\n  ]\n  a','fn f() -> any:\n  let a = [\n    1,\n    2]\n\nfn g() -> any => 7','fn f() -> any:\n  let r = for x in [1]:\n\n  r']

FORMS+=['match a: when (a) => 1 when _ => 0','match a: when ((a)) => 1 when _ => 0','if\\nt then 1 else 2','let y =\\n  2 in\\n  y']

FORMS+=['try 1/0\\ncatch 2','raise\\n1','for\\nx in xs: x','xs | fn(x\\n) => x']

FFORMS+=['fn h(a: int) -> int: a * 2\nfn f() -> int => h(4)','fn h(a: int) -> int => a * 2\nfn f() -> int => h(4)']
