#!/usr/bin/env python3
"""Regenerate the vendored keyboard and Rust allowlist. Not run at build time."""
import hashlib
import json
import sys
from pathlib import Path
from urllib.request import urlopen

VENDOR = Path(__file__).resolve().parents[1] / "web" / "vendor"
UNICODE = "https://www.unicode.org/"
CLDR = "https://raw.githubusercontent.com/unicode-org/cldr-json/49.0.0/cldr-json/"

TONES_JA = ("薄い肌色", "やや薄い肌色", "中間の肌色", "やや濃い肌色", "濃い肌色")
TONES_EN = ("light skin tone", "medium-light skin tone", "medium skin tone", "medium-dark skin tone", "dark skin tone")
JA_TONE = {name: i for i, name in enumerate(TONES_JA)}
EN_TONE = {name: i for i, name in enumerate(TONES_EN)}


def compact_search(search):
    """Deduplicate skin-tone and derived variants against their base emoji entry."""
    all_entries = {}
    by_name = {}
    for entries in search.values():
        for entry in entries:
            if isinstance(entry[1], int):
                return search  # already compacted
            idx, label, eng, words = entry
            all_entries[idx] = (label, eng, words)
            by_name.setdefault((label, eng), idx)

    compacted = {}
    for group, entries in search.items():
        out = []
        for idx, label, eng, words in entries:
            base_idx = None
            sl = se = ""
            if ": " in label and ": " in eng:
                for splitter in (lambda s: s.rsplit(": ", 1), lambda s: s.split(": ", 1)):
                    bl, cand_sl = splitter(label)
                    be, cand_se = splitter(eng)
                    cand = by_name.get((bl, be))
                    if cand is not None and cand != idx:
                        base_idx, sl, se = cand, cand_sl, cand_se
                        break
            if base_idx is not None:
                bl, be, bw = all_entries[base_idx]
                w_tokens = words.split()
                w_set = set(w_tokens)
                b_set = set(bw.split())
                if b_set.issubset(w_set):
                    extra_tokens = [w for w in w_tokens if w not in b_set]
                    base_name_toks = set((bl + " " + be).split())
                    has_base_names = base_name_toks.issubset(w_set | set((label + " " + eng).split()))
                    if has_base_names and sl in JA_TONE and se in EN_TONE and JA_TONE[sl] == EN_TONE[se]:
                        tone_toks = set((sl + " " + se).split()) | base_name_toks
                        if not any(w not in tone_toks for w in extra_tokens):
                            out.append([idx, base_idx, JA_TONE[sl]])
                            continue
                    sl_parts = sl.split(" ")
                    se_parts = se.split(", ")
                    if (has_base_names and len(sl_parts) == 2 and len(se_parts) == 2 and
                            sl_parts[0] in JA_TONE and sl_parts[1] in JA_TONE and
                            se_parts[0] in EN_TONE and se_parts[1] in EN_TONE and
                            JA_TONE[sl_parts[0]] == EN_TONE[se_parts[0]] and
                            JA_TONE[sl_parts[1]] == EN_TONE[se_parts[1]]):
                        tone_toks = set((sl + " " + se.replace(",", "")).split()) | base_name_toks
                        if not any(w not in tone_toks for w in extra_tokens):
                            out.append([idx, base_idx, JA_TONE[sl_parts[0]], JA_TONE[sl_parts[1]]])
                            continue
                    out.append([idx, base_idx, sl, se, " ".join(extra_tokens)])
                    continue
            out.append([idx, label, eng, words])
        compacted[group] = out
    return compacted


def read(url, expected):
    with urlopen(url, timeout=60) as source:
        body = source.read()
    if hashlib.sha256(body).hexdigest() != expected:
        raise ValueError(f"Unexpected data for {url}")
    return body.decode("utf-8")


def annotations(lang, base, derived):
    path = CLDR + f"cldr-annotations-full/annotations/{lang}/annotations.json"
    extra = CLDR + f"cldr-annotations-derived-full/annotationsDerived/{lang}/annotations.json"
    return (json.loads(read(path, base))["annotations"]["annotations"] |
            json.loads(read(extra, derived))["annotationsDerived"]["annotations"])


def main():
    license_text = read(UNICODE + "license.txt",
                        "e7a93b009565cfce55919a381437ac4db883e9da2126fa28b91d12732bc53d96")
    test = read(UNICODE + "Public/18.0.0/emoji/emoji-test.txt",
                "8f3735cda1f92a779d78af67cf86066bb1f07143dc22f2ac29394d9bc57ab21a")
    ja = annotations("ja", "e42dacabf2eee0aab36c168c995efeaf8add896f8940c5ee86a809d85c2816e7",
                     "3d83cf7e4093f7fe77055dc21b1a3a65cd8f48a0249127552d58d3b058dbe4cd")
    en = annotations("en", "6b6b6e0e5f211bc31cf3fa39f385d80dea6cd19ee19bbc6db9071fce3ae5d360",
                     "7aad034f689cb6553f8d7366bfee8c4ea2818c7776907bc5118aab575223dea3")
    groups = {}
    for line in test.splitlines():
        if line.startswith("# group: "):
            group = line.removeprefix("# group: ")
        if "; fully-qualified" in line:
            glyph = "".join(chr(int(n, 16)) for n in line.split(";")[0].split())
            # Show established glyphs first on older phones that may still
            # render the newest releases as empty boxes.
            major = int(line.split("#", 1)[1].split()[1].split(".")[0][1:])
            groups.setdefault(group, []).append((major >= 17, glyph))
    # Sorted UTF-8 strings for Rust binary search; search index in CLDR order.
    palette = sorted(g for group in groups.values() for _, g in group)
    positions = {g: i for i, g in enumerate(palette)}
    assert len(positions) == len(palette) == 3963 and max(map(len, palette)) == 10
    search = {}
    for group, glyphs in groups.items():
        records = []
        for _, glyph in sorted(glyphs, key=lambda pair: pair[0]):
            key = glyph.replace("\ufe0f", "")
            name = ja[key]["tts"][0]
            english = en[key]["tts"][0]
            words = dict.fromkeys(ja[key]["default"] + en[key]["default"])
            words.pop(name, None)
            words.pop(english, None)
            records.append([positions[glyph], name, english, " ".join(words)])
        search[group] = records

    def write(name, data):
        (VENDOR / name).write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n",
                                   encoding="utf-8")

    (VENDOR / "unicode-LICENSE.txt").write_text(license_text, encoding="utf-8")
    write("emoji-18.json", palette)
    write("emoji-search-18.json", compact_search(search))


if __name__ == "__main__":
    if "--compact" in sys.argv[1:]:
        path = VENDOR / "emoji-search-18.json"
        data = json.loads(path.read_text(encoding="utf-8"))
        compacted = compact_search(data)
        path.write_text(json.dumps(compacted, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8")
    else:
        main()
