"""Recheck reports that remain after the Style Spec JS bugs are set aside.

Usage: python3 precision.py typed-3.jsonl typed-4.jsonl typed-5.jsonl

A report is precision-only when every number agrees within 4 ULPs (64 for color
channels) or 1e-12 absolute, and strings differ only in numbers that agree.
"""
import json,collections,struct,re,sys
P={"__proto__","constructor","toString","hasOwnProperty"}
def has_proto(e):
    if isinstance(e,list):
        if len(e)>=2 and e[0] in("get","has") and e[1] in P: return True
        return any(has_proto(x) for x in e)
    return False
def ops(e,out):
    if isinstance(e,list) and e and isinstance(e[0],str):
        out.add(e[0]); [ops(x,out) for x in e[1:]]
    elif isinstance(e,list): [ops(x,out) for x in e]
    return out
def key(v):
    b=struct.unpack('<q',struct.pack('<d',v))[0]
    return -(2**63)-b if b<0 else b
def close(x,y,ulps=4):
    if isinstance(x,str) or isinstance(y,str): return x==y
    return x==y or abs(key(x)-key(y))<=ulps or abs(x-y)<=1e-12
NUM=re.compile(r'-?\d+(?:\.\d+)?(?:e[+-]?\d+)?')
def text(a,b):
    if a==b: return True
    sa,sb=NUM.split(a),NUM.split(b); na,nb=NUM.findall(a),NUM.findall(b)
    return sa==sb and len(na)==len(nb) and all(close(float(x),float(y)) for x,y in zip(na,nb))
def same(a,b,ulps=4):
    if type(a)!=type(b): return False
    if isinstance(a,dict):
        if a.get('t')=='num' and b.get('t')=='num': return close(a['v'],b['v'],ulps)
        if a.get('t')=='str' and b.get('t')=='str': return text(a['v'],b['v'])
        u=64 if a.get('t')=='color' else ulps
        return a.keys()==b.keys() and all(same(a[k],b[k],u) for k in a)
    if isinstance(a,list): return len(a)==len(b) and all(same(x,y,ulps) for x,y in zip(a,b))
    return a==b
def rgba8(v):
    if isinstance(v,dict) and v.get('t')=='color': return [round(c['v']*255) for c in v['rgba']]
c=collections.Counter(); left=[]
for path in sys.argv[1:]:
    for line in open(path):
        r=json.loads(line)
        if r['kind']=='parse': continue
        e=r['input']['expression']
        js,rs=r['js'],r['rust']
        if has_proto(e) and not same(js,rs): c['prototype lookup']+=1; continue
        o=ops(e,set()); t='tan' in o
        if same(js,rs): c['precision-only'+(' with tan' if t else '')]+=1
        elif t: c['tan amplified']+=1
        else:
            jc,rc=rgba8(js.get('ok')),rgba8(rs.get('ok'))
            if jc is not None and jc==rc: c['color, same 8-bit']+=1
            else: c['other']+=1; left.append(r)
print(sum(c.values()), dict(c))
for r in left: print(json.dumps({k:r[k] for k in('input','kind','rust','js','seed','request')}))
