"""Generates the fixtures of the CFFToCFF2Test port in crates/fontoxide-ttlib/tests/cff2_to_cff.rs.

Converts Tests/cffLib/data/CFFToCFF2-1.otf to CFF2 as test_conversion does, saves the font and
reads it back, and writes the TTX of its CFF2 table, to compare the conversion with.

Also builds the font of test_conversion_without_glyph_names_in_post with FontBuilder (not
ported), saves it as TTX, and writes the CFF2 table that the conversion of the freshly loaded
font makes.

    uv run --project tools/reference python tools/reference/cff_to_cff2_fixtures.py
"""

import io
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "upstream" / "fonttools" / "Lib"))
sys.dont_write_bytecode = True

from fontTools.cffLib.CFFToCFF2 import convertCFFToCFF2
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.ttLib import TTFont

DATA = ROOT / "upstream" / "fonttools" / "Tests" / "cffLib" / "data"
OUT = ROOT / "crates" / "fontoxide-ttlib" / "tests" / "data"


def write_table(font, tag, name):
    out = io.StringIO()
    font.saveXML(out, tables=[tag], newlinestr="\n")
    lines = [l for l in out.getvalue().splitlines() if not l.startswith("<ttFont ")]
    (OUT / name).write_text("\n".join(lines) + "\n", encoding="utf-8")


def convert_and_reload(font):
    convertCFFToCFF2(font)
    buf = io.BytesIO()
    font.save(buf)
    buf.seek(0)
    return TTFont(buf)


def without_glyph_names_in_post():
    # The font of test_conversion_without_glyph_names_in_post.
    glyphOrder = [".notdef", "A", "A.alt"]
    fb = FontBuilder(1000, isTTF=False)
    fb.setupGlyphOrder(glyphOrder)
    fb.setupCharacterMap({0x41: "A"})
    charStrings = {}
    for i, glyphName in enumerate(glyphOrder):
        pen = T2CharStringPen(500, None)
        pen.moveTo((0, 0))
        pen.lineTo((100 + i * 10, 0))
        pen.lineTo((0, 100))
        pen.closePath()
        charStrings[glyphName] = pen.getCharString()
    fb.setupCFF("TestCFF", {}, charStrings, {})
    fb.setupHorizontalMetrics({glyphName: (500, 0) for glyphName in glyphOrder})
    fb.setupHorizontalHeader()
    fb.setupNameTable({"familyName": "TestCFF", "styleName": "Regular"})
    fb.setupOS2()
    fb.setupPost(keepGlyphNames=False)
    fb.font["head"].created = fb.font["head"].modified = 0
    buf = io.BytesIO()
    fb.save(buf)
    data = buf.getvalue()

    name = "cff_without_glyph_names_in_post"
    with open(OUT / f"{name}.ttx", "w", encoding="utf-8", newline="\n") as f:
        TTFont(io.BytesIO(data), recalcTimestamp=False).saveXML(f, newlinestr="\n")
    font = convert_and_reload(TTFont(io.BytesIO(data)))
    assert font.getGlyphOrder() == [".notdef", "A", "glyph00002"]
    write_table(font, "CFF2", f"{name}.CFF2.ttx")


def main():
    font = convert_and_reload(TTFont(DATA / "CFFToCFF2-1.otf"))
    write_table(font, "CFF2", "CFFToCFF2-1.CFF2.ttx")
    without_glyph_names_in_post()


if __name__ == "__main__":
    main()
