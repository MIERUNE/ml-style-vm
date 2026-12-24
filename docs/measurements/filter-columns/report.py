from statistics import median

for engine in ("wasm", "native"):
    rows = []
    for i in range(1, 4):
        with open(f"{engine}{i}.csv") as f:
            rows.append([list(map(int, r.split(","))) for r in f if "," in r])
    for count in (1, 4, 8):
        for mode in range(8):
            groups = [[t / 1000 for n, m, t in run if (n, m) == (count, mode)] for run in rows]
            assert all(len(g) == 32 for g in groups)
            times = list(map(median, groups))
            print(engine, count, mode, round(median(times), 2), [round(t, 2) for t in times])
