import json, sys, collections
prof = json.load(open(sys.argv[1])); target = sys.argv[2]; skip = sys.argv[3].split(',')
nodes = {n['id']: n for n in prof['nodes']}; parent = {}
for n in prof['nodes']:
    for c in n.get('children', []): parent[c] = n['id']
nm = lambda i: nodes[i]['callFrame']['functionName']
dt = collections.Counter()
for s, d in zip(prof['samples'], prof['timeDeltas']): dt[s] += d
by = collections.Counter(); tot = 0
for nid, d in dt.items():
    # samples inside target (self or below)
    cur = nid; inside = False
    while cur is not None:
        if target in nm(cur): inside = True; break
        cur = parent.get(cur)
    if not inside: continue
    tot += d
    # walk up from target node to first caller not matching skip
    c = parent.get(cur)
    while c is not None and any(k in nm(c) for k in skip): c = parent.get(c)
    by[nm(c) if c else '?'] += d
print(f"{target}: {tot/1e3:.0f} ms")
for k, d in by.most_common(25): print(f"{d/1e3:8.1f} {d/tot*100:5.1f}%  {k[:160]}")
