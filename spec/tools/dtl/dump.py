import json,sys,os
_TOOLS_DIR=os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _TOOLS_DIR not in sys.path: sys.path.insert(0,_TOOLS_DIR)
from common import DEFAULT_CASES_DIR
OUT=os.path.join(os.environ.get('CASE_OUT_DIR',str(DEFAULT_CASES_DIR)),'dtl')+os.sep
def s(o):
    if 'error' in o:
        e=o['error']; return f"!{e['stage']}/{e['kind']}"+(f"@{e['line']}:{e['column']}" if 'line' in e else '')+(f" ->{e['correction']}" if 'correction' in e else '')
    if 'unstable' in o: return 'UNSTABLE'
    r=json.dumps(o['value'],ensure_ascii=False)
    return r+(' out='+json.dumps(o['output']) if 'output' in o else '')+(' free='+str(o['free']) if 'free' in o else '')
for f in sys.argv[1:]:
    for c in json.load(open(OUT+f+'.json'))['cases']:
        print(f"{c['name']} | {c['source'][:110]!r} | {s(c.get('go',{'value':None}))}"+(f"   [{c['differs']}] rust {s(c['rust']) if 'rust' in c else ''}" if 'differs' in c else ''))
