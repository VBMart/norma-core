//! Tests that run the ElRobot calibrations in the simulator.
//!
//! Normal `cargo test` runs a few fixed trials (seconds). The Monte-Carlo run is ignored by
//! default; start it with
//! `cargo test -p st3215 --release elrobot_sim_monte_carlo -- --ignored --nocapture`.

use super::harness::*;
use super::world::{supply_profiles, World};
use crate::auto_calibrate::elrobot_model::JOINTS;

const FOLLOWER: usize = 0;
const LEADER_7V_191: usize = 1;
const LEADER_5V_191: usize = 3;
const LEADER_5V_147: usize = 4;

fn trial(seed: u64, profile: usize, start: Start, algo: Algo) -> Trial {
    Trial {
        seed,
        profile,
        start,
        algo,
        pessimistic_offset: false,
        stop_after_s: None,
    }
}

struct StdoutLog;
impl log::Log for StdoutLog {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        let from_algo = record.module_path().is_some_and(|m| m.contains("any_pose"));
        if from_algo || record.level() <= log::Level::Warn {
            println!("[{}] {}", record.level(), record.args());
        }
    }
    fn flush(&self) {}
}

/// `SIM_LOG=1` prints the log of the any-pose algorithm, `SIM_DEBUG=1` also its debug lines.
fn init_log() {
    if std::env::var("SIM_LOG").is_ok_and(|v| !v.is_empty()) {
        static LOGGER: StdoutLog = StdoutLog;
        if log::set_logger(&LOGGER).is_ok() {
            let debug = std::env::var("SIM_DEBUG").is_ok();
            log::set_max_level(if debug { log::LevelFilter::Debug } else { log::LevelFilter::Info });
        }
    }
}

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn assert_pass(t: Trial) -> Outcome {
    let o = run_trial(&t);
    assert!(o.pass, "{:?} failed: {:?}", t, o.reasons);
    assert!(o.max_error_ticks <= ARC_TOLERANCE_TICKS);
    o
}

// ───────────── simulator sanity ─────────────

#[test]
fn sim_arm_without_torque_falls_and_is_reported() {
    // Zero pose (forearm horizontal), all torque off: the forearm must drop.
    let mut world = World::new(supply_profiles()[FOLLOWER].clone(), 1);
    world.advance(2.0);
    assert!(world.metrics.fell.is_some(), "a free arm must fall");
    let moved = world.q[1].abs() + world.q[2].abs() + world.q[3].abs();
    assert!(moved > 0.5, "the pitch joints should have dropped, q = {:?}", world.q);
    assert!(world.clearance() > -0.004, "the table must stop the arm");
}

#[test]
fn sim_held_arm_stays_and_shows_gravity_in_the_load() {
    let mut world = World::new(supply_profiles()[FOLLOWER].clone(), 2);
    for i in 0..JOINTS {
        world.hold_here(i);
    }
    world.advance(2.0);
    assert!(world.metrics.fell.is_none());
    assert!(world.q[3].abs() < 0.05, "forearm sagged to {}", world.q[3]);
    // Holding the horizontal forearm needs torque on motor 4, none on the base.
    assert!(world.servos[3].duty.abs() > 0.05);
    assert!(world.servos[0].duty.abs() < 0.02);
}

#[test]
fn sim_offset_register_shifts_the_displayed_position() {
    let mut world = World::new(supply_profiles()[FOLLOWER].clone(), 3);
    let raw = world.raw(0);
    world.poke16(0, crate::protocol::EepromRegister::Offset.address(), (-100i16) as u16);
    let shift = (world.displayed(0) - raw - 100.0).rem_euclid(4096.0);
    assert!(shift < 1e-6 || shift > 4096.0 - 1e-6);
}

// ───────────── fixed trials (CI) ─────────────

#[test]
fn elrobot_sim_any_pose_follower_from_held_pose() {
    assert_pass(trial(80_000, FOLLOWER, Start::RandomHeld, Algo::AnyPose));
}

#[test]
fn elrobot_sim_any_pose_follower_from_resting_pose() {
    assert_pass(trial(80_005, FOLLOWER, Start::RandomResting, Algo::AnyPose));
}

