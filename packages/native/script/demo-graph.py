#!/usr/bin/env python3
"""Build a demo code graph from a git repository.

Reads tracked files with `git ls-files`, keeps code files, resolves their
imports against each other (relative paths, workspace package names from
package.json, Rust crate modules) and writes the wire JSON shape used by
banyan-client: files/nodes/edges matching GraphFile/GraphNode/GraphEdge.
Standard library only, one pass over the files.

Usage: python demo-graph.py REPO_DIR OUTPUT.json
"""

import json
import posixpath
import re
import subprocess
import sys

CODE_EXT = {
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs",
    ".rs", ".py", ".go", ".rb", ".java", ".kt", ".kts", ".c", ".h",
    ".cpp", ".hpp", ".cc", ".hh", ".cs", ".php", ".swift", ".scala",
    ".sh", ".lua", ".ex", ".exs", ".erl", ".hs", ".ml", ".clj", ".dart",
}
LANG = {
    ".ts": "TypeScript", ".tsx": "TypeScript", ".mts": "TypeScript",
    ".cts": "TypeScript", ".js": "JavaScript", ".jsx": "JavaScript",
    ".mjs": "JavaScript", ".cjs": "JavaScript", ".rs": "Rust",
    ".py": "Python", ".go": "Go", ".rb": "Ruby", ".java": "Java",
    ".kt": "Kotlin", ".kts": "Kotlin", ".c": "C", ".h": "C",
    ".cpp": "C++", ".hpp": "C++", ".cc": "C++", ".hh": "C++",
    ".cs": "C#", ".php": "PHP", ".swift": "Swift", ".scala": "Scala",
    ".sh": "Shell", ".lua": "Lua",
}
INDEX_NAMES = ("index.ts", "index.tsx", "index.js", "index.jsx", "index.mjs", "mod.rs", "__init__.py")
TRY_EXT = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts", ".json")
MAX_READ = 131072
MAX_SYMBOLS = 6

LONG_LINE = re.compile(r".{1001,}")

# One scan for the JS/TS family: from 'x', import 'x', import('x'), require('x').
RE_JS_IMPORT = re.compile(r"""\b(?:from|import|require)\s*\(?\s*['"]([^'"]+)['"]""")
RE_PY_IMPORT = re.compile(r"""^\s*import\s+([\w.]+)""", re.M)
RE_PY_FROM = re.compile(r"""^\s*from\s+([\w.]+)\s+import\b""", re.M)
RE_RUST_USE = re.compile(r"""^\s*use\s+((?:crate|self|super)(?:::[\w]+)+)""", re.M)
RE_RUST_MOD = re.compile(r"""^\s*(?:pub\s+)?mod\s+(\w+)\s*;""", re.M)
RE_INCLUDE = re.compile(r"""^\s*#include\s*["<]([^">]+)""", re.M)

# Symbols by language family, most specific first. One capture group is the name.
def _p(pattern):
    return re.compile(pattern, re.M)


SYMBOLS_RUST = [
    _p(r"^\s*(?:pub\s+)?(?:async\s+)?fn\s+(\w+)"),
    _p(r"^\s*(?:pub\s+)?(?:struct|enum|trait|type|union)\s+(\w+)"),
    _p(r"^\s*impl(?:\s+[\w:<>]+)?\s+for\s+(\w+)"),
    _p(r"^\s*impl\s+(\w+)"),
]
SYMBOLS_JS = [
    _p(r"^\s*(?:export\s+)?(?:declare\s+)?(?:async\s+)?function\s+(\w+)"),
    _p(r"^\s*(?:export\s+)?(?:abstract\s+)?class\s+(\w+)"),
    _p(r"^\s*(?:export\s+)?(?:interface|enum|namespace|type)\s+(\w+)"),
    _p(r"^\s*(?:export\s+)?(?:const|let|var)\s+(\w+)\s*="),
]
SYMBOLS_PY = [_p(r"^\s*def\s+(\w+)"), _p(r"^\s*class\s+(\w+)")]
SYMBOLS_GO = [_p(r"^\s*func\s+(?:\([^)]*\)\s*)?(\w+)"), _p(r"^\s*type\s+(\w+)\s+(?:struct|interface|func)")]
SYMBOLS_GENERIC = SYMBOLS_JS[:2] + SYMBOLS_PY + SYMBOLS_GO[:1]

JS_EXT = {".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"}


def symbol_patterns(ext):
    if ext == ".rs":
        return SYMBOLS_RUST
    if ext in JS_EXT:
        return SYMBOLS_JS
    if ext == ".py":
        return SYMBOLS_PY
    if ext == ".go":
        return SYMBOLS_GO
    return SYMBOLS_GENERIC


