//! Print a time-coded, all-player round timeline from a `.vrf` replay.
//!
//! This is an observation report, not a round-result or coaching verdict.

use std::error::Error;

use vrfkit::gameplay::{GameplayError, GameplayKind, RoundPhase, native_event, round_phase_event};
use vrfkit::{ReplayEvent, ReplayReader};

#[derive(Debug, Clone, Copy)]
enum Phase {
    Reset,
    RoundStart,
    BuyPhaseEnd,
    PostRound,
    SideSwitch,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Phase(Phase),
    RoundStarted(u32),
    Death,
    SpikePlanted,
    SpikeDefused,
    SpikeExploded,
    UltimateUsed,
    TeamSwitch,
}

#[derive(Debug, Clone, Copy)]
struct Observation {
    time_ms: u32,
    kind: Kind,
}

#[derive(Default)]
struct Round {
    ordinal: usize,
    round_number: Option<u32>,
    reset_ms: Option<u32>,
    start_ms: Option<u32>,
    buy_end_ms: Option<u32>,
    post_round_ms: Option<u32>,
    side_switch_ms: Option<u32>,
    deaths: Vec<u32>,
    plants: Vec<u32>,
    defuses: Vec<u32>,
    explosions: Vec<u32>,
    ultimates: Vec<u32>,
    team_switch_events: Vec<u32>,
}

fn phase(phase: RoundPhase) -> Option<Phase> {
    match phase {
        RoundPhase::Reset => Some(Phase::Reset),
        RoundPhase::RoundStart => Some(Phase::RoundStart),
        RoundPhase::BuyPhaseEnd => Some(Phase::BuyPhaseEnd),
        RoundPhase::UnnamedPostRound => Some(Phase::PostRound),
        RoundPhase::SideSwitch => Some(Phase::SideSwitch),
        RoundPhase::Unknown(_) => None,
        _ => None,
    }
}

fn phase_rank(kind: Kind) -> u8 {
    match kind {
        // A side switch and post-round marker belong to the round just ended,
        // even if the next reset shares their millisecond timestamp.
        Kind::Phase(Phase::SideSwitch | Phase::PostRound) => 0,
        Kind::Phase(Phase::Reset) => 1,
        Kind::Phase(Phase::RoundStart | Phase::BuyPhaseEnd) | Kind::RoundStarted(_) => 2,
        _ => 3,
    }
}

fn fmt_time(time: Option<u32>) -> String {
    time.map_or_else(
        || "—".to_owned(),
        |ms| {
            format!(
                "{:02}:{:02}.{:03}",
                ms / 60_000,
                (ms / 1_000) % 60,
                ms % 1_000
            )
        },
    )
}

