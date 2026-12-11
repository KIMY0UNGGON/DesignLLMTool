#!/usr/bin/env python3
"""Puts the third-party notices into a macOS or Linux package folder.

The crate list is this platform's dependency graph (`cargo tree -e normal` for the build target, written as `{p}|{l}`
lines), not the Windows one. The license texts are the copies already kept in the repository: the Windows release
folder (third-party-licenses.json and third-party-licenses/, notices/) and, for crates the Windows build does not link,
each --extra-texts folder (third-party-licenses.json and third-party-licenses/ in the same layout, copied unchanged from
the crates' published packages). Each copied file is checked against the SHA-256 recorded there. A crate of this graph
with no text in the repository is listed as such in THIRD_PARTY_LICENSES.txt, with the license expression from its
Cargo metadata, and reported as a warning (an error with --strict).

Writes into OUT: THIRD_PARTY_NOTICES.txt (from the template), THIRD_PARTY_LICENSES.txt, third-party-licenses.json,
third-party-licenses/<crate>-<version>/..., notices/... . Any required input that is missing fails with exit code 1.

Usage: package_notices.py --texts release/DesignLLMTool-<version>-mcp-win-x64 --deps deps.txt
           [--extra-texts .github/packaging/unix-license-texts] --template .github/packaging/THIRD_PARTY_NOTICES-unix.txt
           --platform linux-x64 --out dist/<package> [--strict]
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import sys

DEP_LINE = re.compile(r"^(?P<name>\S+) v(?P<version>\S+)(?: \([^|]*\))?\|(?P<license>.*?)(?: \(\*\))?$")


def fail(message):
    print(f"::error::{message}")
    sys.exit(1)


def read_deps(path):
    deps = {}
    with open(path, encoding="utf-8") as handle:
        for raw in handle:
            line = raw.rstrip("\r\n")
            if not line.strip():
                continue
            match = DEP_LINE.match(line)
            if not match:
                fail(f"{path}: cannot read the dependency line {line!r} (expected cargo tree -f '{{p}}|{{l}}')")
            name = match.group("name")
            if name.startswith("designllm-"):
                continue
            deps[(name, match.group("version"))] = match.group("license").strip()
    if not deps:
        fail(f"{path} lists no third-party crate")
    return deps


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 16), b""):
            digest.update(block)
    return digest.hexdigest()


def copy_checked(texts, out, relative, expected_sha=None, expected_bytes=None):
    source = os.path.join(texts, *relative.split("/"))
    if not os.path.isfile(source):
        fail(f"required file {source} is missing")
    if expected_sha is not None and sha256(source).lower() != expected_sha.lower():
        fail(f"{source} does not match the SHA-256 in third-party-licenses.json")
    if expected_bytes is not None and os.path.getsize(source) != expected_bytes:
        fail(f"{source} does not have the size in third-party-licenses.json")
    target = os.path.join(out, *relative.split("/"))
    os.makedirs(os.path.dirname(target), exist_ok=True)
    shutil.copyfile(source, target)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--texts", required=True)
    parser.add_argument("--extra-texts", action="append", default=[],
                        help="another folder of license texts (third-party-licenses.json, third-party-licenses/)")
    parser.add_argument("--deps", required=True)
    parser.add_argument("--template", required=True)
    parser.add_argument("--platform", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--strict", action="store_true", help="fail when a crate has no license text in the repository")
    args = parser.parse_args()

    if not os.path.isdir(args.out):
        fail(f"package folder {args.out} is missing")
    # (name, version) -> (folder holding the texts, entry). A crate in two folders is ambiguous and fails.
    index = {}
    for root in [args.texts] + args.extra_texts:
        index_path = os.path.join(root, "third-party-licenses.json")
        if not os.path.isfile(index_path):
            fail(f"required file {index_path} is missing")
        with open(index_path, encoding="utf-8-sig") as handle:
            for entry in json.load(handle):
                key = (entry["name"], entry["version"])
                if key in index:
                    fail(f"{entry['name']} {entry['version']} is listed in both {index[key][0]} and {root}")
                index[key] = (root, entry)
    deps = read_deps(args.deps)

    lines, records, missing, metadata_only = [], [], [], 0
    for (name, version) in sorted(deps, key=lambda key: (key[0].lower(), key[1])):
        root, entry = index.get((name, version), (None, None))
        if entry is None or not entry.get("license_files"):
            missing.append((name, version, deps[(name, version)] or "no license in Cargo metadata"))
            continue
        files = []
        for item in entry["license_files"]:
            relative = item["path"].replace("\\", "/")
            copy_checked(root, args.out, relative, item.get("sha256"), item.get("bytes"))
            files.append({"path": relative, "sha256": item.get("sha256"), "bytes": item.get("bytes")})
        if any(f["path"].endswith("/CRATE-METADATA.txt") for f in files):
            metadata_only += 1
        lines.append(f"- {name} {version}: {entry['license']} ({', '.join(f['path'] for f in files)})")
        records.append({"name": name, "version": version, "source": entry.get("source"), "license": entry["license"],
                        "license_files": files})
    for name, version, license_expression in missing:
        records.append({"name": name, "version": version, "license": license_expression, "license_files": []})

    # notices/ holds the upstream notices of rhwp, which every platform links.
    notices = os.path.join(args.texts, "notices")
    if not os.path.isdir(notices):
        fail(f"required folder {notices} is missing")
    for folder, _, names in os.walk(notices):
        for file_name in names:
            relative = os.path.relpath(os.path.join(folder, file_name), args.texts).replace(os.sep, "/")
            copy_checked(args.texts, args.out, relative)

    header = (f"Rust dependency licenses ({args.platform}: the crates `cargo tree -e normal` lists for this build from "
              "Cargo.lock: every crate linked into DesignLLMTool, plus the proc-macro crates used to build it)\n\n"
              "Each license text is included under third-party-licenses/<crate>-<version>/\n")
    body = header + "\n".join(lines) + "\n"
    if missing:
        body += (f"\nLicense texts not included in this package yet ({len(missing)} crate(s)): the repository holds no copy "
                 "of these texts. The license expression is the one in the crate's Cargo metadata.\n")
        body += "\n".join(f"- {name} {version}: {license_expression}" for name, version, license_expression in missing) + "\n"
    with open(os.path.join(args.out, "THIRD_PARTY_LICENSES.txt"), "w", encoding="utf-8", newline="\n") as handle:
        handle.write(body)
    with open(os.path.join(args.out, "third-party-licenses.json"), "w", encoding="utf-8", newline="\n") as handle:
        json.dump(records, handle, indent=2)
        handle.write("\n")

    if not os.path.isfile(args.template):
        fail(f"required file {args.template} is missing")
    with open(args.template, encoding="utf-8") as handle:
        template = handle.read()
    missing_line = ""
    if missing:
        missing_line = (f"- {len(missing)} crate(s) of this platform have no license text in this package yet; "
                        "THIRD_PARTY_LICENSES.txt lists them with their license expression.\n")
    notice = (template.replace("@PLATFORM@", args.platform).replace("@METADATA_COUNT@", str(metadata_only))
              .replace("@MISSING@\n", missing_line))
    # "@IF_CRATE name version@ text": the line is kept (without the prefix) only when this platform's graph links that
    # crate version. The same crate at another version fails, so a notice is never left describing an old version.
    linked = {}
    for (name, version) in deps:
        linked.setdefault(name, set()).add(version)
    kept = []
    for line in notice.splitlines(keepends=True):
        match = re.match(r"@IF_CRATE (\S+) (\S+)@ ?", line)
        if not match:
            kept.append(line)
            continue
        name, version = match.group(1), match.group(2)
        if version in linked.get(name, set()):
            kept.append(line[match.end():])
        elif name in linked:
            fail(f"{args.template} has a notice for {name} {version}, but this graph links {name} {sorted(linked[name])}")
    notice = "".join(kept)
    with open(os.path.join(args.out, "THIRD_PARTY_NOTICES.txt"), "w", encoding="utf-8", newline="\n") as handle:
        handle.write(notice)

    print(f"{args.platform}: {len(lines)} crate(s) with license texts, {len(missing)} without, "
          f"{metadata_only} with Cargo metadata only")
    if missing:
        names = ", ".join(f"{name} {version}" for name, version, _ in missing)
        level = "error" if args.strict else "warning"
        print(f"::{level}::{len(missing)} crate(s) of {args.platform} have no license text in the repository: {names}")
        if args.strict:
            sys.exit(1)


if __name__ == "__main__":
    main()
