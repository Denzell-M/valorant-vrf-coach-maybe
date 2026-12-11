"""Local DuckDB export audit never materializes values in its report."""
from __future__ import annotations

import json
from pathlib import Path
import uuid

import pyarrow as pa
import pyarrow.parquet as pq

from support import TempDirTestCase
import audit_decode_exports as audit


FIELD_SCHEMA = pa.schema([
    pa.field("group_path", pa.string()),
    pa.field("field_name", pa.string()),
    pa.field("bit_count", pa.uint32()),
    pa.field("raw_bits", pa.binary()),
    pa.field("value_i64", pa.int64()),
    pa.field("value_f64", pa.float64()),
    pa.field("value_bool", pa.bool_()),
    pa.field("value_str", pa.string()),
])


def row(group, name, bits, raw=None, *, i64=None, f64=None, boolean=None, text=None):
    return {"group_path": group, "field_name": name, "bit_count": bits, "raw_bits": raw,
            "value_i64": i64, "value_f64": f64, "value_bool": boolean, "value_str": text}


def write_export(path: Path, *, extra_field: bool = False) -> None:
    path.mkdir()
    fake_uuid = str(uuid.uuid4())
    fake_uaid = "SYNTHETIC_SUFFIX"
    manifest = {
        "replay_build": "++Ares-Core+release-13.11",
        "friendly_name": "TEST_FRIENDLY_NAME_SENTINEL",
        "guid": fake_uuid,
        "players": [{"subject": str(uuid.uuid4()), "test_label": "TEST_ACCOUNT_ID_SENTINEL"}],
        "net_field_export_groups": [
            {"path": "/Game/TestActor", "fields": [
                {"handle": 1, "name": "Known", "compatible_checksum": 7},
                *([{"handle": 2, "name": "New", "compatible_checksum": 9}] if extra_field else []),
            ]},
            {"path": f"/Game/Test_UAID_{fake_uaid}", "fields": [
                {"handle": 3, "name": "Opaque", "compatible_checksum": None},
            ]},
        ],
        "quality": {
            "content_blocks_lost": 0,
            "unknown_chunks": 0,
            "replay_data_trailing_bytes": 0,
            "movement_rows": 2,
            "net": {"content_blocks": 4, "deleted_blocks": 0,
                    "rpc_stream_failures": 1, "unresolved_rpc_payloads_preserved": 1},
            "sink": {"rpc_suffix_bits_dropped": 3, "array_leaf_decode_errors": 1,
                     "truncated_rpcs": 0},
            "checkpoints": {"checkpoint_chunks": 1, "checkpoint_field_rows": 1,
                            "net": {}, "sink": {}},
        },
    }
    (path / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    fields = [
        row(f"/Game/Test_UAID_{fake_uaid}", "Opaque", 8,
            b"TEST_BYTES_SENTINEL_MUST_NOT_APPEAR"),
        row(audit.MOVEMENT_RPC_GROUP, audit.MOVEMENT_RPC_NAME, 24),
        row(f"/Game/Test_UAID_{fake_uaid}", "NoRaw", 8),
        row("/Game/TestActor", "ZeroIsTyped", 32, b"\0\0\0\0", i64=0),
        row("/Game/TestActor", "FalseIsTyped", 1, boolean=False),
        row("/Game/TestActor", None, 5, b"\x01"),
    ]
    pq.write_table(pa.Table.from_pylist(fields, schema=FIELD_SCHEMA), path / "fields.parquet")
    pq.write_table(pa.Table.from_pylist([row("/Game/TestActor", "CheckpointRaw", 8, b"\xaa")],
                                         schema=FIELD_SCHEMA), path / "checkpoint_fields.parquet")
    pq.write_table(pa.table({"sample": [1, 2]}), path / "movement.parquet")


class AuditDecodeExportsTests(TempDirTestCase):
    def test_duckdb_counts_nulls_without_materializing_raw_values(self):
        root = self.tmp() / "export"
        write_export(root)
        import duckdb

        connection = duckdb.connect(":memory:")
        try:
            counts = audit.summarize_table(connection, root / "fields.parquet")
            top = audit.top_raw_only(connection, root / "fields.parquet")
            missing = audit.top_missing_raw(connection, root / "fields.parquet")
            movement_count = audit.movement_rows(connection, root / "movement.parquet")
        finally:
            connection.close()
        self.assertEqual(counts, {
            "rows": 6, "unnamed_rows": 1, "raw_present_rows": 3, "typed_rows": 2,
            "raw_only_rows": 2, "missing_raw_nonempty_rows": 2,
            "missing_raw_nonempty_bits": 32, "unresolved_marker_rows": 0, "cnc_h1_rows": 0,
        })
        self.assertIn(("/Game/Test_UAID_[redacted]", "Opaque", 1, 8), top)
        self.assertIn((audit.MOVEMENT_RPC_GROUP, audit.MOVEMENT_RPC_NAME, 1, 24), missing)
        self.assertIn(("/Game/Test_UAID_[redacted]", "NoRaw", 1, 8), missing)
        self.assertNotRegex(repr(missing), audit.UUID_RE)
        self.assertEqual(movement_count, 2)
        self.assertNotIn("TEST_BYTES_SENTINEL", repr(top))

    def test_manifest_schema_comparison_counts_without_emitting_names(self):
        first = self.tmp() / "first"
        second = self.tmp() / "second"
        write_export(first)
        write_export(second, extra_field=True)
        a, b = audit.load_manifest(first), audit.load_manifest(second)
        counts = audit.compare_schemas(a, b)
        self.assertEqual(counts["common_groups"], 2)
        self.assertEqual(counts["different_common_group_tables"], 1)
        self.assertEqual(counts["added_name_checksum_identities"], 1)
        report = audit.build_report([first, second])
        manifest = audit.load_manifest(first)
        for secret in ("TEST_FRIENDLY_NAME_SENTINEL", "TEST_ACCOUNT_ID_SENTINEL",
                       "TEST_BYTES_SENTINEL_MUST_NOT_APPEAR", manifest["guid"],
                       manifest["players"][0]["subject"]):
            self.assertNotIn(secret, report)
        self.assertNotRegex(report, audit.UUID_RE)
        self.assertIn("_UAID_[redacted]", report)
        self.assertIn("rpc_suffix_bits_uninterpreted", report)
        self.assertIn("semantic-completeness percentage", report)
        self.assertIn("movement_parquet_rows` | 2", report)
        self.assertIn("movement_row_count_status` | match", report)
        self.assertIn(audit.MOVEMENT_RPC_NAME, report)
        self.assertIn("different units and are not expected to equal", report)

    def test_movement_manifest_count_mismatch_is_reported(self):
        root = self.tmp() / "export"
        write_export(root)
        manifest_path = root / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        manifest["quality"]["movement_rows"] = 3
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        report = audit.build_report([root])
        self.assertIn("movement_parquet_rows` | 2", report)
        self.assertIn("manifest_movement_rows` | 3", report)
        self.assertIn("movement_row_count_status` | MISMATCH", report)

    def test_schema_comparison_section_emits_counts_not_group_paths(self):
        first = self.tmp() / "first"
        second = self.tmp() / "second"
        write_export(first)
        write_export(second)
        report = audit.build_report([first, second])
        comparison = report.split("## Declared export-schema comparison", 1)[1]
        self.assertIn("identical_common_group_tables", comparison)
        self.assertNotIn("/Game/TestActor", comparison)

    def test_output_containment_refuses_external_report_path(self):
        first = self.tmp() / "first"
        write_export(first)
        outside = self.tmp() / "outside.md"
        with self.assertRaises(ValueError):
            audit.require_descendant(outside, audit.OUT_ROOT)
