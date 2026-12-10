# VALORANT `.vrf` format notes

Status: initial structural inspection of `match.vrf` plus comparison with the public reverse-engineered parsers. This is a working description, not an official Riot specification.

## Main finding

This sample is an **Unreal Engine replay container**, not a conventional rendered video container. It stores match metadata, replay-data chunks, checkpoints, and labelled event chunks. The large match payload is Oodle-compressed replication/replay data; a Valorant client/parser interprets that state and can render it. I found no MP4/AVI/Ogg/Matroska signatures in the file. That does not prove that no other opaque media payload could exist, but the observed layout and parser implementations point to a simulation/replay stream, not ordinary encoded video frames.

## Sample facts

| Property | `match.vrf` |
|---|---:|
| File size | 46,546,583 bytes (about 44.39 MiB) |
| File magic | `0x43F4EFDD` (`DD EF F4 43` on disk) |
| File version | 7 |
| Replay duration | 1,848,135 ms (30:48.135) |
| Compressed / encrypted | yes / no |
| Branch | `++Ares-Core+release-13.11` |
| Replay version | 5.3.2 |
| Map | `/Game/Maps/Plummet/Plummet` |
| Outer chunks | 222 total |
| Content observed in header | two game-specific JSON strings, including `playerLoadouts` |

The friendly name and player subject IDs are intentionally not reproduced here. Treat replay metadata/exports as potentially identifying.

## Outer container

All integer fields are little-endian. Unreal `FString` values are signed-length-prefixed strings: a positive length is a narrow string; a negative length indicates UTF-16 data. String lengths include the terminator.

### 1. ReplayInfo prefix

The file begins with a replay-info record. Its layout, as described by the parsers, is:

| Field | Type | Notes |
|---|---|---|
| File magic | `u32` | `0x43F4EFDD` |
| File version | `u32` | 7 in this sample |
| Custom version count | `i32` | followed by 20-byte GUID/version entries |
| Length in ms | `i32` | duration |
| Network version | `u32` | This info-section value is distinct from the header's network version |
| Changelist | `u32` | Info-section value; distinct from the replay header's changelist |
| Friendly name | `FString` | User/match-associated string; redact before sharing parser output |
| Is-live | `u32` | Boolean-like value |
| Timestamp | `i64` | Unreal `FDateTime` ticks |
| Compressed | `u32` | True for this sample |
| Encrypted | `u32` | False for this sample |
| Encryption key | `i32` length + bytes | Empty in this sample |

The ReplayInfo prefix ends at byte **586** (`0x24A`). The first outer chunk begins there. The field called `Network version` in this prefix should not be confused with the `NetworkVersion = 19` inside the replay header.

### 2. Chunk framing

Every outer chunk starts with an 8-byte header:

```text
u32 chunk_type
 i32 payload_size
byte payload[payload_size]
```

Known chunk types and counts in this sample:

| Type | Name | Count | Sum of chunk payload sizes |
|---:|---|---:|---:|
| 0 | Header | 1 | 247,266 bytes |
| 1 | ReplayData | 21 | 40,942,500 bytes |
| 2 | Checkpoint | 20 | 5,325,246 bytes |
| 3 | Event | 180 | 29,209 bytes |

The counts and payload sizes sum to the complete file when adding the 586-byte prefix and 8 bytes per chunk.

### 3. Header chunk

The Header chunk begins at file offset **586**; its payload begins at **594**. It contains Unreal/Valorant replay protocol fields, a session GUID, replay version, branch string, map/level names, flags, game-specific data, and recording parameters. For this sample it declares:

- branch `++Ares-Core+release-13.11`
- replay version `5.3.2`
- engine network protocol `32`, game network protocol `0`
- Unreal versions `522 / 1009`
- map `/Game/Maps/Plummet/Plummet`
- two game-specific JSON strings: one `serializedVersion`, one with `playerLoadouts`

The header payload is 247,266 bytes, mostly occupied by the player-loadout JSON. The inspected parser consumes 247,232 bytes according to the known header fields; the remaining 34 bytes should be preserved/investigated as trailing header data, not silently discarded.

### 4. ReplayData chunks — primary time-varying payload

Each type-1 chunk has a 16-byte prologue followed by a compressed archive:

```text
u32 Time1_ms
u32 Time2_ms
i32 SizeInBytes          # compressed archive size
 i32 MemorySizeInBytes   # expected decompressed size
byte archive[SizeInBytes]
```

Because ReplayInfo says `Compressed = true`, the archive begins with an 8-byte Oodle wrapper:

```text
u32 decompressed_size
u32 compressed_size
byte Oodle-compressed data[compressed_size]
```

The two uncompressed-size declarations agree in all 21 sample chunks. Their time ranges are contiguous from 0 to 1,848,135 ms. The sum of declared ReplayData decompressed sizes is **121,554,940 bytes** (about 116 MiB); the corresponding compressed archives total about 40.94 MB. This is the most likely location of the actual match state/packet payload—not a stream of ordinary video frames.

The payload is not immediately readable after Oodle decompression. The Valorant replay branch has a separate versioned payload transform, followed by Unreal replay packet/bunch/replication decoding. `release-13.11` therefore matters: transforms are branch-specific.

### 5. Checkpoint chunks

