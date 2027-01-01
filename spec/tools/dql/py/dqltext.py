"""Reference reader and writer for DQL text. Used only to prove the grammar."""
import json, re, math

class Err(Exception):
    def __init__(s, kind, msg, pos=0):
        super().__init__(f"{kind}: {msg} at {pos}"); s.kind = kind; s.pos = pos

OPS = ['->', '==', '!=', '>=', '<=', '=', '>', '<', '!', '(', ')', ',', '|', '-', '@', '[', ']', ':', '*', '.', '+', ';', '%', '/', '&', '^', '~', '?', '\\', '#', '}']
CMP = {'==','!=','>','<','>=','<='}
WORDOPS = {'like','not_like','ilike','not_ilike','starts_with','ends_with','contains','istarts_with','iends_with','icontains','in','not_in','is_null','is_not_null','between'}
AGG = 'COUNT COUNT_DISTINCT SUM AVG MIN MAX STDEV VARIANCE MEDIAN PERCENTILE FIRST LAST ARRAY_AGG STRING_AGG COUNTIF SUMIF EXPR'.split()
# words a writer puts in quotes when they are names
RESERVED = set('''and or not is in null true false as by asc desc nulls first last with method value to into include prefix drop
 keep on over orderby partitionby select where limit skip then else from when all any json expr reduce reads writes returning set rows
 index keepempty fill bins min max count start end tz origin tolerance left right inner full cross backward forward nearest
 cache message overall replace formula onerror budget for depth out both rule via within carry groupby ratio seed mode pure args literal
 capability dataset each per interval source update insert upsert delete param given option except step bytes ms path'''.split())

class Tok:
    __slots__ = ('k', 'v', 'p', 'e')
    def __init__(s, k, v, p, e): s.k, s.v, s.p, s.e = k, v, p, e
    def __repr__(s): return f"{s.k}:{s.v}"

def lex(src, colon=True):
    out = []; i = 0; n = len(src)
    while i < n:
        c = src[i]; st = i
        if c.isspace(): i += 1; continue
        if src.startswith('--', i):
            while i < n and src[i] != '\n': i += 1
            continue
        if c.isalpha() or c == '_':
            i += 1
            while i < n and (src[i].isalpha() or src[i].isdigit() or src[i] in '_.:'): i += 1
            out.append(Tok('word', src[st:i], st, i)); continue
        if c.isdigit() or (c == '-' and i + 1 < n and src[i+1].isdigit()):
            i += 1
            while i < n and (src[i].isdigit() or src[i] == '.'): i += 1
            t = src[st:i]
            if t.count('.') > 1: raise Err('bad_number', t, st)
            if '.' in t: v = float(t)
            else:
                v = int(t)
                if not -2**63 <= v < 2**63: raise Err('bad_number', 'whole number too large', st)
            out.append(Tok('num', v, st, i)); continue
        if c == '"':
            i += 1
            while i < n and src[i] != '"': i += 2 if src[i] == '\\' else 1
            if i >= n: raise Err('open_text', 'text not closed', st)
            v = src[st+1:i]; i += 1
            if v.endswith('\\"'): raise Err('bad_escape', 'ends in an escaped quote', st)
            out.append(Tok('str', v, st, i)); continue
        if c == "'":
            i += 1; b = []
            while True:
                if i >= n: raise Err('open_text', 'text not closed', st)
                if src[i] == "'": i += 1; break
                if src[i] == '\\':
                    d = src[i+1:i+2]
                    if d in ("'", '\\'): b.append(d); i += 2
                    elif d in 'nrt' and d: b.append({'n':'\n','r':'\r','t':'\t'}[d]); i += 2
                    elif d == 'u':
                        m = re.compile(r'\{([0-9A-Fa-f]{1,6})\}').match(src, i+2)
                        if not m: raise Err('bad_escape', 'u', i)
                        b.append(chr(int(m[1], 16))); i = m.end()
                    else: raise Err('bad_escape', d, i)
                else: b.append(src[i]); i += 1
            out.append(Tok('lit', ''.join(b), st, i)); continue
        if c == '`':
            j = i
            while j < n and src[j] == '`': j += 1
            f = j - i
            if f == 1:
                e = src.find('`', j)
                if e < 0: raise Err('open_text', 'backtick not closed', st)
                v = src[j:e]; i = e + 1
            else:
                m = re.compile('(?<!`)' + '`'*f + '(?!`)').search(src, j)
                if not m or src[j] != ' ' or src[m.start()-1] != ' ' or m.start()-1 <= j: raise Err('open_text', 'fence', st)
                v = src[j+1:m.start()-1]; i = m.end()
            out.append(Tok('raw', v, st, i)); continue
        if c == '{' :
            try: v, e = json.JSONDecoder().raw_decode(src, i)
            except ValueError: raise Err('bad_json', 'object', st)
            out.append(Tok('json', v, st, e)); out[-1].v = (v, src[st:e]); i = e; continue
        if c == '$':
            m = re.compile(r'\$([A-Za-z_][A-Za-z0-9_]*)').match(src, i)
            if not m: raise Err('unexpected', '$', st)
            i = m.end(); out.append(Tok('par', m[1], st, i)); continue
        for o in OPS:
            if src.startswith(o, i):
                out.append(Tok('op', o, st, i + len(o))); i += len(o); break
        else: raise Err('unexpected', c, st)
    out.append(Tok('end', '', n, n))
    return out

PARAM = re.compile(r'^\$[A-Za-z_][A-Za-z0-9_]*$')
def lit(v):
    "a text that has to stay a text"
    return {'$text': v} if isinstance(v, str) and PARAM.match(v) else v

