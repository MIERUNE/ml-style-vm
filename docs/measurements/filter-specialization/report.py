import csv
import gzip
from pathlib import Path
from statistics import median


def rows(path):
    with open(path) as f:
        return list(csv.reader(f))


styles = ("americana", "liberty")
print("build style layer candidates batches instructions branches input_tags vm_bails vm_calls")
for tag in ("base", "trial"):
    counts = rows(f"{tag}-check.csv")
    for style in styles:
        for layer in ("*", "transportation", "poi", "place"):
            selected = [map(int, r[3:]) for r in counts if r[1] == style and layer in ("*", r[2])]
            print(tag, style, layer, *map(sum, zip(*selected)))
    data = Path(f"{tag}-styles.wasm").read_bytes()
    print(tag, "raw bytes", len(data), "gzip -4 bytes", len(gzip.compress(data, 4)))


def samples(tag, ext, style, index):
    for i in range(1, 7):
        data = rows(f"{tag}{ext}-{i}.csv")
        values = [int(r[index]) / 1000 for r in data if r[1] == style]
        assert len(values) == 33
        yield median(values)


print("engine style metric base_us trial_us paired_change_pct individual_changes_pct")
for ext in (".wasm", "-native"):
    for style in styles:
        for index, metric in enumerate(("setup", "bind", "traversal", "transportation"), 3):
            base, trial = [list(samples(tag, ext, style, index)) for tag in ("base", "trial")]
            changes = [100 * (y / x - 1) for x, y in zip(base, trial)]
            print(ext, style, metric, round(median(base), 2), round(median(trial), 2),
                  round(median(changes), 2), [round(x, 1) for x in changes])
