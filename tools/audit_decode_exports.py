"""Compare local vrfkit exports with DuckDB; inventory gaps without decoding guesses.

Reads export manifests and the fields/checkpoint_fields Parquet tables. It never
selects raw payload values, actor NetGUIDs, or player identity columns. The
output is a bounded Markdown summary, not a semantic-completeness percentage.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sys

import duckdb

from atomic_io import atomic_write_text, refuse_input_path, require_descendant

ROOT = Path(__file__).resolve().parents[1]
OUT_ROOT = ROOT / "out"
TABLES = ("fields", "checkpoint_fields")
UNRESOLVED_MARKER = "__vrfkit_unresolved_class_net_cache_payload__"
MOVEMENT_RPC_GROUP = "/Game/Characters/_Core/BaseReplayController.BaseReplayController_C_ClassNetCache"
MOVEMENT_RPC_NAME = "ReplaysClientReceiveRemoteCharacterUpdatesSingleArrayNoAutonomous"
UUID_RE = re.compile(
    r"(?i)(?<![0-9a-f])(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{32})(?![0-9a-f])"
)


class AuditError(ValueError):
    """Input or output cannot be processed safely."""


def safe_name(value: str | None) -> str:
    """Redact dynamic Unreal instance suffixes and UUID-like name tokens."""
    if value is None:
        return "[unnamed]"
    value = value.split("_UAID_", 1)[0] + ("_UAID_[redacted]" if "_UAID_" in value else "")
    return UUID_RE.sub("[id-redacted]", value)


def load_manifest(directory: Path) -> dict:
    try:
        manifest = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise AuditError(f"cannot read an export manifest: {error}") from error
    if not isinstance(manifest.get("replay_build"), str):
        raise AuditError("manifest has no replay_build string")
    if not isinstance(manifest.get("net_field_export_groups"), list):
        raise AuditError("manifest has no declared net_field_export_groups list")
    if not isinstance(manifest.get("quality"), dict):
        raise AuditError("manifest has no quality counters")
    return manifest


def read_schema(manifest: dict) -> dict[str, frozenset[tuple[int, str, int | None]]]:
    result: dict[str, frozenset[tuple[int, str, int | None]]] = {}
    for group in manifest["net_field_export_groups"]:
        path = group.get("path")
        fields = group.get("fields")
        if not isinstance(path, str) or not isinstance(fields, list):
            raise AuditError("manifest export group has malformed path/fields")
        entries = set()
        for field in fields:
            try:
                handle = int(field["handle"])
                name = str(field["name"])
                checksum = field.get("compatible_checksum")
                checksum = None if checksum is None else int(checksum)
            except (KeyError, TypeError, ValueError) as error:
                raise AuditError("manifest export field is malformed") from error
            entries.add((handle, name, checksum))
        result[path] = frozenset(entries)
    return result


def compare_schemas(first: dict, second: dict) -> dict[str, int]:
    a, b = read_schema(first), read_schema(second)
    common = set(a) & set(b)
    added_identities: set[tuple[str, str, int | None]] = set()
    removed_identities: set[tuple[str, str, int | None]] = set()
    for group in common:
        old = {(name, checksum) for _, name, checksum in a[group]}
        new = {(name, checksum) for _, name, checksum in b[group]}
        added_identities.update((group, name, checksum) for name, checksum in new - old)
        removed_identities.update((group, name, checksum) for name, checksum in old - new)
    return {
        "first_groups": len(a),
        "second_groups": len(b),
        "common_groups": len(common),
        "first_only_groups": len(set(a) - set(b)),
        "second_only_groups": len(set(b) - set(a)),
        "identical_common_group_tables": sum(a[group] == b[group] for group in common),
        "different_common_group_tables": sum(a[group] != b[group] for group in common),
        "added_name_checksum_identities": len(added_identities),
        "removed_name_checksum_identities": len(removed_identities),
    }


def _parquet_path(directory: Path, table: str) -> Path | None:
    path = directory / f"{table}.parquet"
    if path.exists():
        return path
    if table == "checkpoint_fields":
        return None
    raise AuditError("export is missing fields.parquet")


def summarize_table(connection: duckdb.DuckDBPyConnection, path: Path) -> dict[str, int]:
    sql = """
        SELECT
            count(*) AS rows,
            count(*) FILTER (WHERE field_name IS NULL) AS unnamed_rows,
            count(*) FILTER (WHERE raw_bits IS NOT NULL) AS raw_present_rows,
            count(*) FILTER (WHERE value_i64 IS NOT NULL OR value_f64 IS NOT NULL
                OR value_bool IS NOT NULL OR value_str IS NOT NULL) AS typed_rows,
            count(*) FILTER (WHERE raw_bits IS NOT NULL AND value_i64 IS NULL
                AND value_f64 IS NULL AND value_bool IS NULL AND value_str IS NULL) AS raw_only_rows,
            count(*) FILTER (WHERE raw_bits IS NULL AND bit_count > 0 AND value_i64 IS NULL
                AND value_f64 IS NULL AND value_bool IS NULL AND value_str IS NULL) AS missing_raw_nonempty_rows,
            coalesce(sum(bit_count) FILTER (WHERE raw_bits IS NULL AND bit_count > 0 AND value_i64 IS NULL
                AND value_f64 IS NULL AND value_bool IS NULL AND value_str IS NULL), 0) AS missing_raw_nonempty_bits,
            count(*) FILTER (WHERE field_name = ?) AS unresolved_marker_rows,
            count(*) FILTER (WHERE field_name = '_cnc_h1') AS cnc_h1_rows
        FROM read_parquet(?)
    """
    row = connection.execute(sql, [UNRESOLVED_MARKER, str(path)]).fetchone()
    names = ("rows", "unnamed_rows", "raw_present_rows", "typed_rows", "raw_only_rows",
             "missing_raw_nonempty_rows", "missing_raw_nonempty_bits",
             "unresolved_marker_rows", "cnc_h1_rows")
    return {name: int(value or 0) for name, value in zip(names, row, strict=True)}


def top_raw_only(connection: duckdb.DuckDBPyConnection, path: Path, limit: int = 12) -> list[tuple[str, str, int, int]]:
    sql = """
        SELECT group_path, field_name, count(*) AS row_count,
               coalesce(sum(bit_count), 0) AS declared_bits
        FROM read_parquet(?)
        WHERE raw_bits IS NOT NULL AND value_i64 IS NULL AND value_f64 IS NULL
          AND value_bool IS NULL AND value_str IS NULL
        GROUP BY group_path, field_name
        ORDER BY row_count DESC, group_path, field_name
        LIMIT ?
    """
    rows = connection.execute(sql, [str(path), limit]).fetchall()
    return [(safe_name(group), safe_name(name), int(count), int(bits))
            for group, name, count, bits in rows]


def top_missing_raw(connection: duckdb.DuckDBPyConnection, path: Path, limit: int = 12) -> list[tuple[str, str, int, int]]:
    sql = """
        SELECT group_path, field_name, count(*) AS row_count,
               coalesce(sum(bit_count), 0) AS declared_bits
        FROM read_parquet(?)
        WHERE raw_bits IS NULL AND bit_count > 0 AND value_i64 IS NULL
          AND value_f64 IS NULL AND value_bool IS NULL AND value_str IS NULL
        GROUP BY group_path, field_name
        ORDER BY declared_bits DESC, row_count DESC, group_path, field_name
        LIMIT ?
    """
    rows = connection.execute(sql, [str(path), limit]).fetchall()
    return [(safe_name(group), safe_name(name), int(count), int(bits))
            for group, name, count, bits in rows]


def movement_rows(connection: duckdb.DuckDBPyConnection, path: Path) -> int | None:
    if not path.is_file():
        return None
    return int(connection.execute("SELECT count(*) FROM read_parquet(?)", [str(path)]).fetchone()[0])


def known_movement_rpc_missing(connection: duckdb.DuckDBPyConnection, path: Path) -> tuple[int, int]:
    sql = """
        SELECT count(*), coalesce(sum(bit_count), 0)
        FROM read_parquet(?)
        WHERE group_path = ? AND field_name = ? AND raw_bits IS NULL
          AND bit_count > 0 AND value_i64 IS NULL AND value_f64 IS NULL
          AND value_bool IS NULL AND value_str IS NULL
    """
    rows, bits = connection.execute(sql, [str(path), MOVEMENT_RPC_GROUP, MOVEMENT_RPC_NAME]).fetchone()
    return int(rows or 0), int(bits or 0)


def manifest_counters(manifest: dict, table: str) -> dict[str, int]:
    quality = manifest["quality"]
    net = quality.get("net", {})
    sink = quality.get("sink", {})
    if table == "checkpoint_fields":
        checkpoints = quality.get("checkpoints", {})
        net = checkpoints.get("net", {})
        sink = checkpoints.get("sink", {})
        return {
            "checkpoint_chunks": int(checkpoints.get("checkpoint_chunks", 0)),
            "checkpoint_field_rows": int(checkpoints.get("checkpoint_field_rows", 0)),
            "rpc_suffix_bits_uninterpreted": int(sink.get("rpc_suffix_bits_dropped", 0)),
            "array_leaf_decode_errors": int(sink.get("array_leaf_decode_errors", 0)),
            "preserved_unresolved_rpc_payloads": int(net.get("unresolved_rpc_payloads_preserved", 0)),
        }
    return {
        "content_blocks": int(net.get("content_blocks", 0)),
        "deleted_blocks": int(net.get("deleted_blocks", 0)),
        "lost_content_blocks": int(quality.get("content_blocks_lost", 0)),
        "rpc_stream_failures": int(net.get("rpc_stream_failures", 0)),
        "preserved_unresolved_rpc_payloads": int(net.get("unresolved_rpc_payloads_preserved", 0)),
        "rpc_suffix_bits_uninterpreted": int(sink.get("rpc_suffix_bits_dropped", 0)),
        "array_leaf_decode_errors": int(sink.get("array_leaf_decode_errors", 0)),
        "truncated_rpcs": int(sink.get("truncated_rpcs", 0)),
        "unknown_chunks": int(quality.get("unknown_chunks", 0)),
        "replay_data_trailing_bytes": int(quality.get("replay_data_trailing_bytes", 0)),
    }


def _format_table(label: str, table: str, counts: dict[str, int], counters: dict[str, int], top: list[tuple[str, str, int, int]]) -> list[str]:
    lines = [f"### {label} — `{table}`", "", "| Metric | Count |", "|---|---:|"]
    for key, value in (*counts.items(), *counters.items()):
        lines.append(f"| `{key}` | {value:,} |")
    lines += ["", "Top raw-only identities (preserved bits, no typed value):", "",
              "| Group | Field | Rows | Declared bits |", "|---|---|---:|---:|"]
    if not top:
        lines.append("| — | — | 0 | 0 |")
    else:
        for group, name, rows, bits in top:
            lines.append(f"| `{group}` | `{name}` | {rows:,} | {bits:,} |")
    lines.append("")
    return lines


def build_report(exports: list[Path]) -> str:
    if len(exports) < 1:
        raise AuditError("provide at least one export directory")
    manifests = [load_manifest(path) for path in exports]
    builds = {manifest["replay_build"] for manifest in manifests}
    connection = duckdb.connect(":memory:")
    try:
        lines = [
            "# Local VRF export decode inventory", "",
            "This report contains aggregate counters and bounded group/field names only. It does not include player/account UUIDs, actor NetGUIDs, raw payload bytes, or field values.", "",
            "Structural acceptance and semantic coverage are separate. Raw-only means preserved bits without a typed value; it is not a content-loss or semantic-completeness percentage.", "",
            f"- Exports audited: {len(exports)} (labels are generated as `export1`, `export2`, …)",
            f"- Replay builds: {', '.join(f'`{safe_name(build)}`' for build in sorted(builds))}", "",
        ]
        for index, (directory, manifest) in enumerate(zip(exports, manifests, strict=True), start=1):
            label = f"export{index}"
            for table in TABLES:
                parquet_path = _parquet_path(directory, table)
                if parquet_path is None:
                    lines += [f"### {label} — `{table}`", "", "Checkpoint table not present; not counted.", ""]
                    continue
                counts = summarize_table(connection, parquet_path)
                counters = manifest_counters(manifest, table)
                top = top_raw_only(connection, parquet_path)
                lines.extend(_format_table(label, table, counts, counters, top))
                missing = top_missing_raw(connection, parquet_path)
                lines += ["Top untyped nonempty rows without `raw_bits` (identities only; no values):", "",
                          "| Group | Field | Rows | Declared bits |", "|---|---|---:|---:|"]
                if not missing:
                    lines.append("| — | — | 0 | 0 |")
                else:
                    for group, name, rows, bits in missing:
                        lines.append(f"| `{group}` | `{name}` | {rows:,} | {bits:,} |")
                lines.append("")
            movement_path = directory / "movement.parquet"
            observed_movement = movement_rows(connection, movement_path)
            declared_movement = int(manifest["quality"].get("movement_rows", 0))
            lines += [f"### {label} — movement routing check", "", "| Metric | Count |", "|---|---:|"]
            lines.append(f"| `movement_parquet_rows` | {'not present' if observed_movement is None else f'{observed_movement:,}'} |")
            lines.append(f"| `manifest_movement_rows` | {declared_movement:,} |")
            if observed_movement is None:
                movement_status = "not checked (movement.parquet absent)"
            else:
                movement_status = "match" if observed_movement == declared_movement else "MISMATCH"
            lines += [f"| `movement_row_count_status` | {movement_status} |", ""]
            main_fields = _parquet_path(directory, "fields")
            if main_fields is not None:
                routed_rows, routed_bits = known_movement_rpc_missing(connection, main_fields)
                lines += ["Known structured movement route with null raw field bytes:", "",
                          f"- Identity: `{safe_name(MOVEMENT_RPC_GROUP)}` / `{safe_name(MOVEMENT_RPC_NAME)}`",
                          f"- Untyped nonempty field rows for that identity: {routed_rows:,} ({routed_bits:,} declared bits)",
                          "- The parser routes successful payloads to `movement.parquet`; these counts have different units and are not expected to equal movement sample rows.",
                          "- This classification applies only to this verified identity; other missing-raw identities remain unresolved.", ""]
        if len(manifests) >= 2:
            comparison = compare_schemas(manifests[0], manifests[1])
            lines += ["## Declared export-schema comparison", "",
                      "This compares the first two manifests. Match contents can expose different groups; it is not proof of patch-level schema drift.", "",
                      "| Metric | Count |", "|---|---:|"]
            lines += [f"| `{key}` | {value:,} |" for key, value in comparison.items()]
            lines.append("")
        lines += ["## Limits", "",
                  "- No decoder is enabled by this report. Unknown values stay raw.",
                  "- The manifest's suffix-bit counter measures uninterpreted bits, not necessarily lost input; the parser's raw RPC fallback remains separate.",
                  "- Array-leaf errors need group/handle attribution before any layout is enabled.",
                  "- The inventory is export-specific. Compare multiple matches per build before treating a missing group as a patch change.", ""]
        return "\n".join(lines)
    finally:
        connection.close()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--export", action="append", type=Path, required=True,
                        help="local export directory; repeat to compare exports")
    parser.add_argument("--out", type=Path, required=True,
                        help="new report path under repository out/ (ignored by git)")
    args = parser.parse_args(argv)
    try:
        exports = [path.resolve() for path in args.export]
        out = require_descendant(args.out, OUT_ROOT)
        if out.exists():
            raise AuditError("refusing to overwrite existing report")
        sources = [directory / name for directory in exports
                   for name in ("manifest.json", "fields.parquet", "checkpoint_fields.parquet")]
        refuse_input_path(out, sources)
        report = build_report(exports)
        atomic_write_text(out, report)
    except (AuditError, OSError, duckdb.Error, ValueError, TypeError, KeyError) as error:
        print(f"audit_decode_exports: {error}", file=sys.stderr)
        return 1
    print(f"wrote local aggregate report: {out.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
