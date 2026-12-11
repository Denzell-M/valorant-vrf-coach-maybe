//! Anonymously audit final match K/D/A counters from replicated player stats.
//!
//! Writes actor NetGUIDs to a caller-selected local TSV; do not share that file.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use vrfkit::{ReplayEvent, ReplayReader};

const GROUP: &str = "/Script/ShooterGame.BasicCombatStatsComponent";
const NAMES: [&str; 3] = ["AggregateKills", "AggregateDeaths", "AggregateAssists"];

#[derive(Clone, Copy)]
struct Sample {
    time_ms: u32,
    packet_id: u32,
    value: i64,
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = args
        .next()
        .ok_or("usage: audit_match_kda <replay.vrf> <private.tsv>")?;
    let output = args
        .next()
        .ok_or("usage: audit_match_kda <replay.vrf> <private.tsv>")?;
    if args.next().is_some() {
        return Err("usage: audit_match_kda <replay.vrf> <private.tsv>".into());
    }

    let mut latest = BTreeMap::<(u32, &'static str), Sample>::new();
    let mut history = BTreeMap::<(u32, &'static str), Vec<Sample>>::new();
    let mut rows = BTreeMap::<&'static str, u64>::new();
    let mut invalid_rows = 0_u64;
    let mut bodies = BTreeMap::<u32, (u32, u32, u32)>::new();
    let mut classes = BTreeMap::<u32, String>::new();
    let summary = ReplayReader::new().read_path(input, |event| {
        if let ReplayEvent::Records(batch) = event {
            for actor in batch.actors {
                if actor.event == "open" {
                    if let Some(path) = &actor.class_path {
                        classes.insert(actor.actor_net_guid, path.clone());
                    }
                }
            }
            for field in batch.fields {
                if field.group_path.as_ref()
                    == "/Game/GameModes/Bomb/BombPlayerState.BombPlayerState_C"
                    && field.field_name.as_deref() == Some("SpawnedCharacter")
                {
                    if let Some(body) = field.value_i64.filter(|&value| value > 0) {
                        let sample = (field.time_ms, field.packet_id, body as u32);
                        if bodies
                            .get(&field.actor_net_guid)
                            .is_none_or(|old| (sample.0, sample.1) > (old.0, old.1))
                        {
                            bodies.insert(field.actor_net_guid, sample);
                        }
                    }
                    continue;
                }
                if field.group_path.as_ref() != GROUP {
                    continue;
                }
                let Some(name) = field.field_name.as_deref() else {
                    continue;
                };
                let Some(name) = NAMES.iter().copied().find(|candidate| *candidate == name) else {
                    continue;
                };
                *rows.entry(name).or_default() += 1;
                let Some(value) = field.value_i64 else {
                    invalid_rows += 1;
                    continue;
                };
                let raw_matches = i32::try_from(value).ok().is_some_and(|value| {
                    field.bit_count == 32
                        && field
                            .raw_bits
                            .as_ref()
                            .is_some_and(|raw| raw.as_slice() == value.to_le_bytes())
                });
                if !raw_matches
                    || field.value_f64.is_some()
                    || field.value_bool.is_some()
                    || field.value_str.is_some()
                {
                    invalid_rows += 1;
                    continue;
                }
                let sample = Sample {
                    time_ms: field.time_ms,
                    packet_id: field.packet_id,
                    value,
                };
                let key = (field.actor_net_guid, name);
                history.entry(key).or_default().push(sample);
                if latest.get(&key).is_none_or(|old| {
                    (sample.time_ms, sample.packet_id) > (old.time_ms, old.packet_id)
                }) {
                    latest.insert(key, sample);
                }
            }
        }
        Ok::<(), std::convert::Infallible>(())
    })?;

    let mut conflicting_coordinates = 0_u64;
    let mut regressions = 0_u64;
    for samples in history.values_mut() {
        samples.sort_by_key(|sample| (sample.time_ms, sample.packet_id));
        for pair in samples.windows(2) {
            if (pair[0].time_ms, pair[0].packet_id) == (pair[1].time_ms, pair[1].packet_id)
                && pair[0].value != pair[1].value
            {
                conflicting_coordinates += 1;
            }
            if pair[1].value < pair[0].value {
                regressions += 1;
            }
        }
    }
    if invalid_rows != 0 || conflicting_coordinates != 0 || regressions != 0 {
        return Err(format!(
            "K/D/A audit failed: invalid raw rows={invalid_rows}, conflicting coordinates={conflicting_coordinates}, counter regressions={regressions}"
        )
        .into());
    }

    let stat_pairs = latest.len();
    let mut writer = BufWriter::new(File::create(output)?);
    writeln!(
        writer,
        "actor_net_guid\tstat\ttime_ms\tpacket_id\tvalue\tbody_net_guid\tbody_class"
    )?;
    for ((actor, stat), sample) in latest {
        let body = bodies.get(&actor).map(|(_, _, guid)| *guid);
        let class = body
            .and_then(|guid| classes.get(&guid))
            .map(String::as_str)
            .unwrap_or("");
        writeln!(
            writer,
            "{actor}\t{stat}\t{}\t{}\t{}\t{}\t{class}",
            sample.time_ms,
            sample.packet_id,
            sample.value,
            body.unwrap_or(0)
        )?;
    }
    writer.flush()?;
    eprintln!(
        "build={}; block_verdict={:?}; skipped_checkpoints={}",
        summary.metadata.header.replay_version.branch,
        summary.block_verdict(),
        summary.skipped_checkpoint_chunks
    );
    for name in NAMES {
        eprintln!(
            "{name}_observations={}",
            rows.get(name).copied().unwrap_or(0)
        );
    }
    eprintln!(
        "raw_int32_matches={}; player_stat_pairs={}; conflicting_coordinates=0; counter_regressions=0",
        rows.values().sum::<u64>(),
        stat_pairs
    );
    Ok(())
}
