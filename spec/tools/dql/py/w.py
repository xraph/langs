import sys
from dqltext import *
for t in open('/dev/stdin').read().split('\n===\n'):
    try: print(write(norm(parse(t))))
    except Err as e: print('ERR',e)
