"""``python -m refab_workers.photogrammetry.scale_card [--out <folder>]``: writes the scale card's PDFs."""

from __future__ import annotations

import argparse
from pathlib import Path

from . import HERE, write


def main() -> None:
    parser = argparse.ArgumentParser(description="Write the scale card's PDFs (a4 and letter).")
    parser.add_argument("--out", type=Path, default=HERE, help="the folder (default: beside the script)")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    for path in write(args.out):
        print(path)


if __name__ == "__main__":
    main()
