#!/usr/bin/env python3
"""Normalizes one scenario run (tests/golden/scenario.sh) into stable text files.

usage: normalize.py <run dir> <dest dir>

Values that change from run to run (timestamps, cookie expiry from Max-Age, log times) are
replaced; everything else is kept byte for byte, so a diff of two dest dirs shows real
differences. CBZs and covers are summarized here and compared by content in compare.sh.

A chapter's "bytes" (its CBZ size, in the download output and index.json) is zeroed: the PNG
pages and ComicInfo.xml are deflated by a different compressor than Go's compress/flate, so
the sizes differ while the decoded pages are the same (compare.sh checks them pixel by pixel).
"""
import json, os, re, sys, zipfile

run, dest = sys.argv[1], sys.argv[2]
os.makedirs(dest, exist_ok=True)


def norm_text(s):
    s = re.sub(r'"ts": ?\d+', '"ts": 0', s)
    s = re.sub(r'("bytes": ?)\d+', r"\g<1>0", s)
    return s


for name in sorted(os.listdir(os.path.join(run, "steps"))):
    stem, ext = os.path.splitext(name)
    src = os.path.join(run, "steps", name)
    if ext == ".net":
        continue  # request counts are compared by bench.sh, not here
    if ext == ".stderr" and stem not in ("help",):
        continue  # progress lines are allowed to differ (see DOCS.md)
    with open(src, encoding="utf-8", errors="replace") as f:
        s = f.read()
    with open(os.path.join(dest, "step-" + name), "w") as f:
        f.write(norm_text(s))

with open(os.path.join(run, "files.txt")) as f:
    files = [l for l in f.read().splitlines() if "/.cookies.json.tmp" not in l]
with open(os.path.join(dest, "files.txt"), "w") as f:
    f.write("\n".join(files) + "\n")

for root, _, names in os.walk(os.path.join(run, "files")):
    for n in sorted(names):
        p = os.path.join(root, n)
        rel = os.path.relpath(p, os.path.join(run, "files")).replace("/", "__")
        out = os.path.join(dest, "file-" + rel)
        if n.endswith(".cbz"):
            z = zipfile.ZipFile(p)
            lines = []
            for i in z.infolist():
                data = z.read(i)
                lines.append("%s method=%d" % (i.filename, i.compress_type))
                if i.filename == "ComicInfo.xml":
                    lines.append(data.decode())
            with open(out + ".txt", "w") as f:
                f.write("\n".join(lines) + "\n")
            continue
        if n.endswith(".jpg") or n == "kinkoku.new":
            continue
        with open(p, encoding="utf-8", errors="replace") as f:
            s = f.read()
        if n.endswith(".log"):
            s = "\n".join(" ".join(l.split(" ")[1:]) for l in s.splitlines()) + "\n"
        with open(out, "w") as f:
            f.write(norm_text(s))