class P:
    def __init__(s, src): s.src = src; s.t = lex(src); s.i = 0
    @property
    def c(s): return s.t[s.i]
    def nx(s): t = s.t[s.i]; s.i += 1; return t
    def bad(s, what='', kind=None):
        t = s.c
        raise Err(kind or ('missing' if t.k == 'end' or (t.k == 'op' and t.v in '|)') else 'unexpected'), what + ' got ' + repr(t), t.p)
    def isop(s, v): return s.c.k == 'op' and s.c.v == v
    def op(s, v):
        if s.isop(v): s.i += 1; return True
        return False
    def need(s, v):
        if not s.op(v): s.bad('expected ' + v)
    def isw(s, *w): return s.c.k == 'word' and s.c.v.lower() in w
    def w(s, *w):
        if s.isw(*w): return s.nx().v.lower()
        return None
    def needw(s, *w):
        r = s.w(*w)
        if not r: s.bad('expected ' + '/'.join(w))
        return r
    def name(s):
        if s.c.k in ('word', 'str', 'raw', 'lit'): return s.nx().v
        s.bad('expected a name')
    def names(s):
        r = [s.name()]
        while s.op(','): r.append(s.name())
        return r
    def ids(s):
        t = s.nx()
        if t.k != 'word' or not re.match(r'^[A-Za-z_][A-Za-z0-9_]*$', t.v): s.i -= 1; s.bad('expected an id')
        return t.v
    def raw(s):
        if s.c.k != 'raw': s.bad('expected an expression in backticks')
        if not s.c.v.strip(): s.bad('empty expression', 'missing')
        return s.nx().v
    def int(s):
        if s.c.k == 'par': return '$' + s.nx().v
        if s.c.k == 'num' and isinstance(s.c.v, int): return s.nx().v
        s.bad('expected a whole number')
    def num(s):
        if s.c.k == 'par': return '$' + s.nx().v
        if s.c.k == 'num': return s.nx().v
        s.bad('expected a number')
    def text(s):
        if s.c.k == 'par': return '$' + s.nx().v
        if s.c.k in ('str',): return s.nx().v
        if s.c.k == 'lit': return lit(s.nx().v)
        s.bad('expected a text')
    def value(s, bare=True):
        t = s.c
        if t.k == 'num': s.i += 1; return t.v
        if t.k == 'str': s.i += 1; return t.v
        if t.k == 'lit': s.i += 1; return lit(t.v)
        if t.k == 'par': s.i += 1; return '$' + t.v
        if t.k == 'json': s.i += 1; return t.v[1] if bare else t.v[0]
        if t.k == 'raw' and bare: s.i += 1; return '`' + t.v + '`'
        if t.k == 'word':
            l = t.v.lower()
            if l == 'json' and s.t[s.i+1].k == 'json': s.i += 2; return s.t[s.i-1].v[0]
            if l == 'json' and s.t[s.i+1].k == 'op' and s.t[s.i+1].v == '[': s.i += 1; return s.arr()
            if l in ('true', 'false', 'null'): s.i += 1; return {'true': True, 'false': False, 'null': None}[l]
            if bare: s.i += 1; return t.v
            s.bad('bare word', 'bare_word')
        s.bad('expected a value')
    def arr(s):
        p = s.c.p
        try: v, e = json.JSONDecoder().raw_decode(s.src, p)
        except ValueError: raise Err('bad_json', 'list', p)
        while s.c.p < e and s.c.k != 'end': s.i += 1
        return v
    def lst(s):
        s.need('('); r = []
        while not s.isop(')'):
            r.append(s.value()); s.op(',')      # commas are optional, as in Go
            if s.c.k == 'end': s.bad('expected )')
        s.i += 1; return r
    # conditions
    def cond(s, d=0):
        a = [s.conj(d)]
        while s.w('or'): a.append(s.conj(d))
        return a[0] if len(a) == 1 else {'or': a}
    def conj(s, d):
        a = [s.neg(d)]
        while s.w('and'): a.append(s.neg(d))
        return a[0] if len(a) == 1 else {'and': a}
    def neg(s, d):
        if d > 64: s.bad('nesting', 'too_deep')
        if s.w('not'): return {'not': s.neg(d+1)}
        if s.op('('): r = s.cond(d+1); s.need(')'); return r
        if s.c.k == 'raw': return {'expr': s.raw()}
        f = s.name(); t = s.c
        if t.k == 'op' and t.v in CMP: s.i += 1; return {'field': f, 'op': t.v, 'value': s.value()}
        if s.w('is'):
            n = s.w('not'); s.needw('null'); return {'field': f, 'op': 'is_not_null' if n else 'is_null'}
        if t.k == 'word' and t.v.lower() in WORDOPS:
            o = s.nx().v.lower()
            if o in ('is_null', 'is_not_null'): return {'field': f, 'op': o}
            if o == 'between':
                a = s.value(); s.needw('and'); return {'field': f, 'op': o, 'value': [a, s.value()]}
            if o in ('in', 'not_in'):
                if s.isop('('): return {'field': f, 'op': o, 'value': s.lst()}
                if s.c.k == 'par': return {'field': f, 'op': o, 'value': s.value()}
                s.bad('expected a list')
            return {'field': f, 'op': o, 'value': s.value()}
        s.bad('expected an operator', 'unknown_operator' if t.k in ('op', 'word') and t.v not in ('|', ')') else 'missing')
    def order(s):
        r = []
        while True:
            if s.isw('expr') and s.t[s.i+1].k == 'raw': s.i += 1; k = {'expr': s.raw()}
            else: k = {'field': s.name()}
            k['dir'] = s.w('asc', 'desc') or 'asc'
            if s.w('nulls'): k['nulls'] = s.needw('first', 'last')
            r.append(k)
            if not s.op(','): return r
    def pipe(s):
        s.need('('); r = []
        if s.op(')'): return r
        s.op('|')
        while True:
            r.append(s.stage())
            if s.op(')'): return r
            s.need('|')
    def stage(s):
        idn = frm = None
        if s.op('@'): idn = s.ids()
        if s.isw('from'): s.i += 1; s.need('@'); frm = s.ids()
        t = s.nx()
        if t.k != 'word': s.i -= 1; s.bad('expected a step')
        f = STEPS.get(t.v.lower())
        if not f: raise Err('unknown_step', t.v, t.p)
        b = f(s)
        r = {'op': b.pop('op')}
        if idn: r['id'] = idn
        if frm: r['from'] = frm
        r.update(b); return r

STEPS = {}
def step(*n):
    def d(f):
        for x in n: STEPS[x.lower()] = f
        return f
    return d
def clauses(s, r, table):
    seen = set()
    while s.c.k == 'word' and s.c.v.lower() in table:
        p = s.c.p; k = s.nx().v.lower()
        if k in seen: raise Err('repeated', k, p)
        seen.add(k); table[k](r)
    return r
def put(k, f): return lambda r: r.__setitem__(k, f())

@step('where', 'filter')
def _(s): return {'op': 'filter', 'where': s.cond()}
@step('select')
def _(s):
    if s.isw('except') and s.t[s.i+1].k in ('word', 'str', 'raw', 'lit') and s.t[s.i+1].v != 'as': s.i += 1; return {'op': 'project', 'drop': s.names()}
    r = []
    while True:
        if s.op('*'): r.append({'field': '*'})
        else:
            n = s.name()
            if s.op('='): r.append({'expr': s.raw(), 'as': n})
            elif s.w('as'): r.append({'field': n, 'as': s.name()})
            else: r.append({'field': n})
        if not s.op(','): return {'op': 'project', 'select': r}
