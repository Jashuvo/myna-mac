#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt: every Rust library that ends up in the app, with its licence text.
Run it from the top folder of the project after changing a dependency:  python3 tools/notices.py
It reads what cargo has downloaded, and goes online only if cargo has to."""
import json, os, re, subprocess, sys
top = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
name = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--manifest-path", top + "/app/Cargo.toml"], capture_output=True, text=True, check=True).stdout)["packages"]
app = next(p["name"] for p in name if not p["name"].endswith("-core"))
used = set()
for target in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--filter-platform", target, "--manifest-path", top + "/app/Cargo.toml"], capture_output=True, text=True, check=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo = [i for i, p in packages.items() if p["name"] == app]
    while todo:
        i = todo.pop()
        if i in used:
            continue
        used.add(i)
        # What only builds the app (build scripts, macros) is not part of it.
        for d in nodes[i]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]) and not any("proc-macro" in t["kind"] for t in packages[d["pkg"]]["targets"]):
                todo.append(d["pkg"])
libs = sorted((packages[i] for i in used if i in packages and packages[i]["source"]), key=lambda p: p["name"])
order = ["MIT", "Zlib", "BSD-3-Clause", "Apache-2.0"]
texts, without = {}, []
rows = []
for p in libs:
    folder = os.path.dirname(p["manifest_path"])
    files = sorted(f for f in os.listdir(folder) if re.match(r"(?i)(licen[cs]e|copying|copyright|unlicense)", f) and os.path.isfile(folder + "/" + f))
    # Where there is a choice, the MIT text is the one taken.
    pick = [f for f in files if re.search(r"(?i)mit", f)] or [f for f in files if not re.search(r"(?i)apache|unlicen|zlib", f)] or files
    rows.append(f"{p['name']} {p['version']}  ({p['license'] or 'see its text'})  {p.get('repository') or ''}".rstrip())
    if not pick:
        without.append(p["name"])
    for f in pick[:2]:
        t = "\n".join(l.rstrip() for l in open(folder + "/" + f, encoding="utf-8", errors="replace").read().strip().splitlines())
        texts.setdefault(t, []).append(p["name"])
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""
bar = "\n\n" + "-" * 100 + "\n\n"
out = f"""Libraries in {app.capitalize()}

{app.capitalize()} contains the open-source Rust libraries below. Where a library offers a choice of licences, it is used under
the MIT licence. Apple's frameworks and symbols are part of macOS and are not in this project.

""" + "\n".join(rows) + "\nThe Rust standard library  (MIT OR Apache-2.0)  https://github.com/rust-lang/rust, copyright The Rust Project contributors"
if without:
    ours = [n for n in without if re.match(r"(objc2|block2|dispatch2)\b", n)]
    rest = [n for n in without if n not in ours]
    out += bar + "MIT License, for the libraries that come without a text of their own:\n\n"
    if ours:
        out += "Copyright 2026 Mads Marquart: " + ", ".join(ours) + "\n\n"
    if rest:
        out += "Copyright the authors of each: " + ", ".join(rest) + "\n\n"
    out += "Copyright The Rust Project contributors: the Rust standard library\n\n" + MIT
else:
    out += bar + "The Rust standard library\n\nMIT License\n\n" + MIT
for t, who in sorted(texts.items(), key=lambda x: x[1]):
    out += bar + ", ".join(who) + "\n\n" + t
open(top + "/THIRD-PARTY-NOTICES.txt", "w", encoding="utf-8").write(out + "\n")
print(len(libs), "libraries,", len(texts), "licence texts,", len(without), "without a text of their own:", ", ".join(without) or "none")
odd = [p["name"] for p in libs if not re.search(r"MIT|Zlib|BSD-3-Clause|Apache-2.0", p["license"] or "")]
if odd:
    sys.exit("Look at the licence of these by hand: " + ", ".join(odd))
