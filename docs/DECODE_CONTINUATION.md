# Replay decode continuation log

This is a repository-safe handoff for future local replay and VALORANT patch
analysis. It contains workflow and engineering priorities, not replay-derived
player details, identifiers, values, or per-match results.

## Privacy and safety constraints

- Keep `.vrf` files, exported Parquet, manifests, UUID-to-roster mappings, and
  replay-specific reports local. Never publish UUIDs, actor NetGUIDs, raw
  payload bytes, field values, or replay-derived identity data.
- Keep generated artifacts below ignored `out/`. Store any local identity
  mapping files there or in another Git-ignored location. Do not push
  replay-derived data or reports.
- Preserve unknown data. A structural pass, repeated field name, or matching
  count is not by itself a semantic claim.
- Do not enable a decoder or alter a build/route gate until exact-build evidence
  and regression tests support the layout.

## Current technical status

- The Rust reader and exporter provide structural parsing and raw-preserving
  export. Structural acceptance and semantic completeness are separate claims.
- The local DuckDB audit inventories typed/raw-only/untyped coverage, manifest
  counters and schema differences. It reports bounded group/field names, not
  payload values or player/actor identifier columns.
- Movement records are routed into `movement.parquet`. The audit checks its row
  count against the manifest. This aggregate check is not a one-to-one
  reconciliation with movement RPC field rows, and it does not classify other
  missing-raw identities.
- Unresolved RPC payloads, uninterpreted suffix bits, array-leaf failures,
  unknown values, and some event/field meanings still require work. Their
  counters are not interchangeable with content-loss counters.
- FastArray framing observations do not assign property names or gameplay
  meanings. A measured framing choice for one build is not a universal rule.

## Next work, in priority order

1. **Attribute semantic failures.** Add aggregate-only diagnostics for exact
   group/handle/name/function identities behind RPC suffix bits and array-leaf
   errors. Preserve the original RPC/array raw fallback.
2. **Close array coverage gaps.** Collect exact-build evidence for disabled
   nested-array routes, especially `KillData`. Require exact framing,
   full-consumption checks, independent value checks, and fixtures before
   enabling a route. Zero emitted children is not evidence that an array is
   absent.
3. **Prioritize raw-only identities.** Inventory frequent unresolved
   identities across multiple matches of the same build. Keep structural
   evidence, proposed shape, independent validation, and unresolved meaning
   separate. Avoid broad checksum/name-based promotion.
4. **Validate FastArray property schemas.** Determine item boundaries and
   property meanings only from an exact-build reference or independent
   observation. Do not select framing heuristically per row or equate repeated
   handles with semantics.
5. **Build patch-intake gates.** For each newly supplied replay, record the
   exact build, run structural validation, export main and checkpoints, compare
   schemas and aggregate failure classes against a same-build corpus, then
   decide whether evidence justifies a new transform or decoder. Unknown builds
   remain preserved/raw; a structural pass does not automatically support a
   semantic decoder.
6. **Expand independent regression coverage.** Keep local fixtures from at
   least two independent matches per build where possible. Test block framing,
   loss counters, parser fallbacks, route-specific decoding, and exact expected
   invariants. Do not infer later-patch compatibility from earlier samples.
7. **Only then build gameplay outputs.** Consume fields with validated meaning
   and explicit identity provenance. Keep uncertain events out of definitive
   coaching conclusions.

## Local workflow

From the repository root, with local tools installed:

```bash
# Identify build and validate main ReplayData framing.
cargo run -p vrfkit -- inspect vrf/new-match.vrf --redact-identifiers
cargo run -p vrfkit -- validate vrf/new-match.vrf

# Export checkpoints as a separate stream too.
cargo run -p vrfkit -- export vrf/new-match.vrf --out out/new-match --checkpoints

# Direct Rust audit (main stream), then compare with another local export.
cargo run -p vrfkit --no-default-features --example decode_coverage_audit -- vrf/new-match.vrf
.venv/bin/python tools/audit_decode_exports.py \
  --export out/new-match --export out/second-match \
  --out out/decode_inventory_local.md

# Existing raw-field inventory. Keep output local.
.venv/bin/python tools/summarize_unresolved_fields.py out \
  --output-dir out/raw_untyped_audit_local
```

Use new report paths; the DuckDB tool refuses to overwrite. Keep exports and
reports under ignored `out/`. Compare multiple matches before labeling schema
differences as patch drift. Run relevant Rust and Python tests before admitting
a decoder. Python dependencies are declared in `requirements.txt` and may be
installed in ignored `.venv/`; Rust remains authoritative for decoding.
