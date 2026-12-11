//! Audit the last validated player movement position before each matched death.
//!
//! The body GUID list is private local data derived from the replay manifest.
//! Output uses world coordinates; it does not claim an exact death coordinate.

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use vrfkit::gameplay::{
    GameplayKind, IdentityResolution, MainIdentityTimeline, native_event, round_phase_event,
};
use vrfkit::{ReplayEvent, ReplayReader};

#[derive(Clone, Copy)]
struct Move {
    time_ms: u32,
    packet_id: u32,
    x: f32,
    y: f32,
    z: f32,
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let replay = args
        .next()
        .ok_or("usage: player_death_positions <replay.vrf> <private-body-guid-list.txt>")?;
    let body_list = args
        .next()
        .ok_or("usage: player_death_positions <replay.vrf> <private-body-guid-list.txt>")?;
    if args.next().is_some() {
        return Err(
            "usage: player_death_positions <replay.vrf> <private-body-guid-list.txt>".into(),
        );
    }
    let body_guids: BTreeSet<u32> = fs::read_to_string(body_list)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    if body_guids.is_empty() || body_guids.contains(&0) {
        return Err("private body GUID list must contain non-zero GUIDs".into());
    }

    let mut identity = MainIdentityTimeline::new();
    let mut moves = Vec::<Move>::new();
    let mut resets = Vec::<u32>::new();
    let mut starts = Vec::<(u32, u32)>::new();
    let mut deaths = Vec::<u32>::new();
    let mut candidate_rows = 0_u64;
    let mut resolved_rows = 0_u64;
    let mut player_state_guid = None;
    let summary = ReplayReader::new().read_path(replay, |event| {
        match event {
            ReplayEvent::ContainerEvent(raw) => {
                if let Some(projected) = native_event(&raw)? {
                    match projected.kind {
                        GameplayKind::RoundStarted { round_number } => {
                            starts.push((projected.time_ms(), round_number));
                        }
                        GameplayKind::CharacterDeath { victim, .. }
                            if body_guids.contains(&victim.net_guid) =>
                        {
                            deaths.push(projected.time_ms());
                        }
                        _ => {}
                    }
                }
            }
            ReplayEvent::Records(batch) => {
                identity.observe_records(&batch)?;
                for field in batch.fields {
                    if let Some(projected) = round_phase_event(field)? {
                        if matches!(
                            projected.kind,
                            GameplayKind::RoundPhaseObserved(vrfkit::gameplay::RoundPhase::Reset)
                        ) {
                            resets.push(projected.time_ms());
                        }
                    }
                }
                for index in 0..batch.movement.len() {
                    let movement = &batch.movement[index];
                    if !body_guids.contains(&movement.character_net_guid) {
                        continue;
                    }
                    candidate_rows += 1;
                    if let IdentityResolution::Resolved(body) =
                        identity.movement_identity(&batch, index)?.identity
                    {
                        if player_state_guid
                            .replace(body.player_state_net_guid)
                            .is_some_and(|previous| previous != body.player_state_net_guid)
                        {
                            return Err(
                                "candidate body GUIDs resolve to multiple PlayerStates".into()
                            );
                        }
                        resolved_rows += 1;
                        moves.push(Move {
                            time_ms: movement.time_ms,
                            packet_id: movement.packet_id,
                            x: movement.pos_x,
                            y: movement.pos_y,
                            z: movement.pos_z,
                        });
                    }
                }
            }
            _ => {}
        }
        Ok::<(), Box<dyn Error>>(())
    })?;

    resets.sort_unstable();
    starts.sort_unstable();
    deaths.sort_unstable();
    moves.sort_by_key(|movement| (movement.time_ms, movement.packet_id));
    let mut rounds: Vec<(usize, Option<u32>, Vec<u32>)> = resets
        .iter()
        .enumerate()
        .map(|(index, _)| (index + 1, None, Vec::new()))
        .collect();
    for (time, number) in starts {
        if let Some(index) = resets.iter().rposition(|&reset| reset <= time) {
            rounds[index].1 = Some(number);
        }
    }
    let mut unmatched_deaths = 0_u64;
    for &time in &deaths {
        if let Some(index) = resets.iter().rposition(|&reset| reset <= time) {
            rounds[index].2.push(time);
        } else {
            unmatched_deaths += 1;
        }
    }

    println!("# Pre-death movement-position audit\n");
    println!(
        "Movement points are exact player-identity joins; each death uses the last such point at or before the event. Coordinates are raw world-space X/Y/Z, not a map minimap projection or guaranteed exact death position.\n"
    );
    println!("- Block verdict: `{:?}`", summary.block_verdict());
    println!("- Matched death events: {}", deaths.len());
    println!("- Candidate movement rows: {candidate_rows}; identity-resolved: {resolved_rows}");
    println!(
        "- Resolved player-state identity: {}",
        player_state_guid.is_some()
    );
    println!(
        "- Rounds: {}; deaths before first round boundary: {unmatched_deaths}\n",
        rounds.len()
    );

    let mut found = 0_u64;
    let mut age_buckets = [0_u64; 3];
    let mut max_age = 0_u32;
    for (ordinal, number, round_deaths) in rounds {
        println!(
            "## Round {ordinal} (server round {})",
            number.map_or_else(|| "unknown".to_owned(), |n| n.to_string())
        );
        if round_deaths.is_empty() {
            println!("- No matched death events\n");
            continue;
        }
        for time in round_deaths {
            let index = moves.partition_point(|movement| movement.time_ms <= time);
            let Some(movement) = index.checked_sub(1).and_then(|index| moves.get(index)) else {
                println!("- Death {}: no preceding movement sample", fmt_time(time));
                continue;
            };
            let age = time - movement.time_ms;
            found += 1;
            max_age = max_age.max(age);
            for (slot, limit) in age_buckets.iter_mut().zip([100, 250, 500]) {
                if age <= limit {
                    *slot += 1;
                }
            }
            println!(
                "- Death {}: prior position {} (age {} ms; world X {:.2}, Y {:.2}, Z {:.2})",
                fmt_time(time),
                fmt_time(movement.time_ms),
                age,
                movement.x,
                movement.y,
                movement.z
            );
        }
        println!();
    }
    println!("## Position-match quality\n");
    println!(
        "- Deaths with a preceding position: {found}/{}",
        deaths.len()
    );
    println!(
        "- Position age ≤100 ms: {}/{}",
        age_buckets[0],
        deaths.len()
    );
    println!(
        "- Position age ≤250 ms: {}/{}",
        age_buckets[1],
        deaths.len()
    );
    println!(
        "- Position age ≤500 ms: {}/{}",
        age_buckets[2],
        deaths.len()
    );
    println!("- Maximum position age among matches: {max_age} ms");
    Ok(())
}

fn fmt_time(time_ms: u32) -> String {
    format!(
        "{:02}:{:02}.{:03}",
        time_ms / 60_000,
        (time_ms / 1_000) % 60,
        time_ms % 1_000
    )
}
