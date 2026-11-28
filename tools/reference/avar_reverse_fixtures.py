"""Generates the fixtures of crates/fontoxide-varlib/tests/avar_cli.rs.

Builds small variable fonts like the ones of fontTools' Tests/varLib/avar_*_test.py
(saved in crates/fontoxide-varlib/tests/data/avar), runs the command lines
`varLib.avar.map`, `.reverse`, `.roundtrip`, `.analyze` and `.reachability` on
them, and also calls `reverse()` for full-precision coordinates. Everything goes
to crates/fontoxide-varlib/tests/data/avar/cases.json:

- "cli": the command, its arguments (font files relative to the data folder),
  its exit code, stdout and stderr (first line only for usage errors).
- "reverse": the font, target, options, and the (location, error) returned.

    uv run --project tools/reference python tools/reference/avar_reverse_fixtures.py
"""

import contextlib
import io
import json
import os
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "upstream" / "fonttools" / "Lib"))
sys.dont_write_bytecode = True
os.environ.setdefault("COLUMNS", "80")

from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables import otTables
from fontTools.ttLib.tables._f_v_a_r import Axis
from fontTools.varLib import builder
from fontTools.varLib.avar import analyze, map as avar_map, reachability
from fontTools.varLib.avar import reverse as avar_reverse, roundtrip

OUT = ROOT / "crates" / "fontoxide-varlib" / "tests" / "data" / "avar"
AMSTELVAR = ROOT / "upstream" / "fonttools" / "Tests" / "ttLib" / "tables" / "data"
AMSTELVAR = AMSTELVAR / "Amstelvar-avar2.subset.ttf"


def make_font(tags=("aaaa", "bbbb", "cccc"), hidden=(), positive=()):
    """`make_font` of avar_reverse_test.py."""
    font = TTFont()
    font["fvar"] = newTable("fvar")
    for tag in tags:
        axis = Axis()
        axis.axisTag = tag
        axis.minValue = 400 if tag in positive else 100
        axis.defaultValue = 400
        axis.maxValue = 900
        axis.flags = int(tag in hidden)
        axis.axisNameID = 256
        font["fvar"].axes.append(axis)
    return font


def add_avar2(font, supports, deltas):
    """`add_avar2` of avar_reverse_test.py."""
    tags = [a.axisTag for a in font["fvar"].axes]
    avar = font["avar"] = newTable("avar")
    avar.majorVersion, avar.minorVersion = 2, 0
    avar.segments = {tag: {-1: -1, 0: 0, 1: 1} for tag in tags}
    avar.table = otTables.avar()
    avar.table.VarIdxMap = None
    region_list = builder.buildVarRegionList(supports, tags)
    data = builder.buildVarData(
        range(len(supports)),
        [
            [round(v * 16384) for v in deltas.get(tag, [0] * len(supports))]
            for tag in tags
        ],
    )
    avar.table.VarStore = builder.buildVarStore(region_list, [data])
    return avar


def analyze_font(supports=None, deltas=None, segments=None):
    """`make_font` of avar_analyze_test.py."""
    font = TTFont()
    font["fvar"] = newTable("fvar")
    for tag in ("wght", "wdth", "priv"):
        axis = Axis()
        axis.axisTag = tag
        axis.minValue, axis.defaultValue, axis.maxValue = -1, 0, 1
        axis.flags = int(tag == "priv")
        axis.axisNameID = 256
        font["fvar"].axes.append(axis)
    if supports is not None or segments is not None:
        avar = font["avar"] = newTable("avar")
        avar.majorVersion = 2 if supports is not None else 1
        avar.segments = {tag: {-1: -1, 0: 0, 1: 1} for tag in ("wght", "wdth", "priv")}
        avar.segments.update(segments or {})
        if supports is not None:
            avar.table = otTables.avar()
            avar.table.VarIdxMap = None
            avar.table.VarStore = builder.buildVarStore(
                builder.buildVarRegionList(supports, ["wght", "wdth", "priv"]),
                [
                    builder.buildVarData(
                        range(len(supports)),
                        [
                            [
                                round(v * 16384)
                                for v in (deltas or {}).get(tag, [0] * len(supports))
                            ]
                            for tag in ("wght", "wdth", "priv")
                        ],
                    )
                ],
            )
    return font


