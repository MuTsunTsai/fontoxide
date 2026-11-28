"""Generates tests/data/iup/fractional_contours.txt of crates/fontoxide-varlib.

`IupTest.test_optimize_fractional_contours` optimizes random contours with
fractional coordinates and deltas; this records which deltas fontTools keeps,
so that the Rust test checks the same solutions, not only the same properties.

    uv run --project tools/reference python tools/reference/iup_fixtures.py

Each line has, separated by spaces: the tolerance, the contour index, and the
kept deltas as a string of 0 and 1.
"""

import pathlib
import random
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "upstream" / "fonttools" / "Lib"))
sys.dont_write_bytecode = True

import fontTools.varLib.iup as iup  # noqa: E402

OUT = ROOT / "crates" / "fontoxide-varlib" / "tests" / "data" / "iup" / "fractional_contours.txt"


def main():
    lines = []
    for tolerance in (0, 0.5, 1):
        # The same inputs as the test.
        randomizer = random.Random(3636)
        for index in range(200):
            count = randomizer.randrange(1, 10)
            coords = [
                (randomizer.randrange(-16, 17) / 8, randomizer.randrange(-16, 17) / 8)
                for _ in range(count)
            ]
            deltas = [
                (randomizer.randrange(-16, 17) / 8, randomizer.randrange(-16, 17) / 8)
                for _ in range(count)
            ]
            if index % 5 == 0:
                deltas = [deltas[0]] * count
            optimized = iup.iup_contour_optimize(deltas, coords, tolerance)
            kept = "".join("0" if d is None else "1" for d in optimized)
            lines.append(f"{tolerance} {index} {kept}")
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