def tracked_files(repo):
    out = subprocess.run(
        ["git", "-C", repo, "ls-files"], capture_output=True, text=True, check=True
    ).stdout
    return [line.strip() for line in out.splitlines() if line.strip()]


def read_text(repo, rel):
    try:
        with open(repo + "/" + rel, "rb") as handle:
            data = handle.read(MAX_READ)
    except OSError:
        return ""
    text = data.decode("utf-8", "ignore")
    # Generated files can be one huge line; the regexes only need real code lines.
    if LONG_LINE.search(text):
        text = "\n".join(line[:1000] for line in text.splitlines())
    return text
def ext_of(path):
    name = path.rsplit("/", 1)[-1]
    dot = name.rfind(".")
    return name[dot:].lower() if dot > 0 else ""


def package_roots(repo, files):
    """Map package.json names to directories, for bare imports."""
    roots = {}
    for rel in files:
        if not rel.endswith("/package.json") and rel != "package.json":
            continue
        try:
            with open(repo + "/" + rel, encoding="utf-8") as handle:
                data = json.load(handle)
        except (OSError, ValueError):
            continue
        name = data.get("name")
        folder = posixpath.dirname(rel)
        if isinstance(name, str) and name:
            roots[name] = folder
        main = data.get("main")
        if isinstance(name, str) and isinstance(main, str):
            roots[name + "\0main"] = posixpath.join(folder, main) if folder else main
    return roots


def crate_modules(files):
    """Map Rust module paths (crate views::map) to files."""
    modules = {}
    for rel in files:
        if not rel.endswith(".rs"):
            continue
        parts = rel.split("/")
        if "src" not in parts:
            continue
        at = parts.index("src")
        stem = parts[-1][:-3]
        mods = parts[at + 1:-1]
        if stem not in ("mod", "lib", "main"):
            mods = mods + [stem]
        key = "::".join(mods)
        modules.setdefault(key, rel)
        modules.setdefault(rel, rel)
    return modules


class Resolver:
    def __init__(self, files, packages, modules):
        self.files = set(files)
        self.packages = packages
        self.modules = modules
        self.by_stem = {}
        for rel in files:
            stem = posixpath.basename(rel).rsplit(".", 1)[0]
            self.by_stem.setdefault(stem, []).append(rel)

    def probe(self, base):
        base = posixpath.normpath(base)
        if base in self.files:
            return base
        for suffix in TRY_EXT:
            if base + suffix in self.files:
                return base + suffix
            if base + suffix == base + ".d.ts":
                continue
        for name in INDEX_NAMES:
            cand = base + "/" + name
            if cand in self.files:
                return cand
        return None
    def resolve_bare(self, spec):
        # @scope/name/sub or name/sub: longest package-name prefix wins.
        parts = spec.split("/")
        for take in (2, 1):
            head = "/".join(parts[:take])
            if head in self.packages:
                rest = parts[take:]
                root = self.packages[head]
                if rest:
                    hit = self.probe(posixpath.join(root, *rest) if root else "/".join(rest))
                    if hit:
                        return hit
                else:
                    main = self.packages.get(head + "\0main")
                    if main:
                        hit = self.probe(main)
                        if hit:
                            return hit
                    for name in INDEX_NAMES:
                        cand = (root + "/" + name) if root else name
                        if cand in self.files:
                            return cand
                    if root and root in self.files:
                        return root
                return None
        # Path alias "@/x" and plain "src/x": try each ancestor src/.
        cleaned = spec[2:] if spec.startswith("@/") else spec
        hit = self.probe(cleaned)
        if hit:
            return hit
        stem = parts[-1].rsplit(".", 1)[0]
        same = self.by_stem.get(stem, [])
        return same[0] if len(same) == 1 else None

    def resolve(self, owner, spec):
        spec = spec.split("?")[0].split("#")[0].strip()
        if not spec:
            return None
        if spec.startswith("./") or spec.startswith("../") or spec in (".", ".."):
            base = posixpath.join(posixpath.dirname(owner), spec)
            return self.probe(base)
        if spec.startswith("/"):
            return self.probe(spec.lstrip("/"))
        return self.resolve_bare(spec)

    def resolve_rust(self, owner, use_path):
        segments = use_path.split("::")
        here = owner.split("/")[:-1]
        if segments[0] == "self":
            segments = segments[1:]
            base_parts = here
        elif segments[0] == "super":
            ups = 0
            while ups < len(segments) and segments[ups] == "super":
                ups += 1
            segments = segments[ups:]
            base_parts = here[: max(0, len(here) - ups)] if here else []
        elif segments[0] == "crate":
            segments = segments[1:]
            base_parts = []
            src = owner.split("/")
            if "src" in src:
                base_parts = src[: src.index("src") + 1]
        else:
            return None
        # Longest module prefix that names a file wins.
        for take in range(len(segments), 0, -1):
            cand_parts = base_parts + segments[:take]
            hit = self.probe("/".join(cand_parts)) if cand_parts else None
            if hit:
                return hit
            key = "::".join(segments[:take])
            if key in self.modules:
                return self.modules[key]
        return None