@step('rename')
def _(s):
    m = {}
    while True:
        p = s.c.p; a = s.name(); s.need('->'); b = s.name()
        if a in m or b in m.values(): raise Err('duplicate_name', a, p)
        m[a] = b
        if not s.op(','): return {'op': 'rename', 'map': m}
@step('drop')
def _(s): return {'op': 'drop', 'columns': s.names()}
def fmt(v): return repr(v) if isinstance(v, float) and not v.is_integer() else str(int(v)) if isinstance(v, (int, float)) else v
@step('compute')
def _(s):
    r = {'op': 'compute', 'as': s.name()}; s.need('=')
    if s.isw('formula'): s.i += 1; r['kind'] = 'formula'; r['formula'] = s.raw()
    elif s.c.k in ('num', 'str'): r['expr'] = fmt(s.nx().v)
    else: r['expr'] = s.raw()
    return r
@step('sheet')
def _(s):
    fs = []
    while True:
        n = s.name(); s.need('=')
        fs.append({'as': n, 'reduce': s.raw()} if s.w('reduce') else {'as': n, 'expr': s.raw()})
        if not s.op(','): break
    return clauses(s, {'op': 'sheet', 'formulas': fs}, {'onerror': put('onError', lambda: s.needw('fail', 'null')), 'budget': put('columnBudgetBytes', s.int)})
@step('transform')
def _(s):
    c = []
    while True:
        n = s.name()
        if s.w('from'): c.append({'as': n, 'from': s.name()})
        else: s.need('='); c.append({'as': n, 'expr': s.raw()})
        if not s.op(','): break
    return clauses(s, {'op': 'transform', 'compute': c}, {'drop': put('drop', s.names), 'replace': put('replace', lambda: True)})
@step('cast')
def _(s):
    c = []
    while True:
        k = {'field': s.name()}; s.needw('to'); k['to'] = s.needw('int', 'float', 'bool', 'string', 'timestamp')
        if s.w('or'): k['onError'] = s.needw('null', 'skip', 'fail')
        c.append(k)
        if not s.op(','): return {'op': 'cast', 'casts': c}
@step('dropNulls', 'drop_nulls')
def _(s):
    r = {'op': 'dropNulls'}
    def end():
        n = s.t[s.i+1]; return n.k == 'end' or (n.k == 'op' and n.v in ('|', ')'))
    if s.c.k == 'end' or s.isop('|') or s.isop(')'): return r
    if s.op('*'): pass
    else: r['columns'] = s.names()
    if s.isw('any', 'all'): r['any'] = s.nx().v.lower() == 'any'
    return r
@step('fillNulls', 'fill_nulls')
def _(s):
    r = {'op': 'fillNulls'}
    if not s.isw('with', 'method'): r['columns'] = s.names()
    if s.w('with'): r['method'] = 'value'; r['value'] = s.value()
    else:
        s.needw('method'); r['method'] = {'lastvalue': 'lastValue', 'nextvalue': 'nextValue'}.get(s.c.v.lower() if s.c.k == 'word' else '', s.c.v)
        if r['method'] not in ('value', 'zero', 'mean', 'lastValue', 'nextValue'): s.bad('method', 'unknown_word')
        s.i += 1
        if s.w('value'): r['value'] = s.value()
    return clauses(s, r, {'partitionby': put('partitionBy', s.names), 'orderby': put('orderBy', s.order)})
@step('flatten')
def _(s): return clauses(s, {'op': 'flatten', 'field': s.name()}, {'as': put('as', s.name), 'index': put('indexAs', s.name), 'keepempty': put('preserveEmpty', lambda: True)})
@step('unnestObject', 'unnest_object')
def _(s): return clauses(s, {'op': 'unnestObject', 'field': s.name()}, {'prefix': put('prefix', s.name), 'drop': put('drop', lambda: True)})
@step('nest')
def _(s):
    s.needw('by'); r = {'op': 'nest', 'by': s.names()}; s.needw('into'); r['into'] = s.name()
    if s.w('include'): r['include'] = s.names()
    return r
@step('pivot')
def _(s):
    r = {'op': 'pivot', 'columnKey': s.name()}; s.need(','); v = s.name()
    if s.op('('):
        r['aggregate'] = v.lower(); v = s.name(); s.need(')')
        if r['aggregate'] not in ('sum', 'avg', 'count', 'min', 'max', 'first', 'last'): raise Err('unknown_function', r['aggregate'], s.c.p)
    r['valueField'] = v
    if s.w('for'): r['rowKeys'] = s.names()
    elif not s.isw('single'): s.bad('expected for')
    else: s.i += 1
    return clauses(s, r, {'fill': put('fillValue', s.value), 'prefix': put('prefix', s.name)})
@step('unpivot')
def _(s):
    r = {'op': 'unpivot'}
    if not (s.isw('to') and s.t[s.i+1].v == '('): r['valueCols'] = s.names()
    s.needw('to'); s.need('('); r['nameAs'] = s.name(); s.need(','); r['valueAs'] = s.name(); s.need(')')
    if s.w('keep'): r['idCols'] = s.names()
    return r
@step('distinct')
def _(s): return {'op': 'distinct', 'by': s.names()} if s.w('by') else {'op': 'distinct'}
@step('dedupe')
def _(s):
    s.w('by'); return clauses(s, {'op': 'dedupe', 'by': s.names()}, {'keep': put('keep', lambda: s.needw('first', 'last')), 'orderby': put('orderBy', s.order)})
@step('sample')
def _(s):
    r = {'op': 'sample'}
    if s.w('ratio'): r['ratio'] = s.num()
    else: r['n'] = s.int()
    return clauses(s, r, {'seed': put('seed', s.int), 'method': put('method', lambda: s.needw('random', 'systematic'))})
@step('assert')
def _(s):
    r = {'op': 'assert', 'expr': s.raw()}
    return clauses(s, r, {'overall': put('scope', lambda: 'overall'), 'message': put('message', s.text)})
@step('timeBucket', 'time_bucket')
def _(s):
    r = {'op': 'timeBucket', 'field': s.name()}; s.needw('by'); r['interval'] = s.text(); s.needw('as'); r['as'] = s.name()
    return clauses(s, r, {'tz': put('tz', s.text), 'origin': put('origin', s.text)})
@step('gapfill')
def _(s):
    r = {'op': 'gapfill', 'field': s.name()}; s.needw('by'); r['interval'] = s.text()
    def m():
        w = s.needw('null', 'zero', 'lastvalue'); r['method'] = 'lastValue' if w == 'lastvalue' else w
        return r['method']
    def v(): r['method'] = 'value'; return s.value()
    return clauses(s, r, {'start': put('start', s.text), 'end': put('end', s.text), 'method': put('method', m), 'with': put('value', v), 'groupby': put('groupBy', s.names), 'carry': put('carry', s.names)})
