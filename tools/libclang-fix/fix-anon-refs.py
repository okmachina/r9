#!/usr/bin/env python3
"""Fix Plan 9's anonymous struct members for c2rust, using libclang.

Plan 9 writes anonymous members as a bare typedef name, e.g. `Ref;`
inside `struct Chan`. That is a Plan 9 compiler extension: clang
rejects it ("declaration does not declare anything") and c2rust
fails on it ("Type conversion not implemented for TagTypeUnknown").

The standard C11 form is an inline anonymous struct definition,
which clang accepts and c2rust translates (into a `C2RustUnnamed`
struct plus a `c2rust_unnamed` field, with accesses rewritten).
This tool rewrites each bare-typedef anonymous member into the
inline definition of that type's fields, expanding nested anonymous
members recursively, so the resulting header is valid C11 and
translatable by c2rust.

Like bldy/fix (github.com/bldy/fix/clang.go), it uses libclang to
locate the problem: the "declaration does not declare anything"
diagnostics mark exactly the anonymous-member lines. It then
computes the replacement from the type's declaration in the AST
rather than applying a compiler FixIt (clang offers none here).

The headers are parsed as part of a .c file that includes them in
the right order (a header alone does not stand on its own).

Usage:
  PYTHONPATH=.../site-packages python3 fix-anon-refs.py \
      --out-dir <dir> <c-file> -- <clang-args...>

It reads the .c file's translation unit, finds every anonymous
member in every header it pulls in, and writes a fixed copy of
each affected header to <out-dir> (same basename). It prints a
report. Only headers are rewritten; .c files are left alone (the
expanded anonymous members keep the same access patterns, so
`x->ref` and `lock(x)` keep working in the C source).
"""
import os
import re
import sys
from clang.cindex import Index, CursorKind, TypeKind

# Diagnostic text clang emits for a bare-typedef anonymous member.
ANON_DIAG = "declaration does not declare anything"


def _field_decl(child):
    """Return a (name, decl) pair for a FIELD_DECL cursor.

    decl is the source text of the field declaration, with array
    brackets placed after the identifier (C requires `T name[N];`,
    but libclang's type spelling puts them on the type: `T[N] name`).
    A field with no name is an anonymous member; its name is '' and
    decl is the referenced type name.
    """
    name = child.spelling
    t = child.type
    if not name:
        return ("", t.spelling)
    # Function pointer: the spelling is "ret (*)(args)"; the name
    # goes inside the parens: "ret (*name)(args)".
    if "(*)" in t.spelling:
        return (name, t.spelling.replace("(*)", f"(*{name})", 1))
    # Array: element type + name + [size].
    if t.kind in (TypeKind.CONSTANTARRAY, TypeKind.INCOMPLETEARRAY,
                  TypeKind.VARIABLEARRAY, TypeKind.DEPENDENTSIZEDARRAY):
        elem = t.element_type.spelling
        # Reconstruct the size from the spelling: "T[N]" -> "[N]".
        m = re.search(r"(\[.*\])\s*$", t.spelling)
        brackets = m.group(1) if m else "[]"
        return (name, f"{elem} {name}{brackets}")
    return (name, f"{t.spelling} {name}")


def _fields_of(struct_cursor):
    """Field declarations of a struct definition cursor.

    Returns a list of (name, decl) pairs, in order. A field with no
    name is an anonymous member; its decl is the referenced type name.
    """
    fields = []
    for child in struct_cursor.get_children():
        if child.kind == CursorKind.FIELD_DECL:
            fields.append(_field_decl(child))
    return fields


def get_struct_fields(tu, type_name):
    """Return the field list of the struct named type_name, or None."""
    for cur in tu.cursor.walk_preorder():
        if cur.kind == CursorKind.TYPEDEF_DECL and cur.spelling == type_name:
            t = cur.underlying_typedef_type.get_declaration()
            if t is None or t.kind != CursorKind.STRUCT_DECL:
                return None
            return _fields_of(t)
        if (cur.kind == CursorKind.STRUCT_DECL and cur.spelling == type_name
                and cur.is_definition()):
            return _fields_of(cur)
    return None


def _promoted_names(tu, type_name, depth=0):
    """Field names an anonymous member of type_name would promote.

    Recursively expands nested anonymous members. Returns a set of
    names. Used to detect collisions with the enclosing struct.
    """
    if depth > 8:
        raise ValueError(f"anonymous-member expansion too deep at {type_name}")
    fields = get_struct_fields(tu, type_name)
    if fields is None:
        raise ValueError(f"cannot find struct {type_name} to expand")
    names = set()
    for name, decl in fields:
        if not name:
            names |= _promoted_names(tu, decl, depth + 1)
        else:
            # The field name is the identifier the declaration names:
            # inside "(*name)" for a function pointer, before any '['
            # for an array, otherwise the last identifier.
            m = re.search(r"\(\*\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)", decl)
            if m:
                names.add(m.group(1))
            else:
                m = re.match(r".*?\b([A-Za-z_][A-Za-z0-9_]*)\s*(\[|$)", decl)
                if m:
                    names.add(m.group(1))
                else:
                    names.add(name)
    return names


