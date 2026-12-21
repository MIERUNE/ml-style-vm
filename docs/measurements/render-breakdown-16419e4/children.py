import json, sys, collections
prof = json.load(open(sys.argv[1])); target = sys.argv[2]
nodes = {n['id']: n for n in prof['nodes']}; parent = {}
for n in prof['nodes']:
    for c in n.get('children', []): parent[c] = n['id']
nm = lambda i: nodes[i]['callFrame']['functionName']
dt = collections.Counter()
for s, d in zip(prof['samples'], prof['timeDeltas']): dt[s] += d
by = collections.Counter(); tot = 0
for nid, d in dt.items():
    path = []; cur = nid
    while cur is not None: path.append(cur); cur = parent.get(cur)
    path.reverse()
    idx = next((k for k, p in enumerate(path) if target in nm(p)), None)
    if idx is None: continue
    tot += d
    child = nm(path[idx + 1]) if idx + 1 < len(path) else '(self)'
    by[child] += d
print(f"{target}: {tot/1e3:.0f} ms")
for k, d in by.most_common(15): print(f"{d/1e3:8.1f} {d/tot*100:5.1f}%  {k[:150]}")