@step('sort')
def _(s): return {'op': 'sort', 'by': s.order()}
@step('limit')
def _(s): return {'op': 'limit', 'n': s.int()}
@step('skip')
def _(s): return {'op': 'skip', 'n': s.int()}
@step('topPerGroup', 'top_per_group')
def _(s):
    r = {'op': 'topPerGroup', 'n': s.int()}
    if s.w('by'): r['partitionBy'] = s.names()
    s.needw('orderby'); r['by'] = s.order(); return r
@step('groupBy', 'group_by')
def _(s): return {'op': 'groupBy', 'keys': s.names()}
@step('aggregate')
def _(s):
    a = []
    while True:
        p = s.c.p
        if s.isw('expr') and s.t[s.i+1].k == 'raw': s.i += 1; g = {'fn': 'EXPR', 'expr': s.raw()}
        else:
            fn = s.name().upper()
            if fn not in AGG: raise Err('unknown_function', fn, p)
            g = {'fn': fn}; s.need('(')
            if s.isw('expr') and s.t[s.i+1].k == 'raw': s.i += 1; g['expr'] = s.raw()
            else:
                g['field'] = '*' if s.op('*') else s.name()
            args = []
            while s.op(','):
                if s.isw('expr') and s.t[s.i+1].k == 'raw': s.i += 1; g['expr'] = s.raw()
                else: args.append(s.value(False))
            if args: g['args'] = args
            s.need(')')
        s.needw('as'); g['as'] = s.name(); a.append(g)
        if not s.op(','): break
    r = {'op': 'aggregate', 'aggs': a}
    if s.w('by'): r['keys'] = s.names()
    return r
@step('histogram')
def _(s):
    r = {'op': 'histogram', 'field': s.name()}
    if not s.op(','): s.needw('bins')
    r['bins'] = s.int()
    return clauses(s, r, {'min': put('min', s.num), 'max': put('max', s.num), 'count': put('asCount', s.name), 'start': put('asStart', s.name), 'end': put('asEnd', s.name)})
WIN = ('row_number', 'rank', 'dense_rank', 'lag', 'lead', 'first_value', 'last_value')
@step('window')
def _(s):
    p = s.c.p; fn = s.name().lower()
    if fn not in WIN: raise Err('unknown_function', fn, p)
    r = {'op': 'window', 'fn': fn}; s.need('(')
    if not s.isop(')'):
        r['field'] = s.name()
        while s.op(','):
            k = s.needw('offset', 'default'); r[k] = s.int() if k == 'offset' else s.value()
    s.need(')')
    if s.w('over'):
        s.need('('); clauses(s, r, {'partitionby': put('partitionBy', s.names), 'orderby': put('orderBy', s.order)}); s.need(')')
    s.needw('as'); r['as'] = s.name(); return r
def side(s, r, extra={}):
    def wh(): s.need('('); c = s.cond(); s.need(')'); return c
    t = {'as': put('as', s.name), 'select': put('select', s.names), 'where': put('where', wh), 'limit': put('limit', s.int)}
    t.update(extra); return clauses(s, r, t)
@step('lookup')
def _(s):
    r = {'op': 'lookup', 'dataset': s.name()}; s.needw('on'); a = s.name(); s.need('=='); r['on'] = {'left': a, 'right': s.name()}
    return side(s, r, {'left': put('mode', lambda: 'left'), 'inner': put('mode', lambda: 'inner'), 'cache': put('cacheTtlMs', s.int)})
@step('join')
def _(s):
    t = s.needw('inner', 'left', 'right', 'full'); r = {'op': 'join', 'type': t, 'dataset': s.name()}; s.needw('on'); a = s.name(); s.need('=='); r['on'] = {'left': a, 'right': s.name()}
    return side(s, r)
@step('asofJoin', 'asof_join')
def _(s):
    r = {'op': 'asofJoin', 'dataset': s.name()}; s.needw('on'); r['leftTime'] = s.name(); s.need('=='); r['rightTime'] = s.name()
    if s.w('by'): r['leftKey'] = s.name(); s.need('=='); r['rightKey'] = s.name()
    return side(s, r, {'backward': put('direction', lambda: 'backward'), 'forward': put('direction', lambda: 'forward'), 'nearest': put('direction', lambda: 'nearest'), 'tolerance': put('tolerance', s.text)})
@step('crossJoin', 'cross_join')
def _(s): return side(s, {'op': 'crossJoin', 'dataset': s.name()})
def sources(s):
    a = [{'pipe': s.pipe()}]
    while s.op(','): a.append({'pipe': s.pipe()})
    return a
@step('intersect')
def _(s):
    r = {'op': 'intersect', 'sources': sources(s)}
    if s.w('by'): r['by'] = s.names()
    return r
@step('except')
def _(s):
    r = {'op': 'except', 'left': {'pipe': s.pipe()}}; s.need(','); r['right'] = {'pipe': s.pipe()}
    if s.w('by'): r['by'] = s.names()
    return r
@step('merge')
def _(s): return {'op': 'merge', 'sources': sources(s)}
@step('branch')
def _(s):
    r = {'op': 'branch', 'when': s.raw()}; s.needw('then'); r['then'] = s.pipe()
    if s.w('else'): r['else'] = s.pipe()
    return r
@step('tap')
def _(s): return {'op': 'tap', 'label': s.name()} if s.c.k in ('word', 'str', 'lit') else {'op': 'tap'}
def obj(s):
    if s.c.k != 'json': s.bad('expected {')
    return s.nx().v[0]
@step('callFunction', 'call_function')
def _(s):
    r = {'op': 'callFunction', 'name': s.name()}
    def mode():
        w = s.needw('perrow', 'batch'); return 'perRow' if w == 'perrow' else w
    return clauses(s, r, {'mode': put('mode', mode), 'pure': put('pure', lambda: True), 'args': put('args', lambda: obj(s)), 'literal': put('literalArgs', lambda: True), 'as': put('as', s.name)})
@step('callApp', 'call_app')
def _(s):
    r = {'op': 'callApp', 'appId': s.name()}
    if s.op('.'): r['method'] = s.name()
    if s.c.k == 'json': r['payload'] = obj(s)
    return clauses(s, r, {'capability': put('capability', s.name), 'each': put('batch', lambda: False), 'dataset': put('dataset', s.name)})
@step('algo')
def _(s):
    r = {'op': 'algo', 'name': s.name()}
    if s.c.k == 'json': r['params'] = obj(s)
    return r
# new steps
@step('asOf', 'as_of')
def _(s): return {'op': 'asOf', 'at': s.text()}
@step('match')
def _(s):
    r = {'op': 'match', 'columns': s.names()}; s.needw('for'); r['for'] = s.text()
    return clauses(s, r, {'as': put('as', s.name)})
