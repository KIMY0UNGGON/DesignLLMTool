#!/usr/bin/env python3
"""Checks the third-party notices of a finished macOS or Linux package (.tar.gz).

Unpacks the archive into a new empty folder and checks, from that copy only:
- THIRD_PARTY_NOTICES.txt, THIRD_PARTY_LICENSES.txt and third-party-licenses.json are there;
- every local path the two notice lists name (under third-party-licenses/, notices/ or assets/, and the list files
  themselves) opens: a file is read, a path ending in / is a folder. A Windows separator (\\) counts as a broken path;
- every license file in third-party-licenses.json opens and matches its recorded SHA-256.
Exits 1 and prints each broken reference when any check fails.

Usage: check_package_notices.py dist/DesignLLMTool-<version>-mcp-<os>-<arch>.tar.gz
"""
import hashlib
import json
import os
import re
import shutil
import sys
import tarfile
import tempfile

LISTS = ("THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_LICENSES.txt")
REQUIRED = LISTS + ("third-party-licenses.json",)
# A path into the package's notice folders. <placeholder> segments (third-party-licenses/<crate>-<version>/) stop it.
PATH_REF = re.compile(r"(?<![\w./:\\-])((?:third-party-licenses|notices|assets)[/\\](?:[^\s,;()<>]+)?)")
FILE_REF = re.compile(r"(?<![\w./\\-])(THIRD_PARTY_LICENSES\.txt|THIRD_PARTY_NOTICES\.txt|third-party-licenses\.json)(?![\w-])")


def unpack(archive, destination):
    with tarfile.open(archive, "r:gz") as tar:
        members = tar.getmembers()
        for member in members:
            parts = member.name.replace("\\", "/").split("/")
            if member.name.startswith("/") or ".." in parts or not (member.isfile() or member.isdir()):
                raise SystemExit(f"{archive}: refusing member {member.name!r} (absolute path, '..', link or special file)")
        if hasattr(tarfile, "data_filter"):
            tar.extractall(destination, filter="data")
        else:
            tar.extractall(destination)
    tops = sorted(os.listdir(destination))
    if len(tops) != 1 or not os.path.isdir(os.path.join(destination, tops[0])):
        raise SystemExit(f"{archive}: expected one package folder at the top, found {tops}")
    return os.path.join(destination, tops[0])


def opens(root, reference):
    """None when the reference opens inside root, else the reason it does not."""
    if "\\" in reference:
        return "Windows path separator"
    path = os.path.normpath(os.path.join(root, reference))
    if os.path.relpath(path, root).startswith(".."):
        return "outside the package"
    if reference.endswith("/"):
        return None if os.path.isdir(path) else "folder missing"
    if os.path.isdir(path):
        return None
    try:
        with open(path, "rb") as handle:
            handle.read(1)
    except OSError as error:
        return f"cannot open ({error.strerror})"
    return None


def check(root):
    problems, checked = [], set()
    for name in REQUIRED:
        if not os.path.isfile(os.path.join(root, name)):
            problems.append(f"{name}: missing")
    for name in LISTS:
        path = os.path.join(root, name)
        if not os.path.isfile(path):
            continue
        with open(path, encoding="utf-8") as handle:
            for number, line in enumerate(handle, 1):
                references = [m.group(1).rstrip(".:") for m in PATH_REF.finditer(line)]
                references += [m.group(1) for m in FILE_REF.finditer(line)]
                for reference in references:
                    checked.add(reference)
                    reason = opens(root, reference)
                    if reason:
                        problems.append(f"{name}:{number}: {reference}: {reason}")
    index = os.path.join(root, "third-party-licenses.json")
    if os.path.isfile(index):
        with open(index, encoding="utf-8") as handle:
            for entry in json.load(handle):
                for item in entry.get("license_files", []):
                    reference = item["path"]
                    checked.add(reference)
                    reason = opens(root, reference)
                    if not reason and item.get("sha256"):
                        with open(os.path.join(root, reference), "rb") as data:
                            if hashlib.sha256(data.read()).hexdigest() != item["sha256"].lower():
                                reason = "SHA-256 differs from third-party-licenses.json"
                    if reason:
                        problems.append(f"third-party-licenses.json: {entry['name']} {entry['version']}: {reference}: {reason}")
    return problems, len(checked)


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    archive = sys.argv[1]
    destination = tempfile.mkdtemp(prefix="designllm-notices-")
    try:
        root = unpack(archive, destination)
        problems, count = check(root)
    finally:
        shutil.rmtree(destination, ignore_errors=True)
    name = os.path.basename(archive)
    if problems:
        for problem in problems:
            print(f"::error::{name}: {problem}")
        print(f"{name}: {len(problems)} broken notice reference(s)")
        sys.exit(1)
    print(f"{name}: {count} notice reference(s) open")


if __name__ == "__main__":
    main()
