"""Run from the temporary benchmark directory with the flat assets path."""
import csv
import statistics
import subprocess
import sys
from pathlib import Path

assets = Path(sys.argv[1])
binaries = ["original", "normal", "shared"]
samples = {name: [] for name in binaries}
for i in range(3):
    for name in binaries[i:] + binaries[:i]:
        log = subprocess.check_output(
            ["./" + name, assets / "liberty.json", assets / "americana.json"], text=True
        )
        samples[name].append({row[0]: int(row[1]) for row in csv.reader(log.splitlines())})

with open("results.csv", "w", newline="") as out:
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow(["workload", *binaries])
    for key in samples["original"][0]:
        medians = [statistics.median(r[key] for r in samples[name]) for name in binaries]
        writer.writerow([key, *medians])