def target(s):
    if s.isop('['): return s.arr()
    if s.isw('point'):
        s.i += 1; s.need('('); a = s.num(); s.need(','); b = s.num(); s.need(')'); return {'lat': a, 'lon': b}
    return s.text()
@step('near')
def _(s):
    r = {'op': 'near', 'field': s.name()}; s.needw('to'); r['to'] = target(s)
    return clauses(s, r, {'within': put('within', s.num), 'as': put('as', s.name)})
def walkrest(s, r):
    def dep():
        a = s.int()
        if s.w('to'): r['depthFrom'] = a; return s.int()
        return a
    def bud():
        b = {}
        while s.isw('rows', 'bytes', 'ms'): k = s.nx().v.lower(); b[k] = s.int()
        if not b: s.bad('expected rows, bytes or ms')
        return b
    def st():
        tbl = s.name(); s.need('('); ids = [s.value(False)]
        while s.op(','): ids.append(s.value(False))
        s.need(')'); return {'table': tbl, 'ids': ids}
    return clauses(s, r, {'out': put('direction', lambda: 'out'), 'in': put('direction', lambda: 'in'), 'both': put('direction', lambda: 'both'), 'from': put('start', st), 'to': put('to', s.name), 'depth': put('depth', dep), 'rule': put('rule', s.name), 'path': put('path', lambda: True), 'budget': put('budget', bud), 'as': put('as', s.name)})
@step('walk')
def _(s): return walkrest(s, {'op': 'walk', 'links': s.names()})
@step('with')
def _(s): return clauses(s, {'op': 'with', 'link': s.name()}, {'as': put('as', s.name), 'select': put('select', s.names), 'where': put('where', lambda: (s.need('('), s.cond(), s.need(')'))[1]), 'orderby': put('orderBy', s.order), 'limit': put('limit', s.int)})
@step('set')
def _(s):
    m = {}
    while True:
        p = s.c.p; n = s.name(); s.need('=')
        if n in m: raise Err('duplicate_name', n, p)
        m[n] = {'expr': s.raw()} if s.c.k == 'raw' else setval(s)
        if not s.op(','): return {'op': 'set', 'set': m}
def setval(s):
    v = s.value(False)
    return {'$json': v} if isinstance(v, dict) and '$text' not in v else v
@step('rows')
def _(s): return {'op': 'rows', 'rows': '$' + s.nx().v if s.c.k == 'par' else s.arr() if s.isop('[') else s.bad('expected a list of rows')}
@step('returning')
def _(s): return {'op': 'returning', 'columns': ['*'] if s.op('*') else s.names()}

TYPES = ('string', 'int32', 'int64', 'float', 'bool', 'datetime')
def srccall(s, name):
    r = {'call': name}; s.need('('); args = []; named = {}
    while not s.isop(')'):
        t = s.c
        if t.k == 'word' and ':' in t.v:
            n, rest = t.v.split(':', 1); s.i += 1
            if rest: named[n] = P(rest).value(False)
            else: named[n] = s.value(False)
        elif t.k == 'word' and s.t[s.i+1].k == 'op' and s.t[s.i+1].v == ':': s.i += 2; named[t.v] = s.value(False)
        else:
            if named: s.bad('a plain argument after a named one')
            args.append(s.value(False))
        if not s.op(','): break
    s.need(')')
    if args: r['args'] = args
    if named: r['named'] = named
    return r
OPTS = {'projectid': 'projectId', 'viz': 'viz', 'expand': 'expand', 'withformulas': 'withFormulas', 'withfunctions': 'withFunctions', 'omitpipestats': 'omit_pipe_stats'}
def parse(src):
    s = P(src); q = {'mode': 'pipe'}; pars = []; giv = {}
    while s.isw('param', 'given', 'option'):
        k = s.nx().v.lower()
        if k == 'param':
            t = s.nx()
            if t.k != 'word': s.i -= 1; s.bad('expected a name')
            n = t.v
            if ':' in n:
                n, ty = n.split(':', 1)
                if not ty: ty = s.name()
            else: s.need(':'); ty = s.name()
            if ty not in TYPES: raise Err('unknown_type', ty, t.p)
            d = {'name': n, 'type': ty}
            if s.w('required'): d['required'] = True
            if s.op('='): d['default'] = s.value(False)
            if s.w('description'): d['description'] = s.text()
            pars.append(d)
        elif k == 'given': n = s.name(); s.need('='); giv[n] = s.value(False) if not s.isop('[') else s.arr()
        else:
            p = s.c.p; n = s.name().lower(); s.need('=')
            if n not in OPTS: raise Err('unknown_option', n, p)
            q[OPTS[n]] = s.arr() if s.isop('[') else s.nx().v[0] if s.c.k == 'json' else s.value(False)
    if pars: q['params'] = pars
    if giv: q['parameters'] = giv
    v = s.w('source', 'insert', 'update', 'upsert', 'delete')
    if not v: s.bad('expected source', 'missing_source')
    if v != 'source': q['write'] = v
    if s.c.k == 'raw': s.bad('a source name goes in quotes')
    if v == 'source' and s.isw('walk') and s.t[s.i+1].k in ('word', 'str') and s.t[s.i+2].k == 'op' and s.t[s.i+2].v == '(':
        s.i += 1; ds = s.name(); s.need('('); st = [s.value(False)]
        while s.op(','): st.append(s.value(False))
        s.need(')'); s.needw('via')
        q['from'] = walkrest(s, {'walk': ds, 'start': st, 'links': s.names()})
    else:
        n = s.name()
        q['from'] = srccall(s, n) if s.isop('(') else {'dataset': n}
    if v == 'upsert': s.needw('on'); q['on'] = s.names()
    if v in ('update', 'delete') and s.w('all'): q['all'] = True
    q['pipe'] = []
    while s.op('|'): q['pipe'].append(s.stage())
    if s.c.k != 'end': s.bad('text left over')
    return q

# ---------------------------------------------------------------- writer
def wname(n):
    if re.match(r'^[^\W\d][\w.:]*$', n) and n.lower() not in RESERVED and not n.endswith(':'): return n
    return wtext(n, True)
def wtext(v, name=False):
    if not name and PARAM.match(v): return "'" + v + "'" if False else '"' + v + '"'
    if '"' not in v and '\\' not in v and not re.search(r'[\x00-\x1f\x7f]', v): return '"' + v + '"'
    b = ''
    for c in v:
        if c in "'\\": b += '\\' + c
        elif c in '\n\r\t': b += {'\n': '\\n', '\r': '\\r', '\t': '\\t'}[c]
        elif ord(c) < 32 or ord(c) == 127: b += '\\u{%x}' % ord(c)
        else: b += c
    return "'" + b + "'"
