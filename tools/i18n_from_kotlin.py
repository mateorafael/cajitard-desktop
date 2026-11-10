#!/usr/bin/env python3
"""Regenerate assets/i18n/{es,en}.json from the Android app's I18n.kt (single source of truth for texts)."""
import json, re, sys, pathlib
src = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "/workspace/listo-pos/app/app/src/main/java/com/listo/pos/ui/I18n.kt").read_text()
def unesc(s):
    out, i = [], 0
    while i < len(s):
        c = s[i]
        if c == "\\" and i + 1 < len(s):
            n = s[i + 1]
            if n == "u": out.append(chr(int(s[i + 2:i + 6], 16))); i += 6; continue
            out.append({"n": "\n", "t": "\t", '"': '"', "\\": "\\", "$": "$", "'": "'"}.get(n, n)); i += 2; continue
        out.append(c); i += 1
    return "".join(out)
pair = re.compile(r'"((?:[^"\\]|\\.)*)"\s+to\s+"((?:[^"\\]|\\.)*)"')
es_start = src.index("val ES"); en_start = src.index("val EN")
root = pathlib.Path(__file__).resolve().parent.parent / "assets" / "i18n"
for name, body in (("es", src[es_start:en_start]), ("en", src[en_start:])):
    d = {unesc(k): unesc(v) for k, v in pair.findall(body)}
    (root / f"{name}.json").write_text(json.dumps(d, ensure_ascii=False, indent=0, sort_keys=True))
    print(name, len(d))
