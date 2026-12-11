# Local Rust decode/coverage audit

The workspace includes an identifier-free aggregate audit that uses the existing Rust reader. It needs no Python packages and writes nothing to disk:

```sh
cargo run -p vrfkit --no-default-features --example decode_coverage_audit -- vrf/match.vrf
cargo run -p vrfkit --no-default-features --example decode_coverage_audit -- vrf/match2.vrf
```

The output reports the reader's ReplayData block verdict, total/deleted/lost block counts, and coarse field-overlay coverage counts (typed-value rows, raw-only rows, unnamed rows, and rows marked as unresolved ClassNetCache blocks). It separately prints the reader counter for preserved unresolved RPC payloads; those two counters are not assumed to have the same scope. It deliberately emits no per-row data, paths, UUIDs, NetGUIDs, raw bytes, or sample values. stdout is aggregate only.

Limits: the verdict is structural and limited to ReplayData content-block acceptance; it is not semantic completeness. The coverage buckets summarize the current reader's field records, not unique gameplay properties or decoded events. Checkpoints are skipped by this example; the `event_chunks` count is not proof that all event payloads were semantically decoded. Raw-only/unresolved counts identify unknown or unprojected content, not necessarily data loss. Use exact-build evidence and retain raw data locally before assigning meanings. Do not treat this audit as a complete field/event inventory.
