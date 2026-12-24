import sys
from statistics import median

prefix, modes = ("delivery", 4) if sys.argv[1:] == ["delivery"] else ("bm", 8)

for engine in ("wasm", "native"):
    rows = []
    for i in range(1, 4):
        with open(f"{prefix}-{engine}{i}.csv") as f:
            rows.append([r.split(",") for r in f if "," in r])
    for style in ("americana", "liberty"):
        for mode in range(modes):
            groups = [[int(t) / 1000 for s, m, t in run if (s, int(m)) == (style, mode)] for run in rows]
            assert all(len(g) == 40 for g in groups)
            times = list(map(median, groups))
            print(engine, style, mode, round(median(times), 2), [round(t, 2) for t in times])
