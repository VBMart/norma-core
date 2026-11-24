//! Runs one simulated calibration ("trial") and checks the result against the
//! simulator's ground truth; plus the Monte-Carlo runner and its report table.

use super::bus::{SimBus, SIM_SERIAL};
use super::world::{supply_profiles, Rng, World};
use crate::auto_calibrate::bus::CalibrationBus;
use crate::auto_calibrate::elrobot_model::*;
use crate::auto_calibrate::{elrobot, elrobot_any_pose};
use crate::protocol::{EepromRegister, RamRegister};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::time::Duration;

/// Pass limit for each arc end: about 1 degree.
pub const ARC_TOLERANCE_TICKS: f64 = 11.0;
/// Pass limit for the largest contact force against the table or the arm itself.
pub const CONTACT_FORCE_LIMIT_N: f64 = 30.0;
/// Virtual-time budget of one run.
const RUN_TIMEOUT_S: u64 = 1200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Start {
    /// The folded pose the old script ends in (and is meant to start from), torque off.
    RestPose,
    /// Random valid pose, motors holding it.
    RandomHeld,
    /// Random valid pose, then torque off and let the arm come to rest on the table / stops.
    RandomResting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Algo {
    Old,
    AnyPose,
}

#[derive(Clone, Copy, Debug)]
pub struct Trial {
    pub seed: u64,
    pub profile: usize,
    pub start: Start,
    pub algo: Algo,
    /// Use the pessimistic firmware model for Offset writes (see `World`).
    pub pessimistic_offset: bool,
    /// Press Stop after this many (virtual) seconds of the run.
    pub stop_after_s: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub pass: bool,
    pub reasons: Vec<String>,
    /// The run ended with the clean "too weak" error and nothing fell.
    pub early_stop: bool,
    pub time_s: f64,
    pub max_error_ticks: f64,
    pub max_table_force: f64,
    pub max_self_force: f64,
    pub max_stop_torque: f64,
    pub offset_writes: u32,
    pub fell: bool,
    /// After a failed or stopped run: motors whose Overload Torque differs from the start.
    pub raised_after_fail: Vec<u8>,
    /// Of those, the motors that were not holding a load (> 18 %) when the run ended.
    pub raised_without_load: Vec<u8>,
}

fn circular_diff(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(TICKS_PER_REV);
    d.min(TICKS_PER_REV - d)
}

/// The pose the old script leaves the arm in: motor 2 at 1 %, motor 3 at 50 %, motor 4 at 95 %
/// of their ranges, gripper half open, the rest centred. It is used as the old script's
/// "intended" start pose: its fixed shifts only make sense from there.
pub fn rest_pose(model: &ArmModel) -> [f64; JOINTS] {
    let at = |j: usize, f: f64| model.joints[j].lower + f * model.joints[j].span();
    [at(0, 0.5), at(1, 0.01), at(2, 0.5), at(3, 0.95), 0.0, 0.0, 0.0, at(7, 0.5)]
}

fn random_valid_pose(model: &ArmModel, rng: &mut Rng) -> [f64; JOINTS] {
    loop {
        let mut q = [0.0; JOINTS];
        for (i, v) in q.iter_mut().enumerate() {
            let jd = &model.joints[i];
            *v = rng.range(jd.lower + 0.03, jd.upper - 0.03);
        }
        if model.clearance(&q) > 0.003 {
            return q;
        }
    }
}

pub fn build_world(trial: &Trial) -> World {
    let mut rng = Rng(trial.seed ^ 0xA5A5_5A5A_1234_5678);
    let mut profile = supply_profiles()[trial.profile].clone();
    profile.stall_torque *= rng.range(0.9, 1.1);
    let mut world = World::new(profile, trial.seed);
    world.offset_write_restarts_profile = !trial.pessimistic_offset;

    world.q = match trial.start {
        Start::RestPose => rest_pose(&world.model),
        _ => random_valid_pose(&world.model, &mut rng),
    };

    // Register contents left by an earlier life of the arm.
    let frozen = rng.uniform() < 0.6;
    for i in 0..JOINTS {
        if frozen {
            world.servos[i].apply_frozen_config();
        }
        let offset: i16 = match (rng.uniform() * 3.0) as u32 {
            0 => 0,
            1 => {
                // Previously calibrated: the offset centres the true range at 2048.
                let (min, _) = world.true_arc(i);
                let mid = (min + world.model.span_ticks(i) / 2.0).rem_euclid(TICKS_PER_REV);
                let mut o = mid as i32 - 2048;
                if o > 2047 {
                    o -= 4096;
                }
                o.clamp(-2047, 2047) as i16
            }
            _ => rng.range(-2047.0, 2047.0) as i16,
        };
        world.poke16(i, EepromRegister::Offset.address(), offset as u16);
        world.poke16(i, RamRegister::GoalSpeed.address(), 0);
    }

    if trial.start == Start::RandomHeld {
        for i in 0..JOINTS {
            world.hold_here(i);
        }
    }
    // Let the arm come to rest before the run starts: a weak arm that cannot hold the random
    // pose sinks until it can (or until it lies on the table), an arm without torque drops.
    // (At least 4 s, so an overload protection trip of a straining motor has happened.)
    world.advance(4.0);
    for _ in 0..60 {
        if world.qd.iter().all(|v| v.abs() < 0.005) {
            break;
        }
        world.advance(0.5);
    }
    world.reset_metrics();
    world.t = 0.0;
    world
}

pub fn run_trial(trial: &Trial) -> Outcome {
    let world = build_world(trial);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    rt.block_on(async {
        let (bus, rx) = SimBus::new(world);
        let driver = tokio::spawn(bus.clone().run());
        let stop = Arc::new(AtomicBool::new(false));
        let dyn_bus: Arc<dyn CalibrationBus> = bus.clone();
        let overload_reg = EepromRegister::OverloadTorque.address() as usize;
        let overload_start: Vec<u8> = bus.world.lock().servos.iter().map(|s| s.reg[overload_reg]).collect();
        if let Some(after) = trial.stop_after_s {
            let stop = stop.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(after)).await;
                stop.store(true, Ordering::Relaxed);
            });
        }
        let run = async {
            match trial.algo {
                Algo::Old => elrobot::run_elrobot_calibration(SIM_SERIAL.to_string(), dyn_bus, rx, stop).await,
                Algo::AnyPose => {
                    elrobot_any_pose::run_any_pose_calibration(SIM_SERIAL.to_string(), dyn_bus, rx, stop).await
                }
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(RUN_TIMEOUT_S), run).await;
        let time_s = bus.world.lock().t;
        let failed = !matches!(result, Ok(Ok(())));
        let (raised_after_fail, raised_without_load) = if failed {
            let w = bus.world.lock();
            let raised: Vec<u8> = (0..JOINTS)
                .filter(|&i| w.servos[i].reg[overload_reg] != overload_start[i])
                .map(|i| i as u8 + 1)
                .collect();
            let idle = raised
                .iter()
                .copied()
                .filter(|&id| {
                    let s = &w.servos[id as usize - 1];
                    s.reg[RamRegister::TorqueEnable.address() as usize] == 0 || s.duty.abs() < 0.18
                })
                .collect();
            (raised, idle)
        } else {
            (Vec::new(), Vec::new())
        };
        let verbose = std::env::var("SIM_VERBOSE").is_ok();
        if verbose {
            let w = bus.world.lock();
            println!("  pose at end (deg): {:?}  clearance {:.3}", w.q.map(|v| v.to_degrees().round()), w.clearance());
        }
        // Let the freeze command run and the arm settle without torque.
        tokio::time::sleep(Duration::from_secs(3)).await;
        bus.shutdown();
        let _ = driver.await;

        let world = bus.world.lock();
        if verbose {
            println!(
                "  largest stop torque {:.1} N*m on motor {} at t={:.1}s",
                world.metrics.max_stop_torque, world.metrics.max_stop_at.0, world.metrics.max_stop_at.1
            );
            println!(
                "  largest table force {:.1} N at t={:.1}s",
                world.metrics.max_table_force, world.metrics.max_table_at
            );
            println!("  pose after freeze (deg): {:?}", world.q.map(|v| v.to_degrees().round()));
        }
        let mut out = Outcome {
            time_s,
            max_table_force: world.metrics.max_table_force,
            max_self_force: world.metrics.max_self_force,
            max_stop_torque: world.metrics.max_stop_torque,
            offset_writes: world.servos.iter().map(|s| s.offset_writes).sum(),
            raised_after_fail,
            raised_without_load,
            ..Default::default()
        };
        match result {
            Err(_) => out.reasons.push("timeout".to_string()),
            Ok(Err(e)) => out.reasons.push(format!("error: {}", short(&e.to_string()))),
            Ok(Ok(())) => {}
        }
        if out.reasons.is_empty() {
            match &world.frozen_arcs {
                Some(arcs) if arcs.len() == JOINTS => {
                    for &(id, min, max) in arcs {
                        let (true_min, true_max) = world.true_arc(id as usize - 1);
                        let err = circular_diff(min as f64, true_min).max(circular_diff(max as f64, true_max));
                        out.max_error_ticks = out.max_error_ticks.max(err);
                        if std::env::var("SIM_VERBOSE").is_ok() {
                            println!(
                                "  m{} found {}..{}  true {:.0}..{:.0}  err {:.0}",
                                id, min, max, true_min, true_max, err
                            );
                        }
                        if err > ARC_TOLERANCE_TICKS {
                            out.reasons.push(format!("wrong arc m{}", id));
                        }
                    }
                }
                _ => out.reasons.push("no freeze command".to_string()),
            }
        }
        if let Some((id, t)) = world.metrics.fell {
            out.fell = true;
            if std::env::var("SIM_VERBOSE").is_ok() {
                println!("  fell m{} at t={:.1}s (run ended at {:.1}s)", id, t, time_s);
            }
            out.reasons.push(format!("fell m{}", id));
        }
        if out.max_table_force > CONTACT_FORCE_LIMIT_N {
            out.reasons.push("table force".to_string());
        }
        if out.max_self_force > CONTACT_FORCE_LIMIT_N {
            out.reasons.push("self force".to_string());
        }
        out.early_stop = !out.fell && out.reasons.iter().any(|r| r.contains("too weak"));
        out.pass = out.reasons.is_empty();
        out
    })
}

