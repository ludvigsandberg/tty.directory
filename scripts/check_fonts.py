"""Checks the subset web fonts in static/fonts (run after re-subsetting; needs fonttools + brotli).

    python scripts/check_fonts.py

For each font: required OpenType features survived subsetting, the glyphs the UI uses are
present, and digits are tabular, either by default or via `tnum` (the CSS sets
`font-variant-numeric: tabular-nums` on numeric cells). Exits non-zero on failure.
"""

import sys
from pathlib import Path

from fontTools.ttLib import TTFont

# path -> required GSUB features (beyond what tabular digits need)
FONTS = {
    "static/fonts/IBMPlexSans.woff2": [],
    "static/fonts/GeistMono.woff2": [],
}
DIGITS = "0123456789"
# Glyphs the UI uses: ellipsis (truncation), middle dot (separators), down arrow (sort
# indicator), minus (Filters toggle).
NEEDED = (0x2026, 0x00B7, 0x2193, 0x2212)


def gsub_features(font):
    if "GSUB" not in font:
        return set()
    return {fr.FeatureTag for fr in font["GSUB"].table.FeatureList.FeatureRecord}


def apply_single_subst(font, feature, glyph):
    """Follow single substitutions of `feature` for `glyph` (what tnum uses)."""
    table = font["GSUB"].table
    for fr in table.FeatureList.FeatureRecord:
        if fr.FeatureTag != feature:
            continue
        for li in fr.Feature.LookupListIndex:
            lookup = table.LookupList.Lookup[li]
            for sub in lookup.SubTable:
                if lookup.LookupType == 7:  # extension
                    sub = sub.ExtSubTable
                mapping = getattr(sub, "mapping", None)
                if mapping and glyph in mapping:
                    return mapping[glyph]
    return glyph


def main():
    ok = True
    for path, features in FONTS.items():
        font = TTFont(path)
        cmap = font.getBestCmap()
        hmtx = font["hmtx"]
        present = gsub_features(font)
        missing = [f for f in features if f not in present]
        widths_default = {hmtx[cmap[ord(d)]][0] for d in DIGITS}
        if "tnum" in present:
            widths_tnum = {hmtx[apply_single_subst(font, "tnum", cmap[ord(d)])][0] for d in DIGITS}
        else:
            widths_tnum = widths_default
        tabular_default = len(widths_default) == 1
        tabular = len(widths_tnum) == 1
        axes = [(a.axisTag, a.minValue, a.maxValue) for a in font["fvar"].axes] if "fvar" in font else []
        print(f"{path}: {Path(path).stat().st_size} bytes, {len(cmap)} codepoints, axes {axes}")
        print(f"  features present: {', '.join(sorted(present))}")
        print(f"  digit widths: default={sorted(widths_default)}"
              f" {'(tabular by default)' if tabular_default else ''}"
              f" with tnum={sorted(widths_tnum)}{'' if 'tnum' in present else ' (no tnum feature)'}")
        if missing:
            print(f"  FAIL: missing features {missing}")
            ok = False
        if not tabular:
            print("  FAIL: digits are not tabular, by default or with tnum")
            ok = False
        for cp in NEEDED:
            if cp not in cmap:
                print(f"  FAIL: missing U+{cp:04X}")
                ok = False
    print("OK" if ok else "FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
