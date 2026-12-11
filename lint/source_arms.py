#!/usr/bin/env python3
"""Every Source match names every variant.

usage: source_arms.py [--root DIR] --check

A `match self` in `impl Source` that uses `_`, or `matches!(self, ...)`,
still compiles when a variant is added. The new source keeps the old
default. That default treated every aggregator as remote-only, so Y
Combinator would have been read as remote (abf8270). Name every variant,
as `remote_only` does. The compiler then fails until the new source decides.
"""

import re
import sys
from pathlib import Path

REL = "crates/loker-sources/src/lib.rs"


def variants(text):
    m = re.search(r"pub enum Source \{", text)
    if not m:
        return None
    i = m.end()
    depth = 1
    while i < len(text) and depth:
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
        i += 1
    body = text[m.end() : i - 1]
    return re.findall(r"(?m)^\s*([A-Z][A-Za-z0-9]*)\b", body)


def balanced(text, open_at):
    depth = 0
    i = open_at
    while i < len(text):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return text[open_at + 1 : i], i
        i += 1
    return None, None


def impl_bodies(text):
    bodies = []
    for m in re.finditer(r"impl Source \{", text):
        brace = m.end() - 1
        body, _ = balanced(text, brace)
        if body is not None:
            bodies.append((brace + 1, body))
    return bodies


def split_arms(body):
    depth = 0
    buf = []
    arms = []

    def push():
        if "".join(buf).strip():
            arms.append("".join(buf))
        buf.clear()

    i = 0
    while i < len(body):
        ch = body[i]
        if ch in "{([":
            depth += 1
        elif ch in "})]":
            depth -= 1
        buf.append(ch)
        if depth == 0 and ch == "}":
            rest = body[i + 1 :].lstrip()
            if rest.startswith("Source::") or rest.startswith("_"):
                push()
        elif depth == 0 and ch == ",":
            push()
        i += 1
    push()
    return arms


def fn_name(text, pos):
    prev = text.rfind("fn ", 0, pos)
    if prev < 0:
        return "match"
    m = re.match(r"fn ([A-Za-z0-9_]+)", text[prev:])
    return m.group(1) if m else "match"


def bare_wildcard(pattern):
    for alt in pattern.split("|"):
        alt = alt.strip()
        if alt == "_" or alt.startswith("_ "):
            return True
    return False


def check(text):
    names = variants(text)
    if not names:
        return ["no `pub enum Source` in " + REL]
    errors = []
    for start, body in impl_bodies(text):
        for m in re.finditer(r"match self \{", body):
            arm_body, _ = balanced(body, m.end() - 1)
            if arm_body is None:
                errors.append(f"{REL}: a `match self` is not closed")
                continue
            named = set()
            wild = False
            for arm in split_arms(arm_body):
                if "=>" not in arm:
                    continue
                pattern = arm.split("=>", 1)[0]
                named.update(re.findall(r"Source::([A-Za-z0-9_]+)", pattern))
                wild = wild or bare_wildcard(pattern)
            fn = fn_name(text, start + m.start())
            missing = [n for n in names if n not in named]
            if wild or missing:
                detail = "uses `_`" if wild else "skips " + ", ".join(missing)
                errors.append(
                    f"{REL}: `{fn}` {detail}. Name every Source variant "
                    f"({', '.join(names)}), as `remote_only` does. A wildcard "
                    "is how Y Combinator was treated as remote-only (abf8270)."
                )
        if "matches!(self" in body:
            fn = fn_name(text, start + body.index("matches!(self"))
            errors.append(
                f"{REL}: `{fn}` uses `matches!(self, ...)`, which defaults every "
                "unnamed variant. Match every Source variant, as `remote_only` does."
            )
    return errors


def main(argv):
    root = Path.cwd()
    if "--root" in argv:
        k = argv.index("--root")
        root = Path(argv[k + 1])
        argv = argv[:k] + argv[k + 2 :]
    if argv != ["--check"]:
        sys.exit(__doc__)
    path = root / REL
    errors = check(path.read_text(encoding="utf-8"))
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"source arms ok: every Source match names every variant in {REL}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