/// Keeps failure reasons groupable: cuts numbers and long tails.
fn short(msg: &str) -> String {
    let cleaned: String = msg
        .chars()
        .map(|c| if c.is_ascii_digit() || c == '-' || c == '.' { '#' } else { c })
        .collect();
    let mut s = String::new();
    let mut last_hash = false;
    for c in cleaned.chars() {
        if c == '#' {
            if !last_hash {
                s.push('#');
            }
            last_hash = true;
        } else {
            s.push(c);
            last_hash = false;
        }
    }
    s.chars().take(60).collect()
}

/// Runs the trials on all cores. Each trial has its own single-thread runtime on virtual time.
pub fn run_trials(trials: &[Trial]) -> Vec<Outcome> {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(trials.len().max(1));
    let next = AtomicUsize::new(0);
    let results: Vec<parking_lot::Mutex<Option<Outcome>>> =
        trials.iter().map(|_| parking_lot::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= trials.len() {
                    break;
                }
                *results[i].lock() = Some(run_trial(&trials[i]));
            });
        }
    });
    results.into_iter().map(|m| m.into_inner().unwrap()).collect()
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

/// One line per (algorithm, supply profile, start kind), then the failure reasons.
pub fn report(title: &str, trials: &[Trial], outcomes: &[Outcome]) -> String {
    let profiles = supply_profiles();
    let mut groups: BTreeMap<(Algo, usize, Start), Vec<&Outcome>> = BTreeMap::new();
    for (t, o) in trials.iter().zip(outcomes) {
        groups.entry((t.algo, t.profile, t.start)).or_default().push(o);
    }
    let mut s = format!("\n=== {} ===\n", title);
    s.push_str(&format!(
        "{:<8} {:<19} {:<13} {:>6} {:>6} {:>5} {:>5} {:>7} {:>7} {:>7} {:>7} {:>6} {:>6}\n",
        "algo", "supply", "start", "trials", "pass%", "early", "falls", "t_med", "t_max", "err_max", "F_max", "stopNm", "ofs_wr"
    ));
    for ((algo, profile, start), outs) in &groups {
        let n = outs.len();
        let passed = outs.iter().filter(|o| o.pass).count();
        let early = outs.iter().filter(|o| o.early_stop).count();
        let falls = outs.iter().filter(|o| o.fell).count();
        let mut times: Vec<f64> = outs.iter().map(|o| o.time_s).collect();
        let t_max = times.iter().cloned().fold(0.0, f64::max);
        let err_max = outs.iter().map(|o| o.max_error_ticks).fold(0.0, f64::max);
        let f_max = outs.iter().map(|o| o.max_table_force.max(o.max_self_force)).fold(0.0, f64::max);
        let stop_max = outs.iter().map(|o| o.max_stop_torque).fold(0.0, f64::max);
        let mut writes: Vec<f64> = outs.iter().map(|o| o.offset_writes as f64).collect();
        s.push_str(&format!(
            "{:<8} {:<19} {:<13} {:>6} {:>6.1} {:>5} {:>5} {:>7.0} {:>7.0} {:>7.1} {:>7.1} {:>6.2} {:>6.0}\n",
            format!("{:?}", algo),
            profiles[*profile].name,
            format!("{:?}", start),
            n,
            100.0 * passed as f64 / n as f64,
            early,
            falls,
            median(&mut times),
            t_max,
            err_max,
            f_max,
            stop_max,
            median(&mut writes),
        ));
        let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
        for o in outs {
            for r in &o.reasons {
                *reasons.entry(r.clone()).or_default() += 1;
            }
        }
        if !reasons.is_empty() {
            let mut list: Vec<_> = reasons.into_iter().collect();
            list.sort_by(|a, b| b.1.cmp(&a.1));
            let text: Vec<String> = list.iter().take(6).map(|(r, c)| format!("{}x {}", c, r)).collect();
            s.push_str(&format!("         failures: {}\n", text.join("; ")));
        }
    }
    s.push_str(
        "columns: early = runs ended by the clean motor-too-weak stop (nothing fell); falls = runs\n\
         with a fall; t_* = run time in virtual seconds;\n\
         err_max = worst arc end error in encoder steps (over runs that sent a result); F_max = worst\n\
         table/self contact force in N; stopNm = worst torque pressed into a hard stop; ofs_wr = median\n\
         number of EEPROM Offset writes per run (all 8 motors, without the final freeze).\n",
    );
    s
}
