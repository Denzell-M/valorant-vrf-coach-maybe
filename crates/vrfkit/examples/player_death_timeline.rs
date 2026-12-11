//! Attribute native death events to a locally selected player's known pawn GUIDs.
//!
//! The GUID list is derived locally from the manifest and must not be shared.
//! A matched victim reference is an observed death, not a kill-credit verdict.

use std::error::Error;
use std::fs;
use vrfkit::gameplay::{GameplayError, GameplayKind, native_event, round_phase_event};
use vrfkit::{ReplayEvent, ReplayReader};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let replay = args
        .next()
        .ok_or("usage: player_death_timeline <replay.vrf> <private-body-guid-list.txt>")?;
    let body_list = args
        .next()
        .ok_or("usage: player_death_timeline <replay.vrf> <private-body-guid-list.txt>")?;
    if args.next().is_some() {
        return Err(
            "usage: player_death_timeline <replay.vrf> <private-body-guid-list.txt>".into(),
        );
    }

    let body_guids: std::collections::BTreeSet<u32> = fs::read_to_string(body_list)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    if body_guids.is_empty() || body_guids.contains(&0) {
        return Err("private body GUID list must contain non-zero GUIDs".into());
    }

    let mut resets = Vec::<u32>::new();
    let mut starts = Vec::<(u32, u32)>::new();
    let mut deaths = Vec::<(u32, u32)>::new();
    let summary = ReplayReader::new().read_path(replay, |event| {
        match event {
            ReplayEvent::ContainerEvent(raw) => {
                if let Some(projected) = native_event(&raw)? {
                    match projected.kind {
                        GameplayKind::RoundStarted { round_number } => {
                            starts.push((projected.time_ms(), round_number));
                        }
                        GameplayKind::CharacterDeath { victim, .. } => {
                            deaths.push((projected.time_ms(), victim.net_guid));
                        }
                        _ => {}
                    }
                }
            }
            ReplayEvent::Records(batch) => {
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
            }
            _ => {}
        }
        Ok::<(), GameplayError>(())
    })?;

    resets.sort_unstable();
    starts.sort_unstable();
    deaths.sort_unstable();
    let mut rounds: Vec<(usize, Option<u32>, Vec<u32>)> = resets
        .iter()
        .enumerate()
        .map(|(ordinal, _)| (ordinal + 1, None, Vec::new()))
        .collect();

    for (time, number) in starts {
        if let Some(index) = resets.iter().rposition(|&reset| reset <= time) {
            rounds[index].1 = Some(number);
        }
    }
    let mut unmatched = 0_u64;
    let mut all_deaths = 0_u64;
    for (time, victim) in deaths {
        all_deaths += 1;
        if !body_guids.contains(&victim) {
            continue;
        }
        if let Some(index) = resets.iter().rposition(|&reset| reset <= time) {
            rounds[index].2.push(time);
        } else {
            unmatched += 1;
        }
    }

    println!("# Player death timeline\n");
    println!(
        "Identity was selected locally through the match manifest. This report lists validated native death events whose victim body GUID belongs to that player. It does not claim killer credit."
    );
    println!("- Block verdict: `{:?}`", summary.block_verdict());
    println!("- Rounds: {}", rounds.len());
    println!("- Native character-death events in match: {all_deaths}");
    let attributed: usize = rounds.iter().map(|round| round.2.len()).sum();
    println!("- Death events matched to this player's body: {attributed}");
    println!("- Matched deaths before the first round boundary: {unmatched}\n");

    for (ordinal, number, mut times) in rounds {
        times.sort_unstable();
        let number = number.map_or_else(|| "unknown".to_owned(), |n| n.to_string());
        println!("## Round {ordinal} (server round {number})");
        if times.is_empty() {
            println!("- Your matched death events: none\n");
        } else {
            let list = times
                .iter()
                .map(|&ms| {
                    format!(
                        "{:02}:{:02}.{:03}",
                        ms / 60_000,
                        (ms / 1_000) % 60,
                        ms % 1_000
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!("- Your matched death events ({}): {}\n", times.len(), list);
        }
    }
    Ok(())
}