#[test]
fn elrobot_sim_any_pose_follower_from_folded_rest_pose() {
    assert_pass(trial(70_000, FOLLOWER, Start::RestPose, Algo::AnyPose));
}

#[test]
fn elrobot_sim_any_pose_leader_7v() {
    assert_pass(trial(80_001, LEADER_7V_191, Start::RandomHeld, Algo::AnyPose));
}

#[test]
fn elrobot_sim_any_pose_5v_leaders_stop_before_moving() {
    // Leaders are calibrated at 7 V. At 5 V (either gear) the run must end at once, before
    // anything moves, with the clear "calibrate at 7 V" message, and nothing may fall.
    for profile in [LEADER_5V_191, LEADER_5V_147] {
        for (seed, start) in [(80_004, Start::RandomHeld), (80_009, Start::RandomResting)] {
            let o = run_trial(&trial(seed, profile, start, Algo::AnyPose));
            assert!(o.early_stop, "profile {}: {:?}", profile, o.reasons);
            assert!(!o.fell);
            assert!(o.time_s < 10.0, "profile {}: stopped after {} s", profile, o.time_s);
        }
    }
}

#[test]
fn elrobot_sim_any_pose_stop_restores_protection_settings() {
    // A 7 V leader whose servos carry the frozen 25 % overload setting: the run raises it to
    // 100 %. Pressing Stop mid-run must put it back on every motor.
    let overload = crate::protocol::EepromRegister::OverloadTorque.address() as usize;
    let seed = (80_100..80_200)
        .find(|&s| {
            let w = build_world(&trial(s, LEADER_7V_191, Start::RandomResting, Algo::AnyPose));
            w.servos.iter().all(|s| s.reg[overload] < 100)
        })
        .expect("a start with frozen servos");
    let mut t = trial(seed, LEADER_7V_191, Start::RandomResting, Algo::AnyPose);
    t.stop_after_s = Some(40);
    let o = run_trial(&t);
    assert!(o.reasons.iter().any(|r| r.contains("stopped")), "{:?}", o.reasons);
    assert!(o.raised_after_fail.is_empty(), "left raised on {:?}", o.raised_after_fail);
}

#[test]
fn elrobot_sim_old_script_runs_in_the_simulator() {
    // The old fixed script from its own folded pose: it must run to the end and send arcs.
    // (How good its result is, is reported by the Monte-Carlo run, not asserted here.)
    let o = run_trial(&trial(50_000, FOLLOWER, Start::RestPose, Algo::Old));
    assert!(o.time_s > 60.0);
    let broken = |r: &String| r.starts_with("error") || r == "timeout" || r == "no freeze command";
    assert!(!o.reasons.iter().any(broken), "{:?}", o.reasons);
}

// ───────────── debugging and Monte Carlo ─────────────

/// One trial chosen by environment variables, for debugging:
/// `SIM_SEED`, `SIM_PROFILE` (0..4), `SIM_START` (0 rest, 1 held, 2 resting), `SIM_ALGO` (0 old,
/// 1 new), `SIM_PESSIMISTIC=1`, `SIM_STOP=<seconds>` (press Stop then), plus `SIM_LOG`,
/// `SIM_VERBOSE`, `SIM_TRACE=<seconds>`.
#[test]
#[ignore]
fn elrobot_sim_single() {
    init_log();
    let start = [Start::RestPose, Start::RandomHeld, Start::RandomResting][env_num("SIM_START", 1) as usize];
    let algo = if env_num("SIM_ALGO", 1) == 0 { Algo::Old } else { Algo::AnyPose };
    let mut t = trial(env_num("SIM_SEED", 1), env_num("SIM_PROFILE", 0) as usize, start, algo);
    t.pessimistic_offset = env_num("SIM_PESSIMISTIC", 0) == 1;
    t.stop_after_s = std::env::var("SIM_STOP").ok().and_then(|v| v.parse().ok());
    let o = run_trial(&t);
    println!("{:#?}", o);
}

