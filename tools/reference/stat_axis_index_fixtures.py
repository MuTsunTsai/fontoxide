"""Generates the fixture of `test_stat_axis_index_comments_use_stat_order`.

fontTools' Tests/ttLib/tables/otConverters_test.py builds the font of that test
with fontBuilder.addFvar and otlLib.builder.buildStatTable, which fontoxide-ttlib
cannot use in its tests. This script runs the same code and saves the `STAT`,
`fvar` and `name` tables, dumped as in the test, to
crates/fontoxide-ttlib/tests/data/stat_axis_index.ttx.

    uv run --project tools/reference python tools/reference/stat_axis_index_fixtures.py
"""

import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "upstream" / "fonttools" / "Lib"))
sys.dont_write_bytecode = True

from fontTools.fontBuilder import addFvar
from fontTools.otlLib.builder import buildStatTable
from fontTools.ttLib import TTFont, newTable

OUT = ROOT / "crates" / "fontoxide-ttlib" / "tests" / "data" / "stat_axis_index.ttx"


def font():
    font = TTFont()
    font["name"] = newTable("name")
    font["name"].names = []
    addFvar(
        font,
        [
            ("wght", 100, 400, 900, "Weight"),
            ("GRAD", -1, 0, 1, "Grade"),
            ("ROND", 0, 0, 100, "Roundness"),
        ],
        [],
    )
    buildStatTable(
        font,
        [
            dict(tag="ROND", name="Roundness", values=[dict(value=0, name="Default")]),
            dict(
                tag="GRAD",
                name="Grade",
                values=[
                    dict(
                        nominalValue=0, rangeMinValue=-1, rangeMaxValue=1, name="Normal"
                    )
                ],
            ),
            dict(
                tag="wght",
                name="Weight",
                values=[dict(value=400, linkedValue=700, name="Regular")],
            ),
        ],
        locations=[dict(name="Combination", location={"ROND": 0, "wght": 400})],
        elidedFallbackName="Regular",
    )
    return font


def main():
    f = font()
    tags = ["STAT", "fvar", "name"]
    # The test compiles the tables before dumping them.
    for tag in tags:
        f[tag].compile(f)
    with open(OUT, "w", encoding="utf-8", newline="\n") as out:
        f.saveXML(out, tables=tags, newlinestr="\n")
    print(OUT.name)


if __name__ == "__main__":
    main()