def wnum(v):
    if isinstance(v, int): return str(v) if -2**63 <= v < 2**63 else format(v, 'd') + '.0'
    if math.isinf(v) or math.isnan(v): raise Err('bad_number', 'x')
    from decimal import Decimal
    t = format(Decimal(repr(v)), 'f')
    return t if '.' in t else t + '.0'
def J(v): return json.dumps(v, ensure_ascii=False, separators=(', ', ': '))
def wval(v):
    if v is None: return 'null'
    if v is True: return 'true'
    if v is False: return 'false'
    if isinstance(v, (int, float)): return wnum(v)
    if isinstance(v, str):
        if PARAM.match(v): return v
        return wtext(v)
    if isinstance(v, dict) and set(v) == {'$text'}:
        t = v['$text']; return "'" + t + "'" if PARAM.match(t) else wtext(t)
    if isinstance(v, dict) and set(v) == {'$json'}: return 'json ' + J(v['$json'])
    return 'json ' + J(v)
def wraw(x):
    if '`' not in x and x: return '`' + x + '`'
    f = max(1, max((len(m) for m in re.findall('`+', x)), default=0)) + 1
    return '`'*f + ' ' + x + ' ' + '`'*f
def wnames(a): return ', '.join(map(wname, a))
def wcond(c, lvl=0):
    if 'expr' in c: return wraw(c['expr'])
    if 'field' in c and 'op' in c:
        o = c['op']; f = wname(c['field'])
        if o == 'is_null': return f + ' is null'
        if o == 'is_not_null': return f + ' is not null'
        if o == 'between': return f"{f} between {wval(c['value'][0])} and {wval(c['value'][1])}"
        if o in ('in', 'not_in') and isinstance(c['value'], list): return f"{f} {o} (" + ', '.join(map(wval, c['value'])) + ')'
        return f"{f} {o} {wval(c['value'])}"
    if 'and' in c: t = ' and '.join(wcond(x, 2) for x in c['and']); return '(' + t + ')' if lvl >= 2 else t
    if 'or' in c: t = ' or '.join(wcond(x, 1) for x in c['or']); return '(' + t + ')' if lvl >= 1 else t
    return 'not ' + wcond(c['not'], 3)
def word(k):
    return lambda v: k
def worder(a):
    return ', '.join((('expr ' + wraw(k['expr'])) if 'expr' in k else wname(k['field'])) + (' desc' if k.get('dir') == 'desc' else '') + (' nulls ' + k['nulls'] if 'nulls' in k else '') for k in a)
def cl(d, *spec):
    o = ''
    for k, w, f in spec:
        if k in d and d[k] is not False: o += ' ' + w + (' ' + f(d[k]) if f else '')
    return o
def wpipe(a): return '(' + ' | '.join(map(wstage, a)) + ')'
SIDE = [('as', 'as', wname), ('select', 'select', wnames)]
SIDE2 = [('where', 'where', lambda c: '(' + wcond(c) + ')'), ('limit', 'limit', wval)]
def wwalk(d): 
    o = ''
    if 'direction' in d: o += ' ' + d['direction']
    if isinstance(d.get('start'), dict): o += f" from {wname(d['start']['table'])}({', '.join(map(wval, d['start']['ids']))})"
    o += cl(d, ('to', 'to', wname))
    if 'depth' in d: o += ' depth ' + (wval(d['depthFrom']) + ' to ' if 'depthFrom' in d else '') + wval(d['depth'])
    o += cl(d, ('rule', 'rule', wname), ('path', 'path', None), ('budget', 'budget', lambda b: ' '.join(f"{k} {wval(b[k])}" for k in ('rows', 'bytes', 'ms') if k in b)), ('as', 'as', wname))
    return o
def wagg(g):
    if g['fn'] == 'EXPR': return f"expr {wraw(g['expr'])} as {wname(g['as'])}"
    a = []
    if 'field' in g: a.append('*' if g['field'] == '*' else wname(g['field']))
    if 'expr' in g: a.append('expr ' + wraw(g['expr']))
    a += [wval(x) for x in g.get('args', [])]
    return f"{g['fn'].lower()}({', '.join(a)}) as {wname(g['as'])}"
def wsel(x):
    if 'expr' in x: return wname(x['as']) + ' = ' + wraw(x['expr'])
    return ('*' if x['field'] == '*' else wname(x['field'])) + (' as ' + wname(x['as']) if 'as' in x else '')
def wset(v):
    return wraw(v['expr']) if isinstance(v, dict) and set(v) == {'expr'} else wval(v)