fn random_trials(algo: Algo, count: usize, seed0: u64) -> Vec<Trial> {
    (0..count)
        .map(|i| {
            let start = if (i / 5) % 2 == 0 { Start::RandomHeld } else { Start::RandomResting };
            trial(seed0 + i as u64, i % 5, start, algo)
        })
        .collect()
}

/// The Monte-Carlo run. Not part of the normal test run:
/// `cargo test -p st3215 --release elrobot_sim_monte_carlo -- --ignored --nocapture`
/// `SIM_TRIALS` (default 1000) and `SIM_OLD_TRIALS` (default 150) change the sizes,
/// `SIM_LIST_FAILS=1` lists every failed trial with its seed.
#[test]
#[ignore]
fn elrobot_sim_monte_carlo() {
    init_log();
    let n_new = env_num("SIM_TRIALS", 1000) as usize;
    let n_old = env_num("SIM_OLD_TRIALS", 150) as usize;

    // Old script: from its own rest pose on every supply, and from random poses.
    let mut old: Vec<Trial> =
        (0..n_old / 3).map(|i| trial(50_000 + i as u64, i % 5, Start::RestPose, Algo::Old)).collect();
    old.extend(random_trials(Algo::Old, n_old - old.len(), 60_000));
    let old_out = run_trials(&old);
    println!("{}", report("OLD fixed script (elrobot.rs)", &old, &old_out));

    let mut new: Vec<Trial> =
        (0..n_new / 10).map(|i| trial(70_000 + i as u64, i % 5, Start::RestPose, Algo::AnyPose)).collect();
    new.extend(random_trials(Algo::AnyPose, n_new - new.len(), 80_000));
    let new_out = run_trials(&new);
    println!("{}", report("NEW any-pose algorithm (elrobot_any_pose.rs)", &new, &new_out));

    // Same algorithm against the pessimistic servo model for Offset writes.
    let mut hard = random_trials(Algo::AnyPose, n_new / 10, 90_000);
    for t in &mut hard {
        t.pessimistic_offset = true;
    }
    let hard_out = run_trials(&hard);
    println!(
        "{}",
        report("NEW, servo model that keeps its set-point number across an Offset write", &hard, &hard_out)
    );

    if std::env::var("SIM_LIST_FAILS").is_ok() {
        for (t, o) in new.iter().zip(&new_out).filter(|(_, o)| !o.pass) {
            println!("FAIL seed={} profile={} start={:?}: {:?}", t.seed, t.profile, t.start, o.reasons);
        }
    }
    if std::env::var("SIM_LIST_FAILS").is_ok() {
        for (t, o) in new.iter().zip(&new_out) {
            if o.max_stop_torque > 6.0 || o.max_table_force.max(o.max_self_force) > 22.0 {
                println!(
                    "HARD seed={} profile={} start={:?}: stop {:.1} N*m, contact {:.1} N",
                    t.seed, t.profile, t.start, o.max_stop_torque, o.max_table_force.max(o.max_self_force)
                );
            }
        }
    }
    let passed = new_out.iter().filter(|o| o.pass).count();
    let wrong = new_out.iter().filter(|o| o.reasons.iter().any(|r| r.starts_with("wrong arc"))).count();
    println!(
        "NEW total: {}/{} passed, {} clean early stops, {} runs with a fall, {} runs that sent a wrong arc",
        passed,
        new.len(),
        new_out.iter().filter(|o| o.early_stop).count(),
        new_out.iter().filter(|o| o.fell).count(),
        wrong
    );
    println!(
        "NEW failed runs: {} left protection raised on a holding motor, {} on a motor without load",
        new_out.iter().filter(|o| o.raised_after_fail.len() > o.raised_without_load.len()).count(),
        new_out.iter().filter(|o| !o.raised_without_load.is_empty()).count(),
    );
    if std::env::var("SIM_LIST_FAILS").is_ok() {
        for (t, o) in new.iter().zip(&new_out).filter(|(_, o)| !o.raised_without_load.is_empty()) {
            println!("RAISED seed={} profile={} motors {:?}", t.seed, t.profile, o.raised_without_load);
        }
    }
}