def map_font(version):
    """The `font` fixture of avar_map_test.py."""
    font = TTFont()
    font["fvar"] = newTable("fvar")
    for tag, triple in (("wght", (100, 400, 900)), ("wdth", (50, 100, 125))):
        axis = Axis()
        axis.axisTag = tag
        axis.minValue, axis.defaultValue, axis.maxValue = triple
        axis.axisNameID = 256
        font["fvar"].axes.append(axis)
    if version is not None:
        avar = font["avar"] = newTable("avar")
        avar.majorVersion = version
        avar.segments = {
            "wght": {-1: -1, 0: 0, 0.5: 0.75, 1: 1},
            "wdth": {-1: -1, 0: 0, 1: 1},
        }
        if version == 2:
            avar.table = otTables.avar()
            avar.table.VarIdxMap = None
            avar.table.VarStore = builder.buildVarStore(
                builder.buildVarRegionList([{"wght": (0, 1, 1)}], ["wght", "wdth"]),
                [builder.buildVarData([0], [[0], [4096]])],
            )
    return font


def fonts():
    out = {}
    out["map-none.ttf"] = map_font(None)
    out["map-avar1.ttf"] = map_font(1)
    out["map-avar2.ttf"] = map_font(2)

    out["identity3.ttf"] = make_font()
    out["identity1.ttf"] = make_font(("aaaa",))

    font = make_font(("aaaa", "bbbb"))
    add_avar2(font, [{"aaaa": (0, 1, 1)}], {"bbbb": [0.5]})
    out["coupled.ttf"] = font

    font = make_font(("aaaa",))
    add_avar2(font, [{"aaaa": (0, 1, 1)}], {"aaaa": [-0.5]})
    out["saturating.ttf"] = font

    font = make_font(hidden=("cccc",))
    add_avar2(font, [{"aaaa": (0, 1, 1), "bbbb": (0, 1, 1)}], {"cccc": [0.5]})
    out["product.ttf"] = font

    font = make_font(hidden=("cccc",))
    add_avar2(font, [{"aaaa": (0, 1, 1), "bbbb": (0, 1, 1)}], {"cccc": [1.5]})
    out["product-steep.ttf"] = font

    font = make_font(hidden=("cccc",), positive=("aaaa", "bbbb"))
    add_avar2(
        font,
        [{"aaaa": (0, 1, 1)}, {"bbbb": (0, 1, 1)}],
        {"aaaa": [-1, 0], "bbbb": [0, -1], "cccc": [1, 1]},
    )
    out["sparse.ttf"] = font

    font = make_font(("aaaa",))
    add_avar2(
        font, [{"aaaa": (-1, -1, 0)}, {"aaaa": (0, 1, 1)}], {"aaaa": [-1, 1]}
    )
    out["clipping.ttf"] = font

    for name, peak in (("jump-neg1", -1), ("jump-neg05", -0.5), ("jump05", 0.5), ("jump1", 1)):
        font = make_font(hidden=("cccc",))
        add_avar2(
            font,
            [{"aaaa": (peak, peak, peak), "bbbb": (0, 1, 1)}],
            {"aaaa": [-2 * peak], "cccc": [1]},
        )
        out[f"{name}.ttf"] = font

    font = make_font(("aaaa", "bbbb", "cccc", "dddd"), hidden=("dddd",))
    add_avar2(
        font,
        [{"aaaa": (0.5, 0.5, 0.5), "bbbb": (-0.5, -0.5, -0.5), "cccc": (0, 1, 1)}],
        {"aaaa": [-1], "bbbb": [1], "dddd": [1]},
    )
    out["jump-planes.ttf"] = font

    font = make_font(hidden=("cccc",))
    avar = add_avar2(
        font,
        [{"aaaa": (0.5, 0.5, 0.5), "bbbb": (0, 1, 1)}],
        {"aaaa": [-1], "cccc": [1]},
    )
    avar.segments["aaaa"] = {-1: -1, 0: 0, 0.25: 0.5, 0.5: 0, 0.75: 0.5, 1: 1}
    out["jump-folded.ttf"] = font

    font = make_font(hidden=("cccc",))
    avar = add_avar2(
        font,
        [{}, {"aaaa": (0, 0.8, 1), "bbbb": (0, 0.7, 1)}, {"aaaa": (-1, -0.8, 0), "cccc": (0, 1, 1)}],
        {"aaaa": [0.125, 0.5, 0], "bbbb": [0, 0, -0.25], "cccc": [0, 0.5, 0.25]},
    )
    avar.segments["aaaa"] = {-1: -1, 0: 0, 0.5: 0.7, 1: 1}
    out["mixed.ttf"] = font

    font = make_font(("aaaa",))
    font["avar"] = newTable("avar")
    font["avar"].segments = {"aaaa": {-1: -1, 0: 0, 0.25: 0.5, 0.75: 0.5, 1: 1}}
    out["plateau1.ttf"] = font

    out["analyze-identity.ttf"] = analyze_font()
    out["analyze-hidden.ttf"] = analyze_font(
        [{"priv": (0, 1, 1)}, {"wght": (0, 0.5, 1), "wdth": (-1, -0.5, 0)}],
        {"priv": [1, 1]},
    )
    font = analyze_font(
        [{"wght": (0, 0.5, 1)}],
        {"priv": [1]},
        {"wght": {-1: -1, 0: 0, 0.25: 0.5, 0.5: 0.5, 1: 1}},
    )
    axis = font["fvar"].axes[0]
    axis.minValue, axis.defaultValue, axis.maxValue = 100, 400, 900
    out["analyze-preimages.ttf"] = font
    out["analyze-bounds.ttf"] = analyze_font(
        [
            {},
            {"wght": (0, 0.5, 1)},
            {"wght": (-1, -0.5, 0), "wdth": (0, 1, 1)},
            {"priv": (0, 1, 1)},
        ],
        {"wght": [0.1, 0.75, -0.5, 1], "priv": [0.25, -0.5, 1, 1]},
    )
    out["analyze-bias.ttf"] = analyze_font([{}], {"priv": [2]})
    out["analyze-tent.ttf"] = analyze_font([{"wght": (0, 0.5, 1)}], {"priv": [1]})
    out["analyze-hyperbola.ttf"] = analyze_font(
        [{"wght": (0, 1, 1), "wdth": (0, 1, 1)}], {"priv": [1]}
    )
    out["analyze-peak.ttf"] = analyze_font(
        [{"wght": (0, 0.5, 1), "wdth": (0, 0.5, 1)}], {"priv": [1]}
    )
    out["analyze-saddle.ttf"] = analyze_font(
        [{"wght": (-1, -1, 0)}, {"wght": (0, 1, 1)}, {"wdth": (-1, -1, 0)},
         {"wdth": (0, 1, 1)}, {"wght": (0, 1, 1), "wdth": (0, 1, 1)}],
        {"priv": [0.25, -0.5, 0.75, -0.25, 1.5], "wght": [0, 0, 0, 0, -0.25]},
        {"wdth": {-1: -1, 0: 0, 0.4: 0.6, 1: 1}},
    )
    return out


