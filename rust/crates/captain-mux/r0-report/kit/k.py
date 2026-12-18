#!/usr/bin/env python3 -I
# k.py RUNDIR (input STRING | spawn ARGV... | quit) ; STRING is interpreted with python escapes
import sys, socket, json, codecs
rd, op = sys.argv[1], sys.argv[2]
if op == 'input': m = {'input': codecs.decode(sys.argv[3], 'unicode_escape').encode('latin-1').decode('utf-8')}
elif op == 'raw': m = {'input': sys.argv[3]}
elif op == 'spawn': m = {'spawn': sys.argv[3:]}
else: m = {'quit': 1}
s = socket.socket(socket.AF_UNIX); s.connect(rd + '/relay.sock'); s.sendall((json.dumps(m) + '\n').encode()); print(s.recv(10).decode().strip())