fn fmt_times(times: &[u32]) -> String {
    if times.is_empty() {
        return "none".to_owned();
    }
    times
        .iter()
        .map(|&time| fmt_time(Some(time)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn add(round: &mut Round, observation: Observation) {
    match observation.kind {
        Kind::Phase(Phase::Reset) => round.reset_ms = Some(observation.time_ms),
        Kind::Phase(Phase::RoundStart) => round.start_ms = Some(observation.time_ms),
        Kind::Phase(Phase::BuyPhaseEnd) => round.buy_end_ms = Some(observation.time_ms),
        Kind::Phase(Phase::PostRound) => round.post_round_ms = Some(observation.time_ms),
        Kind::Phase(Phase::SideSwitch) => round.side_switch_ms = Some(observation.time_ms),
        Kind::RoundStarted(number) => round.round_number = Some(number),
        Kind::Death => round.deaths.push(observation.time_ms),
        Kind::SpikePlanted => round.plants.push(observation.time_ms),
        Kind::SpikeDefused => round.defuses.push(observation.time_ms),
        Kind::SpikeExploded => round.explosions.push(observation.time_ms),
        Kind::UltimateUsed => round.ultimates.push(observation.time_ms),
        Kind::TeamSwitch => round.team_switch_events.push(observation.time_ms),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = args.next().ok_or("usage: round_timeline <replay.vrf>")?;
    if args.next().is_some() {
        return Err("usage: round_timeline <replay.vrf>".into());
    }

    let mut observations = Vec::new();
    let summary = ReplayReader::new().read_path(input, |event| {
        match event {
            ReplayEvent::ContainerEvent(raw) => {
                let kind = match native_event(&raw)?.map(|event| event.kind) {
                    Some(GameplayKind::RoundStarted { round_number }) => {
                        Some(Kind::RoundStarted(round_number))
                    }
                    Some(GameplayKind::CharacterDeath { .. }) => Some(Kind::Death),
                    Some(GameplayKind::SpikePlanted) => Some(Kind::SpikePlanted),
                    Some(GameplayKind::SpikeDefused) => Some(Kind::SpikeDefused),
                    Some(GameplayKind::SpikeExploded) => Some(Kind::SpikeExploded),
                    _ => match raw.group.as_str() {
                        "characterUltimateUsed" => Some(Kind::UltimateUsed),
                        "switchTeams" => Some(Kind::TeamSwitch),
                        _ => None,
                    },
                };
                if let Some(kind) = kind {
                    observations.push(Observation {
                        time_ms: raw.time1,
                        kind,
                    });
                }
            }
            ReplayEvent::Records(batch) => {
                for field in batch.fields {
                    if let Some(projected) = round_phase_event(field)? {
                        if let GameplayKind::RoundPhaseObserved(value) = projected.kind {
                            if let Some(phase) = phase(value) {
                                observations.push(Observation {
                                    time_ms: projected.time_ms(),
                                    kind: Kind::Phase(phase),
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok::<(), GameplayError>(())
    })?;

    observations.sort_by_key(|observation| (observation.time_ms, phase_rank(observation.kind)));

    let reset_times: Vec<u32> = observations
        .iter()
        .filter_map(|observation| {
            matches!(observation.kind, Kind::Phase(Phase::Reset)).then_some(observation.time_ms)
        })
        .collect();
    let mut rounds: Vec<Round> = reset_times
        .iter()
        .enumerate()
        .map(|(index, &time)| Round {
            ordinal: index + 1,
            reset_ms: Some(time),
            ..Round::default()
        })
        .collect();

    // A fallback for builds/replays without a Reset observation: use the
    // server's native round-number events as boundaries, not inferred timers.
    if rounds.is_empty() {
        for observation in &observations {
            if let Kind::RoundStarted(number) = observation.kind {
                rounds.push(Round {
                    ordinal: rounds.len() + 1,
                    round_number: Some(number),
                    start_ms: Some(observation.time_ms),
                    ..Round::default()
                });
            }
        }
    }

    let mut unassigned = 0_u64;
    for observation in observations {
        if matches!(observation.kind, Kind::Phase(Phase::Reset)) {
            continue;
        }
        let boundaries = rounds.iter().map(|round| {
            round
                .reset_ms
                .or(round.start_ms)
                .expect("round boundary was initialized")
        });
        let mut index = boundaries
            .take_while(|&boundary| boundary <= observation.time_ms)
            .count();
        if index == 0 {
            unassigned += 1;
            continue;
        }
        index -= 1;
        // These markers describe the round just ending. If they share the
        // next round's reset millisecond, keep them with the previous round.
        if matches!(
            observation.kind,
            Kind::Phase(Phase::SideSwitch | Phase::PostRound)
        ) && index > 0
            && rounds[index].reset_ms == Some(observation.time_ms)
        {
            index -= 1;
        }
        add(&mut rounds[index], observation);
    }

    let totals = rounds.iter().fold((0, 0, 0, 0, 0, 0), |mut totals, round| {
        totals.0 += round.deaths.len();
        totals.1 += round.plants.len();
        totals.2 += round.defuses.len();
        totals.3 += round.explosions.len();
        totals.4 += round.ultimates.len();
        totals.5 += round.team_switch_events.len();
        totals
    });

    println!("# Round-by-round replay timeline\n");
    println!(
        "Report ordinals are one-based. Native server round numbers are shown as recorded (zero-based in this replay). Times are replay milliseconds formatted as `mm:ss.mmm`. This is a match-wide event summary; it does not assign a kill to an account or infer the round winner.\n"
    );
    println!("- Block verdict: `{:?}`", summary.block_verdict());
    println!(
        "- Rounds assembled from reset-phase observations: {}",
        rounds.len()
    );
    println!(
        "- Match totals: {} death events; {} spike plants; {} defuses; {} explosions; {} ultimate-use observations; {} team-switch observations",
        totals.0, totals.1, totals.2, totals.3, totals.4, totals.5
    );
    println!(
        "- Checkpoints skipped by this main-stream view: {}",
        summary.skipped_checkpoint_chunks
    );
    println!("- Observations before a round boundary: {unassigned}\n");

    for round in &rounds {
        let number = round
            .round_number
            .map_or_else(|| "unknown".to_owned(), |number| number.to_string());
        println!("## Round {} (server round {})", round.ordinal, number);
        println!("- Reset: {}", fmt_time(round.reset_ms));
        println!("- Round start: {}", fmt_time(round.start_ms));
        println!("- Buy phase end: {}", fmt_time(round.buy_end_ms));
        println!(
            "- Post-round marker (phase 5): {}",
            fmt_time(round.post_round_ms)
        );
        println!("- Side switch marker: {}", fmt_time(round.side_switch_ms));
        println!(
            "- Death events ({}): {}",
            round.deaths.len(),
            fmt_times(&round.deaths)
        );
        println!("- Spike plants: {}", fmt_times(&round.plants));
        println!("- Spike defuses: {}", fmt_times(&round.defuses));
        println!("- Spike explosions: {}", fmt_times(&round.explosions));
        println!(
            "- Ultimate-use event observations: {}",
            fmt_times(&round.ultimates)
        );
        println!(
            "- Team-switch event observations: {}\n",
            fmt_times(&round.team_switch_events)
        );
    }

    Ok(())
}
