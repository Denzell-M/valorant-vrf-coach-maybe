#!/usr/bin/env python3
"""Minimap projection of world positions, and a check that it fits an export.

The constants are valorant-api.com's `/v1/maps` (`xMultiplier`, `yMultiplier`,
`xScalarToAdd`, `yScalarToAdd`), supplied by the user and keyed by `mapUrl`,
which is the manifest's `level_names_and_times[0].name`. The axes cross:
`pos_y` drives u and `pos_x` drives v (docs/DATA.md, "Minimap projection").
Hidden actors sit in a park slot, filtered on both x and z: a falling player
also reaches z = -50000.

The command prints the share of live movement rows inside [0,1]^2 and the u/v
range, and exits 1 for a map without constants or a share below `MIN_INSIDE`.
Only the range shows a too-small scale, which containment passes.
"""

from __future__ import annotations

import argparse
import base64
import json
import struct
import sys
from pathlib import Path

import numpy as np
from atomic_io import atomic_write_text, refuse_input_path
from wire_bits import read_parquet

#: Parked rows: x -50,879..-49,091 and z -49,920..-49,785 (21,301 rows, 4 exports).
PARK_X, PARK_Z, PARK_RADIUS = -50000.0, -49900.0, 2000.0
#: Eleven of twelve maps put 100% of live rows inside, Abyss 99.68% (falls);
#: the uncrossed axes put 0.9% (Haven) and 3.1% (Fracture).
MIN_INSIDE = 0.99


def load_constants(maps_json: Path, map_url: str) -> dict:
    """The map's four constants; KeyError for a map the file lacks or leaves at 0."""
    document = json.loads(maps_json.read_text(encoding="utf-8"))
    for entry in document["data"] if isinstance(document, dict) else document:
        if entry.get("mapUrl") == map_url and entry.get("xMultiplier") and entry.get("yMultiplier"):
            return {key: float(entry[key])
                    for key in ("xMultiplier", "yMultiplier", "xScalarToAdd", "yScalarToAdd")}
    raise KeyError(f"no minimap constants for {map_url} in {maps_json}")


def project(pos_x, pos_y, constants: dict):
    """(u, v) in minimap units: u from pos_y, v from pos_x."""
    return (pos_y * constants["xMultiplier"] + constants["xScalarToAdd"],
            pos_x * constants["yMultiplier"] + constants["yScalarToAdd"])


def parked(pos_x, pos_z):
    """True where a row sits in the park slot, judged on both x and z."""
    return (abs(pos_x - PARK_X) <= PARK_RADIUS) & (abs(pos_z - PARK_Z) <= PARK_RADIUS)


def png_dimensions(data: bytes) -> tuple[int, int]:
    """Read a PNG's dimensions from IHDR; reject other or truncated files."""
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        raise ValueError("map image must be a PNG with an IHDR header")
    width, height = struct.unpack(">II", data[16:24])
    if not width or not height:
        raise ValueError("map image has zero dimensions")
    return width, height


def render_overlay(image: bytes, u, v, max_points: int = 10000) -> str:
    """Create a local-only, identifier-free SVG; its replay-derived tracks stay sensitive."""
    if max_points < 1:
        raise ValueError("max_points must be at least 1")
    width, height = png_dimensions(image)
    valid = np.flatnonzero(np.isfinite(u) & np.isfinite(v) & (u >= 0) & (u <= 1)
                           & (v >= 0) & (v <= 1))
    if valid.size > max_points:
        valid = valid[np.linspace(0, valid.size - 1, max_points, dtype=np.int64)]
    radius = max(1.4, min(width, height) * 0.0017)
    circles = "\n".join(
        f'<circle cx="{u[i] * width:.2f}" cy="{v[i] * height:.2f}" r="{radius:.2f}"/>'
        for i in valid
    )
    data_uri = base64.b64encode(image).decode("ascii")
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
            f'viewBox="0 0 {width} {height}">\n'
            f'<rect x="0" y="0" width="{width}" height="{height}" fill="#090c12"/>\n'
            f'<image x="0" y="0" width="{width}" height="{height}" '
            f'href="data:image/png;base64,{data_uri}"/>\n'
            '<g fill="#00ff5a" fill-opacity="0.82" stroke="#07130a" stroke-width="0.7">\n'
            f'{circles}\n</g>\n</svg>\n')


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--export", type=Path, required=True, help="directory written by `vrfkit export`")
    ap.add_argument("--maps", type=Path, required=True, help="valorant-api.com /v1/maps JSON")
    ap.add_argument("--map-image", type=Path, help="local PNG minimap; enables a private SVG overlay")
    ap.add_argument("--overlay-svg", type=Path, help="local SVG output; requires --map-image")
    ap.add_argument("--max-overlay-points", type=int, default=10000,
                    help="maximum deterministic movement samples in the SVG (default: 10000)")
    args = ap.parse_args(argv)
    if (args.map_image is None) != (args.overlay_svg is None):
        ap.error("--map-image and --overlay-svg must be supplied together")
    if args.max_overlay_points < 1:
        ap.error("--max-overlay-points must be at least 1")
    try:
        manifest = json.loads((args.export / "manifest.json").read_text(encoding="utf-8"))
        map_url = manifest["level_names_and_times"][0]["name"]
        constants = load_constants(args.maps, map_url)
        table = read_parquet(args.export / "movement.parquet", columns=["pos_x", "pos_y", "pos_z"])
        image = args.map_image.read_bytes() if args.map_image else None
        if image is not None:
            png_dimensions(image)
            refuse_input_path(args.overlay_svg, [args.maps, args.map_image,
                                                 args.export / "manifest.json",
                                                 *args.export.glob("*.parquet")])
    except (OSError, ValueError, KeyError, IndexError) as exc:
        print(f"FAILED: {exc}", file=sys.stderr)
        return 1
    x, y, z = (table.column(name).to_numpy(zero_copy_only=False).astype(np.float64)
               for name in ("pos_x", "pos_y", "pos_z"))
    live = ~parked(x, z)
    u, v = project(x[live], y[live], constants)
    inside = (u >= 0) & (u <= 1) & (v >= 0) & (v <= 1)
    share = inside.mean() if inside.size else 0.0
    print(f"{map_url}: {json.dumps(constants, sort_keys=True)}")
    print(f"  movement rows: {len(x)}, parked: {int((~live).sum())}, live: {int(live.sum())}")
    print(f"  live rows inside [0,1]^2: {int(inside.sum())} ({share:.4%})")
    if inside.size:
        print(f"  u {u.min():.3f}..{u.max():.3f}, v {v.min():.3f}..{v.max():.3f}")
    if share < MIN_INSIDE:
        print(f"FAILED: {share:.4%} of live rows inside, below {MIN_INSIDE:.0%}", file=sys.stderr)
        return 1
    if image is not None:
        atomic_write_text(args.overlay_svg, render_overlay(
            image, u[inside], v[inside], args.max_overlay_points))
        print(f"  wrote local overlay: {args.overlay_svg}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
