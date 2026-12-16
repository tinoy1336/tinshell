#!/usr/bin/env python3
"""Write a premultiplied ARGB32 buffer as a PNG through Cairo."""

import argparse
import json

import cairo


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--raw", required=True)
    parser.add_argument("--meta", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    meta = json.loads(open(args.meta, "r", encoding="utf-8").read())
    width = int(meta["width"])
    height = int(meta["height"])
    stride = int(meta["stride"])
    data = bytearray(open(args.raw, "rb").read())
    if len(data) < stride * height:
        raise SystemExit("raw buffer is shorter than stride * height")
    surface = cairo.ImageSurface.create_for_data(
        data, cairo.FORMAT_ARGB32, width, height, stride
    )
    surface.write_to_png(args.out)


if __name__ == "__main__":
    main()