def run_cli(module, args):
    out, err = io.StringIO(), io.StringIO()
    code = 0
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try:
            result = module.main(args)
            code = result or 0
        except SystemExit as e:
            code = e.code if isinstance(e.code, int) else 1
    return code, out.getvalue(), err.getvalue()


def cli_cases():
    cases = []
    for font in ("map-none.ttf", "map-avar1.ttf", "map-avar2.ttf"):
        for flags in ([], ["-f"], ["-f", "-o"], ["-i"], ["-i", "-f", "-o"]):
            for coords in ([], ["wght=650"], ["wght=0.5", "wdth=-0.25"], ["wdth=87.5"]):
                cases.append(("map", [*flags, font, *coords]))
    cases.append(("map", ["map-avar1.ttf", "wght"]))
    cases.append(("map", ["map-avar1.ttf", "XXXX=1"]))

    reverse_inputs = [
        ("identity3.ttf", [["-i", "aaaa=0.4"], ["aaaa=600"], ["-i", "-o", "--vary", "aaaa,bbbb", "aaaa=0.5", "bbbb=0.25"],
                           ["-i", "-o", "--pin", "bbbb=650,cccc", "aaaa=0.3"], ["-i", "--pin", "bbbb", "aaaa=0.3333333333333333"]]),
        ("identity1.ttf", [["-i", "-o", "aaaa=0.6"], ["-i", "aaaa=0.6"], ["-i", "--pin", "aaaa=1000", "aaaa=0"],
                           ["-i", "--pin", "aaaa=nan", "aaaa=0"], ["-i", "--pin", "XXXX", "aaaa=0"], ["-i", "--pin", "aaaa=", "aaaa=0"]]),
        ("coupled.ttf", [[], ["-f"], ["-i", "-o", "-f"], ["--show-error", "aaaa=600", "bbbb=700"],
                         ["--show-error", "-i", "-o", "aaaa=0.4", "bbbb=0.6"], ["-i", "bbbb=0.3"]]),
        ("saturating.ttf", [["-i", "--show-error", "aaaa=1"], ["-i", "-o", "--show-error", "aaaa=0.3"]]),
        ("product.ttf", [["-i", "-o", "--show-error", "aaaa=0.2", "bbbb=0.6", "cccc=0.06"], ["--show-error", "aaaa=600", "bbbb=700"]]),
        ("product-steep.ttf", [["-i", "-o", "--show-error", "cccc=1"]]),
        ("sparse.ttf", [["-i", "--show-error", "cccc=0.75"], ["-i", "--show-error", "--pin", "aaaa=400", "cccc=0.75"]]),
        ("clipping.ttf", [["-i", "-o", "--show-error", f"aaaa={t}"] for t in (0.5, 1, -1, 0.123)]),
        ("jump05.ttf", [["-i", "-o", "--show-error", "aaaa=0", "bbbb=0.5", "cccc=0.25"],
                        ["-i", "-o", "--show-error", "aaaa=-0.5", "bbbb=0.5", "cccc=0.5"],
                        ["-i", "-o", "--show-error", "--vary", "bbbb", "aaaa=-0.5", "bbbb=0.5", "cccc=0.5"]]),
        ("jump-neg05.ttf", [["-i", "-o", "--show-error", "aaaa=0.5", "bbbb=0.5", "cccc=0.5"]]),
        ("jump1.ttf", [["-i", "-o", "--show-error", "aaaa=-1", "bbbb=0.5", "cccc=0.5"]]),
        ("jump-neg1.ttf", [["-i", "-o", "--show-error", "aaaa=1", "bbbb=0.5", "cccc=0.5"]]),
        ("jump-planes.ttf", [["-i", "-o", "--show-error", "aaaa=-0.5", "bbbb=-0.5", "cccc=0.5", "dddd=0.5"]]),
        ("jump-folded.ttf", [["-i", "-o", "--show-error", "aaaa=-1", "bbbb=0.5", "cccc=0.5"]]),
        ("mixed.ttf", [["-i", "-o", "--show-error", "aaaa=0.3", "bbbb=0.2", "cccc=0.4"],
                       ["--show-error", "aaaa=300", "bbbb=750"]]),
        ("plateau1.ttf", [["-i", "-o", "--show-error", "aaaa=0.5"], ["-i", "--show-error", "aaaa=0.2"]]),
    ]
    for font, variants in reverse_inputs:
        for args in variants:
            # Keep the order: options first, then the font, then coordinates.
            options, coords = [], []
            it = iter(args)
            for a in it:
                if a in ("--pin", "--vary"):
                    options.extend((a, next(it)))
                elif a.startswith("-"):
                    options.append(a)
                else:
                    coords.append(a)
            cases.append(("reverse", [*options, font, *coords]))
    for font, coords in (
        ("coupled.ttf", ["aaaa=600", "bbbb=700"]),
        ("product.ttf", ["aaaa=600", "bbbb=700"]),
        ("mixed.ttf", ["aaaa=300", "bbbb=750"]),
        ("jump05.ttf", ["aaaa=650", "bbbb=650"]),
    ):
        for flags in ([], ["-o"], ["-f", "-o"]):
            cases.append(("roundtrip", ["--show-error", *flags, font, *coords]))
    cases.append(("roundtrip", ["-o", "--show-error", "--vary", "aaaa", "--pin", "bbbb=650,cccc", "product.ttf", "aaaa=600", "bbbb=650"]))

    for font in (
        "analyze-identity.ttf", "analyze-hidden.ttf", "analyze-preimages.ttf",
        "analyze-bounds.ttf", "analyze-bias.ttf", "analyze-tent.ttf",
        "analyze-hyperbola.ttf", "analyze-peak.ttf", "analyze-saddle.ttf",
        "map-avar2.ttf", "jump05.ttf", "mixed.ttf", "Amstelvar-avar2.subset.ttf",
    ):
        cases.append(("analyze", [font]))
    for args in (
        ["--axes", "wght", "--contour", "priv=0.25", "--samples", "2", "analyze-tent.ttf"],
        ["--axes", "wght", "--contour", "priv=0", "--samples", "2", "analyze-tent.ttf"],
        ["--axes", "wght", "--contour", "priv=0.3", "analyze-saddle.ttf"],
        ["--axes", "wdth", "--contour", "priv=0.1", "--at", "wght=0.5", "analyze-saddle.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=0.25", "--samples", "17", "analyze-hyperbola.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=1", "--samples", "3", "analyze-peak.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=0.5", "--samples", "9", "analyze-peak.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=0.3", "--samples", "13", "analyze-saddle.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=0", "--samples", "11", "analyze-saddle.ttf"],
        ["--axes", "wght,wdth", "--contour", "wght=0.1", "--samples", "8", "analyze-saddle.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=0", "--samples", "5", "analyze-tent.ttf"],
        ["--axes", "wdth,wght", "--contour", "priv=0.2", "--samples", "7", "analyze-bounds.ttf"],
        ["--axes", "aaaa", "--contour", "cccc=0.5", "jump05.ttf"],
        ["--axes", "priv", "--contour", "priv=0", "analyze-tent.ttf"],
        ["--axes", "wght,wght", "--contour", "priv=0", "analyze-tent.ttf"],
        ["--axes", "wght,wdth", "--contour", "priv=0", "--samples", "1000", "analyze-tent.ttf"],
        ["--contour", "priv=0", "analyze-tent.ttf"],
        ["--axes", "wght", "analyze-tent.ttf"],
    ):
        cases.append(("analyze", args))
    for args in (
        ["-i", "analyze-identity.ttf", "priv=0.5"],
        ["analyze-identity.ttf", "wght=2"],
        ["-i", "analyze-identity.ttf"],
        ["-i", "analyze-identity.ttf", "wght=0"],
        ["-i", "--tolerance", "0.11", "analyze-identity.ttf", "wght=1.1"],
        ["-i", "analyze-hyperbola.ttf", "priv=0.25"],
        ["-i", "analyze-tent.ttf", "priv=0.5"],
        ["-i", "analyze-tent.ttf", "wght=0.75", "priv=0.25"],
        ["-i", "identity3.ttf", "aaaa=0.5"],
        ["-i", "mixed.ttf", "cccc=0.3"],
    ):
        cases.append(("reachability", args))
    return cases