Each type-2 chunk begins with three `FString` values (`id`, `group`, `metadata`), then two `u32` timestamps, an `i32` archive size, and an Oodle archive. A checkpoint is a full-state snapshot useful for seeking/reconstructing actor state; it is distinct from the time-ordered ReplayData stream.

There are 20 checkpoints in this sample, at times from 54 ms through 1,789,954 ms. Their compressed archives total 5,324,245 bytes (the remaining 1,001 bytes of the checkpoint chunk payloads are string/timestamp/size framing). The archive's own header supplies its decompressed length.

### 6. Event chunks

Each type-3 chunk contains three `FString` values (`id`, `group`, `metadata`), `Time1`, `Time2`, an `i32` payload size, then the event payload. The sample's observed group counts:

| Group | Count |
|---|---:|
| `roundStarted` | 20 |
| `characterDeath` | 128 |
| `spikePlanted` | 12 |
| `characterUltimateUsed` | 18 |
| `spikeExploded` | 1 |
| `switchTeams` | 1 |

For the groups with measured layouts, the inner event payload is a tag, a group-specific number of `u32` words, an `FString` enum name, and a float timestamp. Treat field meanings as source- and evidence-dependent; do not infer more than the parser has validated.

## Payload path for a coach tool

A practical decoding pipeline is:

1. Parse ReplayInfo and outer chunks.
2. Parse Header metadata and select the exact branch/build implementation.
3. Decompress Oodle ReplayData and checkpoint archives.
4. Apply the versioned Valorant replay payload transform.
5. Decode Unreal DemoFrame/network packets, bunches, NetGUID exports, and replicated fields/RPCs.
6. Resolve player/actor identity and produce time-aligned coach observations (movement, combat, ability, economy, and round state), retaining unknown/raw fields and confidence/provenance.

The high-value limitation is semantic: successfully parsing the container does **not** mean every gameplay field is understood. For coaching, keep raw evidence and mark uncertain joins/interpretations rather than turning guesses into advice.

## GitHub references reviewed

These projects are reverse-engineered sources, not Riot specifications. Recheck their current support tables when using them.

- **Rust — `yakisoba0728/vrfkit`**, revision [`868dcda`](https://github.com/yakisoba0728/vrfkit/commit/868dcda75f0fe0213edfff2d356d4a22e99ad98e): [repository](https://github.com/yakisoba0728/vrfkit), [ReplayInfo parser](https://github.com/yakisoba0728/vrfkit/blob/868dcda75f0fe0213edfff2d356d4a22e99ad98e/crates/vrf-container/src/info.rs), [chunk framing](https://github.com/yakisoba0728/vrfkit/blob/868dcda75f0fe0213edfff2d356d4a22e99ad98e/crates/vrf-container/src/chunk.rs), [header parser](https://github.com/yakisoba0728/vrfkit/blob/868dcda75f0fe0213edfff2d356d4a22e99ad98e/crates/vrf-container/src/header.rs), [Oodle/decompression framing](https://github.com/yakisoba0728/vrfkit/blob/868dcda75f0fe0213edfff2d356d4a22e99ad98e/crates/vrf-container/src/oodle.rs), [data coverage notes](https://github.com/yakisoba0728/vrfkit/blob/868dcda75f0fe0213edfff2d356d4a22e99ad98e/docs/DATA.md). Its README's published verified-build table reaches 13.10, so do not assume this Rust revision handles this sample's 13.11 transform.
- **C# — `michel-giehl/ValorantReplayParser`**, revision [`3e46cfa`](https://github.com/michel-giehl/ValorantReplayParser/commit/3e46cfa12c4bb811c1517c462293e08c3e07c186): [repository](https://github.com/michel-giehl/ValorantReplayParser), [README/build support](https://github.com/michel-giehl/ValorantReplayParser/blob/3e46cfa12c4bb811c1517c462293e08c3e07c186/README.md), [13.11 transform](https://github.com/michel-giehl/ValorantReplayParser/blob/3e46cfa12c4bb811c1517c462293e08c3e07c186/src/Replay.Encoding/PayloadEncryption/VersionedTransforms/ValorantSeededTransform13_11.cs), [Oodle decompressor](https://github.com/michel-giehl/ValorantReplayParser/blob/3e46cfa12c4bb811c1517c462293e08c3e07c186/src/Replay.Encoding/Compression/OozSharpOodleDecompressor.cs). Its README lists the `release-13.11` branch as supported, while warning that branch compatibility is not full gameplay-semantic coverage.

## What was and was not decoded here

The Rust parser now runs Oodle decompression and the 13.11 transform, then walks the inner ReplayData content blocks. On this sample, `validate` passed **572,811 / 572,811** scored blocks with zero malformed framing, transform failures, or field-stream failures. A checkpoint-enabled export also completed with zero checkpoint framing/transform failures. The parser read 235,818 ReplayData frames, 501,431 packets/bunches, 398,654 main fields, 321,934 main RPCs, 1,910,479 movement rows, all 180 native event payloads, and 20 checkpoint snapshots. It preserved 5,332 unresolved RPC payloads as raw; this is expected evidence that some semantics are still unknown, not a fully decoded replay.

The output is under the git-ignored `out/match/` directory. It contains 13 Parquet tables and `manifest.json`; no standalone raw decompressed archive files were written. This is a first successful parse of one 13.11 replay, not broad validation of all 13.11 files or a complete coaching analysis. The transform was ported from the C# reference at commit `3e46cfa` and passed its five recovered known-plaintext vectors.