def expand_type(tu, type_name, avoid_names, depth=0):
    """Expand type_name into the lines of an inline anonymous struct body.

    Returns a list of source lines (each a full field declaration).
    Nested anonymous members are expanded recursively, except one
    whose promoted field names would collide with avoid_names (the
    enclosing struct's own field names): that one is emitted as a
    named member instead, so it does not promote its fields. This
    matches Plan 9, where the enclosing struct's field shadows the
    anonymous member's; C11 forbids the collision outright.
    """
    if depth > 8:
        raise ValueError(f"anonymous-member expansion too deep at {type_name}")
    fields = get_struct_fields(tu, type_name)
    if fields is None:
        raise ValueError(f"cannot find struct {type_name} to expand")
    lines = []
    for name, decl in fields:
        if not name:
            # Anonymous member of type `decl`. Inline it unless its
            # fields would collide with the enclosing struct's.
            inner_names = _promoted_names(tu, decl, depth + 1)
            if inner_names & avoid_names:
                # Name it so its fields are not promoted.
                lines.append(f"{decl} {decl.lower()}_;")
            else:
                inner = expand_type(tu, decl, avoid_names, depth + 1)
                lines.append("struct {")
                lines.extend("    " + l for l in inner)
                lines.append("};")
        else:
            lines.append(f"{decl};")
    return lines


def _enclosing_struct_field_names(tu, fpath, line_no):
    """Direct field names of the struct containing (fpath, line_no).

    Finds the innermost STRUCT_DECL whose source range covers the
    line, and returns the set of its direct (named) field names.
    """
    best = None
    best_span = None
    for cur in tu.cursor.walk_preorder():
        if cur.kind != CursorKind.STRUCT_DECL or not cur.is_definition():
            continue
        loc = cur.location
        if loc.file is None or os.path.realpath(str(loc.file.name)) != os.path.realpath(fpath):
            continue
        extent = cur.extent
        start = extent.start.line
        end = extent.end.line
        if start <= line_no <= end:
            span = end - start
            if best_span is None or span < best_span:
                best = cur
                best_span = span
    if best is None:
        return set()
    names = set()
    for child in best.get_children():
        if child.kind == CursorKind.FIELD_DECL and child.spelling:
            names.add(child.spelling)
    return names


def fix_file(path, tu, fixes, out_dir):
    """Rewrite one file, expanding the anonymous members listed in fixes.

    fixes: list of (line_no_1based, type_name). Returns (out_path, n).

    Each anonymous member is inlined as an anonymous struct definition
    -- unless the field names it would promote collide with the
    enclosing struct's own field names. C11 forbids that collision
    (Plan 9 lets the enclosing field shadow the anonymous one), so
    a colliding member is emitted as a named member instead
    (`TypeName typename_;`); its fields are then accessed through
    the name, and the enclosing struct's field keeps its meaning.
    """
    with open(path) as f:
        src_lines = f.readlines()
    for line_no, type_name in sorted(fixes, reverse=True):
        indent = re.match(r"(\s*)", src_lines[line_no - 1]).group(1)
        avoid = _enclosing_struct_field_names(tu, path, line_no)
        orig = src_lines[line_no - 1]
        comment = ""
        cm = re.search(r"/\*.*\*/\s*$", orig.rstrip("\n"))
        if cm:
            comment = " " + cm.group(0)
        if _promoted_names(tu, type_name) & avoid:
            # Collision: name the member instead of inlining it.
            new_lines = [indent + f"{type_name} {type_name.lower()}_;" + comment + "\n"]
            print(f"  note {path}:{line_no}: {type_name} named as {type_name.lower()}_ (fields collide with enclosing struct)")
        else:
            body = expand_type(tu, type_name, avoid)
            new_lines = [indent + "struct {" + comment + "\n"]
            new_lines.extend(indent + "    " + l + "\n" for l in body)
            new_lines.append(indent + "};\n")
        src_lines[line_no - 1:line_no] = new_lines
    out_path = os.path.join(out_dir, os.path.basename(path))
    with open(out_path, "w") as f:
        f.writelines(src_lines)
    return out_path, len(fixes)


def main():
    args = sys.argv[1:]
    if "--" not in args or "--out-dir" not in args:
        print("usage: fix-anon-refs.py --out-dir <dir> <c-file> -- <clang-args...>")
        return 1
    sep = args.index("--")
    head = args[:sep]
    clang_args = args[sep + 1:]
    oi = head.index("--out-dir")
    out_dir = head[oi + 1]
    cfile = [h for h in head if h not in ("--out-dir", out_dir)]
    if len(cfile) != 1:
        print("need exactly one C file")
        return 1
    cfile = cfile[0]
    os.makedirs(out_dir, exist_ok=True)

    idx = Index.create()
    tu = idx.parse(cfile, args=clang_args)
    if not tu:
        print(f"failed to parse {cfile}")
        return 1

    # Group anonymous-member diagnostics by file.
    by_file = {}
    for d in tu.diagnostics:
        if ANON_DIAG not in d.spelling:
            continue
        loc = d.location
        if loc.file is None:
            continue
        fpath = os.path.realpath(str(loc.file.name))
        # Only fix headers under the source tree, not the .c file itself.
        if os.path.realpath(fpath) == os.path.realpath(cfile):
            continue
        with open(fpath) as f:
            lines = f.readlines()
        text = lines[loc.line - 1]
        m = re.match(r"\s*([A-Za-z_][A-Za-z0-9_]*)\s*;", text)
        if not m:
            print(f"  WARN {fpath}:{loc.line}: cannot parse: {text.rstrip()}")
            continue
        by_file.setdefault(fpath, []).append((loc.line, m.group(1)))

    total = 0
    for fpath, fixes in sorted(by_file.items()):
        out_path, n = fix_file(fpath, tu, fixes, out_dir)
        print(f"{fpath}: fixed {n} anonymous member(s) -> {out_path}")
        total += n
    print(f"total fixed: {total}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
