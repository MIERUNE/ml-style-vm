"""Group unclassified legacy replay reports by symptom.

This only describes reports that known.rs left unlabelled. It confirms nothing.
Usage: python3 -I groups.py REPORT.jsonl...
"""
import collections
import json
import sys


def array_with_nan_or_shorter(rust, js):
    a, b = rust.get("v", []), js.get("v", [])
    nan = any(x.get("t") == "nan" for x in a) or any(x.get("t") == "nan" for x in b)
    text = any(x.get("t") == "str" and x.get("v", "").endswith("NaN") for x in b)
    return nan or text or len(a) != len(b)


def group(report):
    req, kind = report["input"], report["kind"]
    rust, js = report["rust"], report["js"]
    function = req["expression"]
    if req.get("mode") == "filter":
        text = json.dumps(function)
        if '"$id", null]' in text and ('["<=", "$id"' in text or '[">=", "$id"' in text):
            return "id-null-ordering"
        return "other"
    if kind == "parse" and js.get("status") == "parse_error":
        if function.get("type") == "identity" and any(
            "base: number expected" in e["message"] or ".colorSpace:" in e["message"] for e in js["errors"]
        ):
            return "identity-field-validation"
        return "js-only-rejection"
    if kind == "parse":
        return "rust-only-rejection"
    a, b = rust.get("ok", {}), js.get("ok", {})
    if report.get("premultiplied", {}).get("same_rgba8"):
        return "color-rounding"
    if a.get("t") == "array" and b.get("t") == "array" and array_with_nan_or_shorter(a, b):
        return "composite-array-interpolation"
    if function.get("type") == "identity":
        if b.get("t") == "null" and req["property"] == "layout.icon-image":
            return "identity-empty-image"
        if a.get("t") in ("image", "formatted") and a.get("t") == b.get("t"):
            return "identity-array-string"
    return "other"


def main():
    counts = collections.Counter()
    for path in sys.argv[1:]:
        with open(path) as f:
            for line in f:
                counts[group(json.loads(line))] += 1
    for name, count in counts.most_common():
        print(count, name)


if __name__ == "__main__":
    main()
