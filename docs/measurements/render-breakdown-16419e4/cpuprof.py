import json, sys, re, collections
prof = json.load(open(sys.argv[1]))
keys = sys.argv[2].split(',') if len(sys.argv) > 2 else []
nodes = {n['id']: n for n in prof['nodes']}
parent = {}
for n in prof['nodes']:
    for c in n.get('children', []):
        parent[c] = n['id']
def name(n):
    f = n['callFrame']['functionName'] or '(anon)'
    m = re.search(r'ml2drender\d*\w*?(\d+[a-z_]\w*)', f)
    return f
dt = collections.Counter()
for s, d in zip(prof['samples'], prof['timeDeltas']):
    dt[s] += d
selfc = collections.Counter(); incl = collections.Counter(); total = 0
for nid, d in dt.items():
    total += d
    n = nodes[nid]
    selfc[name(n)] += d
    seen = set(); cur = nid
    while cur is not None:
        nm = name(nodes[cur])
        for k in keys:
            if k in nm and k not in seen:
                seen.add(k); incl[k] += d
        cur = parent.get(cur)
wasm_total = sum(d for nid, d in dt.items() if any(k in name(nodes[c]) for k in ['render'] for c in [nid]))
print(f"total sampled {total/1e3:.0f} ms")
print("-- inclusive (ms, % of total)")
for k in keys: print(f"{incl[k]/1e3:9.1f} {incl[k]/total*100:5.1f}%  {k}")
print("-- top self")
for nm, d in selfc.most_common(int(sys.argv[3]) if len(sys.argv) > 3 else 30):
    print(f"{d/1e3:9.1f} {d/total*100:5.1f}%  {nm[:150]}")
