//! Simulated bus: implements `CalibrationBus` on top of `World` and plays the
//! role of the port worker (scan motors, run commands, publish state).

use super::world::{World, REG_LEN};
use crate::auto_calibrate::bus::CalibrationBus;
use crate::auto_calibrate::elrobot_model::JOINTS;
use crate::st3215_proto::inference_state::{BusState, MotorState};
use crate::st3215_proto::{
    auto_calibration_state, AutoCalibrationState, CommandResult, InferenceCommandState, InferenceState, St3215Bus,
    St3215Error, TxEnvelope,
};
use crate::state::CalibrationStatus;
use bytes::Bytes;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::watch;
use tokio::time::{Duration, Instant};

pub const SIM_SERIAL: &str = "SIM-ELROBOT";
/// One bus transaction (a motor read or a command) per slot: 8 motors are scanned in 24 ms.
/// A whole number of milliseconds on purpose: tokio timers have 1 ms resolution, and a
/// fractional slot would make the virtual clock run faster than the physics.
const SLOT: Duration = Duration::from_millis(3);
const STAMP_BASE_NS: u64 = 1_000_000_000;

pub struct SimBus {
    pub world: Arc<Mutex<World>>,
    queue: Mutex<VecDeque<TxEnvelope>>,
    state: Mutex<InferenceState>,
    tx: watch::Sender<InferenceState>,
    start: Instant,
    stop: AtomicBool,
    /// Last published calibration status and error text.
    pub outcome: Mutex<Option<(CalibrationStatus, String)>>,
}

impl SimBus {
    /// Must be called inside a tokio runtime (uses its clock).
    pub fn new(world: World) -> (Arc<Self>, watch::Receiver<InferenceState>) {
        let mut world = world;
        for i in 0..JOINTS {
            world.sample_registers(i);
        }
        let motors = (0..JOINTS)
            .map(|i| MotorState {
                id: i as u32 + 1,
                state: Bytes::copy_from_slice(&world.servos[i].reg[..REG_LEN]),
                monotonic_stamp_ns: STAMP_BASE_NS,
                ..Default::default()
            })
            .collect();
        let state = InferenceState {
            buses: vec![BusState {
                bus: Some(St3215Bus {
                    port_name: "sim".to_string(),
                    serial_number: SIM_SERIAL.to_string(),
                    ..Default::default()
                }),
                motors,
                ..Default::default()
            }],
            ..Default::default()
        };
        let (tx, rx) = watch::channel(state.clone());
        let bus = Arc::new(Self {
            world: Arc::new(Mutex::new(world)),
            queue: Mutex::new(VecDeque::new()),
            state: Mutex::new(state),
            tx,
            start: Instant::now(),
            stop: AtomicBool::new(false),
            outcome: Mutex::new(None),
        });
        (bus, rx)
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// The port worker loop. Runs until `shutdown`.
    pub async fn run(self: Arc<Self>) {
        let mut next_motor = 0usize;
        // `SIM_TRACE=<seconds>` prints the true pose and motor duties at that interval.
        let trace: Option<f64> = std::env::var("SIM_TRACE").ok().and_then(|v| v.parse().ok());
        let mut next_trace = 0.0;
        loop {
            tokio::time::sleep(SLOT).await;
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let stamp = self.monotonic_stamp_ns();
            let snapshot = {
                let mut world = self.world.lock();
                world.advance(SLOT.as_secs_f64());
                if let Some(period) = trace {
                    if world.t >= next_trace {
                        next_trace = world.t + period;
                        println!(
                            "t={:6.1} q={:?} duty%={:?} on={:?} | {}",
                            world.t,
                            world.q.map(|v| v.to_degrees().round() as i32),
                            world.servos.iter().map(|s| (s.duty * 100.0).round() as i32).collect::<Vec<_>>(),
                            world.servos.iter().map(|s| s.torque_on() as u8).collect::<Vec<_>>(),
                            world.phase
                        );
                    }
                }
                let mut state = self.state.lock();
                let motors = &mut state.buses[0].motors;
                let command = self.queue.lock().pop_front();
                if let Some(cmd) = command {
                    for id in world.apply_command(&cmd) {
                        if let Some(m) = motors.iter_mut().find(|m| m.id == id) {
                            m.last_command = Some(InferenceCommandState {
                                command: Some(cmd.clone()),
                                result: CommandResult::CrSuccess as i32,
                            });
                        }
                    }
                } else {
                    let i = next_motor;
                    next_motor = (next_motor + 1) % JOINTS;
                    world.sample_registers(i);
                    let m = &mut motors[i];
                    m.state = Bytes::copy_from_slice(&world.servos[i].reg[..REG_LEN]);
                    m.monotonic_stamp_ns = stamp;
                    m.error = (world.servos[i].status != 0).then(|| St3215Error {
                        description: format!("servo status 0x{:02X}", world.servos[i].status),
                        ..Default::default()
                    });
                }
                state.clone()
            };
            let _ = self.tx.send(snapshot);
        }
    }
}

impl CalibrationBus for SimBus {
    fn send_tx(&self, envelope: &TxEnvelope) {
        self.queue.lock().push_back(envelope.clone());
    }

    fn update_calibration_progress(
        &self,
        _bus_serial: &str,
        current_step: u32,
        total_steps: u32,
        phase: &str,
        status: CalibrationStatus,
        error_message: Option<&str>,
    ) {
        self.world.lock().set_phase(phase);
        *self.outcome.lock() = Some((status, error_message.unwrap_or("").to_string()));
        let mut state = self.state.lock();
        state.buses[0].auto_calibration = Some(AutoCalibrationState {
            status: match status {
                CalibrationStatus::InProgress => auto_calibration_state::Status::InProgress as i32,
                CalibrationStatus::Done => auto_calibration_state::Status::Done as i32,
                CalibrationStatus::Failed => auto_calibration_state::Status::Failed as i32,
                CalibrationStatus::Stopped => auto_calibration_state::Status::Stopped as i32,
            },
            current_step,
            total_steps,
            current_phase: phase.to_string(),
            error_message: error_message.unwrap_or("").to_string(),
        });
    }

    fn reset_bounds(&self, _bus_serial: &str) {}

    fn monotonic_stamp_ns(&self) -> u64 {
        STAMP_BASE_NS + self.start.elapsed().as_nanos() as u64
    }
}
