//! Test-only simulator of the 8-servo ElRobot arm for the auto-calibration code.
//!
//! It is compiled only for `cargo test` (`#[cfg(test)]`): nothing of it ships
//! in the driver, and it needs no extra feature flag or dependency.
//!
//! Each trial runs the real calibration code on a single-thread tokio runtime
//! with paused (virtual) time, so a 3 minute calibration takes well under a
//! second of CPU. Run the Monte-Carlo with
//! `cargo test -p st3215 --release elrobot_sim_monte_carlo -- --ignored --nocapture`.
//!
//! Modelled:
//! - servo registers as the calibration code uses them: EEPROM Offset with
//!   `displayed = raw - offset` (wrapping at 4096), position mode, goal
//!   position / speed / acceleration, torque enable, torque limit, protection
//!   current and overload protection, reg-write + action, sync write, reset;
//! - unknown horn mounting angle per motor (raw encoder <-> joint angle);
//! - P controller on the displayed position with a trapezoid speed profile,
//!   duty limited by the torque limit, DC-motor torque/speed line
//!   (`torque = stall * (duty - speed / no_load_speed)`);
//! - present load (= duty, sign bit 10), speed (sign bit 15), current, voltage,
//!   small read noise, one bus transaction every 3 ms (8 motors in 24 ms);
//! - hard stops at the URDF limits (stiff spring), gravity from the URDF masses
//!   through forward kinematics, gearbox Coulomb friction, rotor inertia;
//! - the table plane and self collision with capsules (`elrobot_model.rs`);
//! - supply profiles: follower 12 V 1:345, leader 7 V / 5 V with 1:191 / 1:147.
//!
//! Not modelled: joint coupling (each joint is integrated on its own with a
//! pose-dependent inertia), gear backlash and elasticity, cables, contact
//! friction on the table, the real shape of the parts (capsules only), servo
//! temperature, bus errors and timeouts, the I and D terms of the servo PID.

pub mod bus;
pub mod harness;
pub mod world;

#[cfg(test)]
mod tests;
