#!/usr/bin/env python3
"""Copies the license files of the crates that the Windows release index lacks, from the crates' published packages.

gather.py REGISTRY_SRC INDEX_JSON OUT DEPS... ; prints a report. Copies bytes unchanged.

A crate whose package has no license file gets CRATE-METADATA.txt ("METADATA ONLY"). Those are completed by hand from
the crate's upstream repository at the exact source revision of the published version: git.sha1 and path_in_vcs in the
package's .cargo_vcs_info.json (or, without it, the release tag, recorded as such), repository from Cargo.toml. The
license files at that commit, in the crate's folder and then the repository root, that match the crate's license
expression are downloaded byte for byte into third-party-licenses/<crate>-<version>/ under their original names; the
index entry records each as {"path", "sha256", "bytes", "text_source": "https://github.com/<repo>/blob/<sha>/<path>"}.
CRATE-METADATA.txt is removed when real license text was found, and kept when the repository has none at that commit
or only a licensing statement without the text (objc2's LICENSE.md). This script does not fetch; rerunning it
overwrites those entries, so merge its output by hand.
"""
import hashlib, json, os, re, shutil, sys, tomllib

DEP_LINE = re.compile(r"^(?P<name>\S+) v(?P<version>\S+)(?P<extra> \([^|]*\))?\|(?P<license>.*?)(?: \(\*\))?$")
TOP = re.compile(r"^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)", re.I)
# License files below the crate root (upstream protocol files bundled in the crate).
EXTRA = {
    "wayland-protocols-0.32.13": ["protocols/COPYING"],
    "wayland-protocols-plasma-0.3.12": ["plasma-wayland-protocols/COPYING.LIB"] + [
        f"plasma-wayland-protocols/LICENSES/{n}" for n in
        ("BSD-3-Clause.txt", "CC0-1.0.txt", "LGPL-2.1-or-later.txt", "MIT-CMU.txt", "MIT.txt")],
}
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"

registry, index_path, out = sys.argv[1:4]
deps_files = sys.argv[4:]
with open(index_path, encoding="utf-8-sig") as h:
    index = {(e["name"], e["version"]): e for e in json.load(h)}
deps = {}
for path in deps_files:
    for raw in open(path, encoding="utf-8"):
        line = raw.rstrip("\r\n")
        if not line.strip():
            continue
        m = DEP_LINE.match(line)
        assert m, line
        if m.group("name").startswith("designllm-"):
            continue
        if m.group("extra") and m.group("extra") != " (proc-macro)":
            print("NON-REGISTRY", line)
        deps[(m.group("name"), m.group("version"))] = m.group("license").strip()

missing = sorted(k for k in deps if k not in index or not index[k].get("license_files"))
print("missing", len(missing))
records = []
for name, version in missing:
    folder = f"{name}-{version}"
    src = os.path.join(registry, folder)
    if not os.path.isdir(src):
        print("NO SOURCE", folder)
        continue
    with open(os.path.join(src, "Cargo.toml"), "rb") as h:
        package = tomllib.load(h)["package"]
    lic = package.get("license", "")
    if lic != deps[(name, version)]:
        print("LICENSE MISMATCH", folder, lic, deps[(name, version)])
    picked = sorted(f for f in os.listdir(src) if TOP.match(f) and os.path.isfile(os.path.join(src, f)))
    if package.get("license-file"):
        lf = package["license-file"].replace("\\", "/")
        print("LICENSE-FILE field", folder, lf)
        if lf not in picked:
            picked.append(lf)
    nested = []
    for d, _, names in os.walk(src):
        if d == src:
            continue
        for f in names:
            if re.search(r"licen[cs]e|copying|notice|copyright", f, re.I):
                nested.append(os.path.relpath(os.path.join(d, f), src).replace(os.sep, "/"))
    picked += EXTRA.get(folder, [])
    if nested:
        print("NESTED", folder, nested)
    target_dir = os.path.join(out, "third-party-licenses", folder)
    os.makedirs(target_dir, exist_ok=True)
    files = []
    if picked:
        for rel in picked:
            s = os.path.join(src, *rel.split("/"))
            t = os.path.join(target_dir, *rel.split("/"))
            os.makedirs(os.path.dirname(t), exist_ok=True)
            shutil.copyfile(s, t)
            files.append(rel)
    else:
        authors = package.get("authors", [])
        text = ("This crate ships no license text file. Cargo metadata:\n"
                f"name: {name}\nversion: {version}\nlicense: {lic}\n"
                f"authors: {'; '.join(authors) if isinstance(authors, list) else ''}\n"
                f"repository: {package.get('repository', '') if isinstance(package.get('repository', ''), str) else ''}\n"
                f"source: {SOURCE}\n")
        with open(os.path.join(target_dir, "CRATE-METADATA.txt"), "w", encoding="utf-8", newline="\n") as h:
            h.write(text)
        files.append("CRATE-METADATA.txt")
        print("METADATA ONLY", folder, lic)
    entry_files = []
    for rel in files:
        p = os.path.join(target_dir, *rel.split("/"))
        data = open(p, "rb").read()
        entry_files.append({"path": f"third-party-licenses/{folder}/{rel}",
                            "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)})
    records.append({"name": name, "version": version, "source": SOURCE, "license": deps[(name, version)],
                    "license_files": entry_files})
    print("OK", folder, files)
with open(os.path.join(out, "third-party-licenses.json"), "w", encoding="utf-8", newline="\n") as h:
    json.dump(records, h, indent=2)
    h.write("\n")
print("records", len(records))