def specifiers(text, rel):
    ext = ext_of(rel)
    found = []
    if ext == ".rs":
        for match in RE_RUST_USE.finditer(text):
            found.append(("rust", match.group(1)))
        folder = posixpath.dirname(rel)
        for match in RE_RUST_MOD.finditer(text):
            joined = (folder + "/" + match.group(1)) if folder else match.group(1)
            found.append(("path", joined))
        return found
    if ext == ".py":
        for match in RE_PY_IMPORT.finditer(text):
            found.append(("bare", match.group(1)))
        for match in RE_PY_FROM.finditer(text):
            found.append(("bare", match.group(1)))
        return found
    for match in RE_JS_IMPORT.finditer(text):
        found.append(("spec", match.group(1)))
    if ext in (".c", ".h", ".cpp", ".hpp", ".cc", ".hh"):
        for match in RE_INCLUDE.finditer(text):
            found.append(("spec", match.group(1)))
    return found


def symbols_of(text, ext):
    names = []
    seen = set()
    for pattern in symbol_patterns(ext):
        for match in pattern.finditer(text):
            name = match.group(1)
            if name and name not in seen and name not in ("main",):
                seen.add(name)
                names.append(name[:48])
                if len(names) >= MAX_SYMBOLS:
                    return names
    return names


def main(argv):
    if len(argv) < 3:
        print("usage: demo-graph.py REPO_DIR OUTPUT.json", file=sys.stderr)
        return 2
    repo, out_path = argv[1].rstrip("/\\"), argv[2]
    # Git wants forward slashes on every platform.
    repo_git = repo.replace("\\", "/")
    all_files = tracked_files(repo_git)
    files = [rel for rel in all_files if ext_of(rel) in CODE_EXT]
    files.sort()
    packages = package_roots(repo_git, files + [rel for rel in all_files if rel.endswith("package.json")])
    modules = crate_modules(files)
    resolver = Resolver(files, packages, modules)
    file_set = set(files)

    out_files, out_nodes, out_edges = [], [], []
    for ix, rel in enumerate(files):
        fid = "file%d" % ix
        text = read_text(repo_git, rel)
        try:
            import os
            size = float(os.path.getsize(repo_git + "/" + rel))
        except OSError:
            size = 0.0
        out_files.append({
            "id": fid, "path": rel, "language": LANG.get(ext_of(rel), "Text"),
            "sizeBytes": size,
        })
        syms = symbols_of(text, ext_of(rel)) or [posixpath.basename(rel).rsplit(".", 1)[0]]
        for j, name in enumerate(syms):
            out_nodes.append({
                "id": "node%d_%d" % (ix, j), "fileID": fid, "kind": "symbol",
                "name": name, "signature": None, "startLine": 0, "endLine": 0,
                "inDegree": None,
            })
        targets = set()
        for kind, spec in specifiers(text, rel):
            hit = None
            if kind == "rust":
                hit = resolver.resolve_rust(rel, spec)
            elif kind == "path":
                hit = resolver.probe(spec)
            elif kind == "spec":
                hit = resolver.resolve(rel, spec)
            elif kind == "bare":
                hit = resolver.resolve_bare(spec.replace(".", "/"))
            if hit and hit != rel and hit in file_set:
                targets.add(hit)
        for target in sorted(targets):
            out_edges.append({
                "id": "edge%d" % len(out_edges), "fromNodeID": "node%d_0" % ix,
                "toNodeID": "node%d_0" % _file_ix(files, target),
                "kind": "imports",
            })
    payload = {"files": out_files, "nodes": out_nodes, "edges": out_edges}
    with open(out_path, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, separators=(",", ":"))
    print("%d files, %d nodes, %d edges -> %s" % (len(out_files), len(out_nodes), len(out_edges), out_path))
    return 0


_INDEX = {}


def _file_ix(files, target):
    # Built once per main run through a module-level cache keyed by id(target list).
    key = id(files)
    if key not in _INDEX:
        _INDEX[key] = {rel: ix for ix, rel in enumerate(files)}
    return _INDEX[key][target]


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))