W = {
 'filter': lambda d: 'where ' + wcond(d['where']),
 'project': lambda d: 'select ' + ('except ' + wnames(d['drop']) if 'drop' in d else ', '.join(map(wsel, d['select']))),
 'rename': lambda d: 'rename ' + ', '.join(f"{wname(a)} -> {wname(b)}" for a, b in sorted(d['map'].items())),
 'drop': lambda d: 'drop ' + wnames(d['columns']),
 'compute': lambda d: f"compute {wname(d['as'])} = " + ('formula ' + wraw(d['formula']) if d.get('kind') == 'formula' else wraw(d['expr'])),
 'sheet': lambda d: 'sheet ' + ', '.join(f"{wname(f['as'])} = " + ('reduce ' + wraw(f['reduce']) if 'reduce' in f else wraw(f['expr'])) for f in d['formulas']) + cl(d, ('onError', 'onError', str), ('columnBudgetBytes', 'budget', wval)),
 'transform': lambda d: 'transform ' + ', '.join(wname(c['as']) + (' from ' + wname(c['from']) if 'from' in c else ' = ' + wraw(c['expr'])) for c in d['compute']) + cl(d, ('drop', 'drop', wnames), ('replace', 'replace', None)),
 'cast': lambda d: 'cast ' + ', '.join(f"{wname(c['field'])} to {c['to']}" + (' or ' + c['onError'] if 'onError' in c else '') for c in d['casts']),
 'dropNulls': lambda d: 'dropNulls' + (' ' + wnames(d['columns']) if 'columns' in d else ' *' if 'any' in d else '') + ({True: ' any', False: ' all'}[d['any']] if 'any' in d else ''),
 'fillNulls': lambda d: 'fillNulls' + (' ' + wnames(d['columns']) if 'columns' in d else '') + (' with ' + wval(d.get('value')) if d['method'] == 'value' else ' method ' + d['method'] + cl(d, ('value', 'value', wval))) + cl(d, ('partitionBy', 'partitionBy', wnames), ('orderBy', 'orderBy', worder)),
 'flatten': lambda d: 'flatten ' + wname(d['field']) + cl(d, ('as', 'as', wname), ('indexAs', 'index', wname), ('preserveEmpty', 'keepEmpty', None)),
 'unnestObject': lambda d: 'unnestObject ' + wname(d['field']) + cl(d, ('prefix', 'prefix', wname), ('drop', 'drop', None)),
 'nest': lambda d: f"nest by {wnames(d['by'])} into {wname(d['into'])}" + cl(d, ('include', 'include', wnames)),
 'pivot': lambda d: f"pivot {wname(d['columnKey'])}, " + (f"{d['aggregate']}({wname(d['valueField'])})" if 'aggregate' in d else wname(d['valueField'])) + (' for ' + wnames(d['rowKeys']) if 'rowKeys' in d else ' single') + (' fill ' + wval(d['fillValue']) if 'fillValue' in d else '') + cl(d, ('prefix', 'prefix', wname)),
 'unpivot': lambda d: 'unpivot ' + (wnames(d['valueCols']) + ' ' if 'valueCols' in d else '') + f"to ({wname(d['nameAs'])}, {wname(d['valueAs'])})" + cl(d, ('idCols', 'keep', wnames)),
 'distinct': lambda d: 'distinct' + cl(d, ('by', 'by', wnames)),
 'dedupe': lambda d: 'dedupe by ' + wnames(d['by']) + cl(d, ('keep', 'keep', str), ('orderBy', 'orderBy', worder)),
 'sample': lambda d: 'sample ' + ('ratio ' + wval(d['ratio']) if 'ratio' in d else wval(d['n'])) + cl(d, ('seed', 'seed', wval), ('method', 'method', str)),
 'assert': lambda d: 'assert ' + wraw(d['expr']) + cl(d, ('scope', 'overall', None), ('message', 'message', wval)),
 'timeBucket': lambda d: f"timeBucket {wname(d['field'])} by {wval(d['interval'])} as {wname(d['as'])}" + cl(d, ('tz', 'tz', wval), ('origin', 'origin', wval)),
 'gapfill': lambda d: f"gapfill {wname(d['field'])} by {wval(d['interval'])}" + cl(d, ('start', 'start', wval), ('end', 'end', wval)) + (' with ' + wval(d['value']) if d.get('method') == 'value' else cl(d, ('method', 'method', str))) + cl(d, ('groupBy', 'groupBy', wnames), ('carry', 'carry', wnames)),
 'sort': lambda d: 'sort ' + worder(d['by']),
 'limit': lambda d: 'limit ' + wval(d['n']), 'skip': lambda d: 'skip ' + wval(d['n']),
 'topPerGroup': lambda d: 'topPerGroup ' + wval(d['n']) + cl(d, ('partitionBy', 'by', wnames)) + ' orderBy ' + worder(d['by']),
 'groupBy': lambda d: 'groupBy ' + wnames(d['keys']),
 'aggregate': lambda d: 'aggregate ' + ', '.join(map(wagg, d['aggs'])) + cl(d, ('keys', 'by', wnames)),
 'histogram': lambda d: f"histogram {wname(d['field'])} bins {wval(d['bins'])}" + ''.join(f" {w} {f(d[k])}" for k, w, f in (('min', 'min', wval), ('max', 'max', wval), ('asCount', 'count', wname), ('asStart', 'start', wname), ('asEnd', 'end', wname)) if k in d),
 'window': lambda d: f"window {d['fn']}(" + ', '.join(([wname(d['field'])] if 'field' in d else []) + (['offset ' + wval(d['offset'])] if 'offset' in d else []) + (['default ' + wval(d['default'])] if 'default' in d else [])) + ')' + (' over (' + cl(d, ('partitionBy', 'partitionBy', wnames), ('orderBy', 'orderBy', worder)).strip() + ')' if 'partitionBy' in d or 'orderBy' in d else '') + ' as ' + wname(d['as']),
 'lookup': lambda d: f"lookup {wname(d['dataset'])} on {wname(d['on']['left'])} == {wname(d['on']['right'])}" + cl(d, *SIDE) + (' ' + d['mode'] if 'mode' in d else '') + cl(d, *SIDE2) + cl(d, ('cacheTtlMs', 'cache', wval)),
 'join': lambda d: f"join {d['type']} {wname(d['dataset'])} on {wname(d['on']['left'])} == {wname(d['on']['right'])}" + cl(d, *SIDE, *SIDE2),
 'asofJoin': lambda d: f"asofJoin {wname(d['dataset'])} on {wname(d['leftTime'])} == {wname(d['rightTime'])}" + (f" by {wname(d['leftKey'])} == {wname(d['rightKey'])}" if 'leftKey' in d else '') + cl(d, *SIDE) + (' ' + d['direction'] if 'direction' in d else '') + cl(d, ('tolerance', 'tolerance', wval), *SIDE2),
 'crossJoin': lambda d: 'crossJoin ' + wname(d['dataset']) + cl(d, *SIDE, *SIDE2),
 'intersect': lambda d: 'intersect ' + ', '.join(wpipe(x['pipe']) for x in d['sources']) + cl(d, ('by', 'by', wnames)),
 'except': lambda d: f"except {wpipe(d['left']['pipe'])}, {wpipe(d['right']['pipe'])}" + cl(d, ('by', 'by', wnames)),
 'merge': lambda d: 'merge ' + ', '.join(wpipe(x['pipe']) for x in d['sources']),
 'branch': lambda d: f"branch {wraw(d['when'])} then {wpipe(d['then'])}" + cl(d, ('else', 'else', wpipe)),
 'tap': lambda d: 'tap' + (' ' + wname(d['label']) if 'label' in d else ''),
 'callFunction': lambda d: 'callFunction ' + wname(d['name']) + cl(d, ('mode', 'mode', str), ('pure', 'pure', None), ('args', 'args', J), ('literalArgs', 'literal', None), ('as', 'as', wname)),
 'callApp': lambda d: 'callApp ' + ('"' + d['appId'] + '".' + wname(d['method']) if 'method' in d else wname(d['appId'])) + (' ' + J(d['payload']) if 'payload' in d else '') + cl(d, ('capability', 'capability', wname)) + (' each' if d.get('batch') is False else '') + cl(d, ('dataset', 'dataset', wname)),
 'algo': lambda d: 'algo ' + wname(d['name']) + (' ' + J(d['params']) if 'params' in d else ''),
 'asOf': lambda d: 'asOf ' + wval(d['at']),
 'match': lambda d: f"match {wnames(d['columns'])} for {wval(d['for'])}" + cl(d, ('as', 'as', wname)),
 'near': lambda d: f"near {wname(d['field'])} to " + (J(d['to']) if isinstance(d['to'], list) else f"point({wval(d['to']['lat'])}, {wval(d['to']['lon'])})" if isinstance(d['to'], dict) and 'lat' in d['to'] else wval(d['to'])) + cl(d, ('within', 'within', wval), ('as', 'as', wname)),
 'walk': lambda d: 'walk ' + wnames(d['links']) + wwalk(d),
 'with': lambda d: 'with ' + wname(d['link']) + cl(d, *SIDE, SIDE2[0], ('orderBy', 'orderBy', worder), SIDE2[1]),
 'set': lambda d: 'set ' + ', '.join(f"{wname(k)} = {wset(v)}" for k, v in d['set'].items()),
 'rows': lambda d: 'rows ' + (d['rows'] if isinstance(d['rows'], str) else J(d['rows'])),
 'returning': lambda d: 'returning ' + ('*' if d['columns'] == ['*'] else wnames(d['columns'])),
}
def wstage(d): return ('@' + d['id'] + ' ' if 'id' in d else '') + ('from @' + d['from'] + ' ' if 'from' in d else '') + W[d['op']](d)
def write(q):
    L = []
    for k, w in (('projectId', 'projectId'), ('expand', 'expand'), ('withFormulas', 'withFormulas'), ('withFunctions', 'withFunctions'), ('omit_pipe_stats', 'omitPipeStats'), ('viz', 'viz')):
        if k in q: v = q[k]; L.append(f"option {w} = " + (J(v) if isinstance(v, (dict, list)) else wval(v)))
    for d in q.get('params', []):
        L.append(f"param {d['name']}: {d['type']}" + (' required' if d.get('required') else '') + (' = ' + wval(d['default']) if 'default' in d else '') + (' description ' + wval(d['description']) if 'description' in d else ''))
    for k, v in sorted(q.get('parameters', {}).items()): L.append(f"given {wname(k)} = " + (J(v) if isinstance(v, list) else wval(v)))
    f = q['from']; h = (q.get('write') or 'source') + ' '
    if 'walk' in f: h += f"walk {wname(f['walk'])}({', '.join(map(wval, f['start']))}) via {wnames(f['links'])}" + wwalk(f)
    elif 'call' in f: h += wname(f['call']) + '(' + ', '.join([wval(a) for a in f.get('args', [])] + [f"{k}: {wval(v)}" for k, v in sorted(f.get('named', {}).items())]) + ')'
    else: h += wname(f['dataset'])
    if 'on' in q: h += ' on ' + wnames(q['on'])
    if q.get('all'): h += ' all'
    L.append(h)
    L += ['| ' + wstage(d) for d in q['pipe']]
    return '\n'.join(L) + '\n'