MODULES = {
    "map": avar_map,
    "reverse": avar_reverse,
    "roundtrip": roundtrip,
    "analyze": analyze,
    "reachability": reachability,
}


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, font in fonts().items():
        font.save(OUT / name)
    (OUT / "Amstelvar-avar2.subset.ttf").write_bytes(AMSTELVAR.read_bytes())
    cwd = os.getcwd()
    os.chdir(OUT)
    try:
        cli = []
        for command, args in cli_cases():
            code, out, err = run_cli(MODULES[command], args)
            cli.append(dict(command=command, args=args, code=code, stdout=out, stderr=err))
        lib = []
        for name, target, options in (
            ("mixed.ttf", {"aaaa": 0.3, "bbbb": 0.2, "cccc": 0.4}, {}),
            ("product.ttf", {"aaaa": 0.2, "bbbb": 0.6, "cccc": 0.06}, {}),
            ("product-steep.ttf", {"cccc": 1}, {}),
            ("jump05.ttf", {"aaaa": 0, "bbbb": 0.5, "cccc": 0.25}, {}),
            ("Amstelvar-avar2.subset.ttf", None, {}),
        ):
            font = TTFont(name)
            if target is None:
                target = avar_map.map(
                    font, {"wght": 650, "wdth": 85, "opsz": 24}, outputNormalized=True
                )
            location, error = avar_reverse.reverse(
                font, target, inputNormalized=True, outputNormalized=True, **options
            )
            lib.append(dict(font=name, target=target, location=location, error=error))
    finally:
        os.chdir(cwd)
    with open(OUT / "cases.json", "w", encoding="utf-8", newline="\n") as f:
        json.dump(dict(cli=cli, reverse=lib), f, indent=1)
        f.write("\n")


if __name__ == "__main__":
    main()
