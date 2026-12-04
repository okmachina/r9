#!/usr/bin/env python3
"""Discover anonymous struct/union members in Plan 9 headers and the
member accesses that go through them, using libclang.

Usage: PYTHONPATH=.../site-packages python3 discover-anon.py <header...> -- <c-file> [clang-args...]
"""
import sys
from clang.cindex import Index, CursorKind, TypeKind

def is_anon_field(cursor):
    """True if cursor is a FIELD_DECL with no name (anonymous member)."""
    return (cursor.kind == CursorKind.FIELD_DECL
            and not cursor.spelling
            and cursor.type.kind in (TypeKind.RECORD, TypeKind.ELABORATED))

def walk(cursor, depth=0):
    yield cursor
    for child in cursor.get_children():
        yield from walk(child, depth + 1)

def main():
    args = sys.argv[1:]
    if "--" not in args:
        print("usage: discover-anon.py <header...> -- <c-file> [clang-args...]")
        return 1
    sep = args.index("--")
    headers = args[:sep]
    rest = args[sep + 1:]
    if not rest:
        print("need a C file after --")
        return 1
    cfile = rest[0]
    clang_args = rest[1:]

    idx = Index.create()
    # Parse the C file (which includes the headers) as one translation unit.
    tu = idx.parse(cfile, args=clang_args)
    if not tu:
        print("failed to parse", cfile)
        return 1

    print("=== diagnostics ===")
    for d in tu.diagnostics:
        print(f"  {d.severity}: {d.spelling} ({d.location.file}:{d.location.line})")

    print("\n=== anonymous members (FIELD_DECL with no spelling) ===")
    anon = []
    for cur in walk(tu.cursor):
        if is_anon_field(cur):
            # find enclosing struct
            parent = cur.semantic_parent
            pname = parent.spelling if parent else "?"
            loc = cur.location
            print(f"  {loc.file}:{loc.line}: struct {pname} has anonymous member of type {cur.type.spelling}")
            anon.append(cur)

    print(f"\n=== total anonymous members: {len(anon)} ===")
    return 0

if __name__ == "__main__":
    sys.exit(main())