# ---------------------------------------------------------------- normal form of a pipe document
def norm_where(w):
    if isinstance(w, str): return {'expr': w}
    if 'expr' in w: return {'expr': w['expr']}
    if 'field' in w and 'op' in w:
        o = w['op']; r = {'field': w['field'], 'op': o}
        if o not in ('is_null', 'is_not_null'):
            v = w.get('value')
            r['value'] = [] if o in ('in', 'not_in') and v is None else v
        return r
    for k in ('and', 'or'):
        if k in w:
            a = [norm_where(x) for x in w[k]]
            return a[0] if len(a) == 1 else {k: a}
    return {'not': norm_where(w['not'])}
DEF = {'compute': {'kind': 'expr'}, 'sheet': {'columnBudgetBytes': 0}, 'transform': {'replace': False}, 'flatten': {'preserveEmpty': False}, 'unnestObject': {'drop': False}, 'callFunction': {'pure': False, 'literalArgs': False}, 'callApp': {'batch': True}, 'assert': {'scope': 'row'}}
def norm_stage(d):
    d = dict(d); op = d['op']
    d = {k: v for k, v in d.items() if v is not None or k in ('value', 'fillValue', 'default')}
    for k, v in DEF.get(op, {}).items():
        if k in d and d[k] == v: del d[k]
    if 'where' in d: d['where'] = norm_where(d['where'])
    for k in ('then', 'else'):
        if k in d: d[k] = [norm_stage(x) for x in d[k]]
    if 'sources' in d: d['sources'] = [{'pipe': [norm_stage(x) for x in y.get('pipe') or []]} for y in d['sources']]
    if op == 'except':
        for k in ('left', 'right'): d[k] = {'pipe': [norm_stage(x) for x in d[k].get('pipe') or []]}
    for k in ('orderBy', 'by'):
        if k in d and isinstance(d[k], list) and op in ('sort', 'topPerGroup', 'fillNulls', 'dedupe', 'window') and not (op == 'dedupe' and k == 'by'):
            d[k] = [dict(x, dir=(x.get('dir') or 'asc').lower()) for x in d[k]]
    for k in ('by', 'columns', 'partitionBy', 'rowKeys', 'idCols', 'valueCols', 'carry', 'groupBy', 'include', 'orderBy', 'keys', 'select', 'drop'):
        if k in d and d[k] == []: del d[k]
    if op == 'project':
        if 'select' in d: d['select'] = [{'field': x} if isinstance(x, str) else {k: v for k, v in x.items() if v not in ('', None)} for x in d['select']]; [x.pop('as', 0) for x in d['select'] if x.get('field') == '*']
        elif 'drop' not in d: d['select'] = [{'field': '*'}]
    if op == 'aggregate':
        a = []
        for g in d['aggs']:
            g = {k: v for k, v in g.items() if v not in (None, '', [])}; g['fn'] = g['fn'].upper()
            if 'field' not in g and 'expr' not in g: g['field'] = '*'
            a.append(g)
        d['aggs'] = a
    if op == 'fillNulls':
        d.setdefault('method', 'value')
        if d['method'] == 'value': d.setdefault('value', None)
    if op == 'pivot' and 'fillValue' in d and d['fillValue'] is None: del d['fillValue']
    if op == 'window' and 'default' in d and d['default'] is None: del d['default']
    if op == 'gapfill':
        if 'to' in d: d['end'] = d.pop('to')
        if d.get('method') == 'value': d.setdefault('value', None)
        elif 'value' in d: del d['value']
    if op == 'unpivot' or op == 'fillNulls': pass
    return d
def norm(q):
    q = dict(q); q['mode'] = 'pipe'
    if isinstance(q['from'], str): q['from'] = {'dataset': q['from']}
    q['pipe'] = [norm_stage(x) for x in q.get('pipe') or []]
    for k in list(q):
        if q[k] in (None, {}, []) and k not in ('pipe',) or q[k] is False: del q[k]
    return q
