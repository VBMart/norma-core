//! Lamp (hardware/lamp): five ST3215 servos on one bus, ids 1 (base yaw) to 5 (head roll).
//!
//! No sweep. Yaw and head roll have no end stops (only the cable loops limit them), so
//! driving into a stall is not an option. Calibration works like the head firmware's
//! "Set this pose as init" (hardware/lamp/firmware/esp32-s3/main/servo.cpp `calibrate`):
//! the user switches torque off and puts the arm straight (the init pose), every servo
//! stores its present position as 2048 (torque register = 128, which writes the offset
//! into EEPROM), and the frozen ranges come from the joint limits in the lamp URDF.

use crate::port::{ST3215_COMMAND_TIMEOUT_MS, ST3215_EEPROM_TIMEOUT_MS};
use crate::port_meta::St3215PortMeta;
use crate::protocol::{self, RamRegister};
use crate::st3215_proto::{MetaEnvelope, MetaEnvelopeType, MotorArc, St3215Bus};
use crate::state::CalibrationStatus;
use bytes::Bytes;
use log::{info, warn};
use std::time::Duration;

/// The same file the viewer renders (a copy lives in station-viewer/public/devices/lamp).
const LAMP_URDF: &str = include_str!("../../../../../hardware/lamp/simulation/nc_lamp.urdf");

pub const LAMP_MOTOR_COUNT: usize = 5;

const TICKS_PER_DEG: f64 = 4096.0 / 360.0;
const CENTRE_TICKS: i32 = 2048;
/// Torque Enable value that makes the servo store its present position as 2048.
const TORQUE_SET_MIDDLE: u8 = 128;
/// The firmware accepts the new position within this many ticks of 2048.
const VERIFY_TOLERANCE: i32 = 4;

/// Servo id, URDF joint, direction and the joint angle at the init pose.
/// Sign and centre are the head firmware's JOINT_TABLE (main/config.h):
/// ticks = 2048 + sign * (deg - centre) * 4096 / 360.
pub struct LampJoint {
    pub motor_id: u8,
    pub urdf_joint: &'static str,
    pub sign: i32,
    pub centre_deg: f64,
}

pub const LAMP_JOINTS: [LampJoint; LAMP_MOTOR_COUNT] = [
    LampJoint {
        motor_id: 1,
        urdf_joint: "base_yaw",
        sign: -1,
        centre_deg: 0.0,
    },
    LampJoint {
        motor_id: 2,
        urdf_joint: "shoulder",
        sign: 1,
        centre_deg: 90.0,
    },
    LampJoint {
        motor_id: 3,
        urdf_joint: "elbow",
        sign: 1,
        centre_deg: 0.0,
    },
    LampJoint {
        motor_id: 4,
        urdf_joint: "wrist",
        sign: 1,
        centre_deg: 0.0,
    },
    LampJoint {
        motor_id: 5,
        urdf_joint: "head_roll",
        sign: -1,
        centre_deg: 0.0,
    },
];

/// Ids 1..5 and nothing else.
pub fn is_lamp_bus(found_motors: &[u8]) -> bool {
    found_motors.len() == LAMP_MOTOR_COUNT
        && LAMP_JOINTS
            .iter()
            .all(|j| found_motors.contains(&j.motor_id))
}

/// `<limit lower=.. upper=..>` of a revolute joint in the URDF, in radians.
fn urdf_joint_limits(urdf: &str, joint: &str) -> Option<(f64, f64)> {
    let start = urdf.find(&format!("<joint name=\"{}\"", joint))?;
    let body = &urdf[start..];
    let body = &body[..body.find("</joint>")?];
    let limit = &body[body.find("<limit")?..];
    let limit = &limit[..limit.find("/>")?];
    let attr = |name: &str| -> Option<f64> {
        let key = format!("{}=\"", name);
        let from = limit.find(&key)? + key.len();
        let len = limit[from..].find('"')?;
        limit[from..from + len].trim().parse().ok()
    };
    Some((attr("lower")?, attr("upper")?))
}

fn deg_to_ticks(joint: &LampJoint, deg: f64) -> i32 {
    CENTRE_TICKS + (joint.sign as f64 * (deg - joint.centre_deg) * TICKS_PER_DEG).round() as i32
}

/// Frozen range of one joint in ticks, after the init pose has been stored as 2048.
pub fn joint_arc(urdf: &str, joint: &LampJoint) -> Result<(u32, u32), String> {
    let (lower, upper) = urdf_joint_limits(urdf, joint.urdf_joint).ok_or_else(|| {
        format!(
            "joint '{}' has no limits in the lamp URDF",
            joint.urdf_joint
        )
    })?;
    let a = deg_to_ticks(joint, lower.to_degrees());
    let b = deg_to_ticks(joint, upper.to_degrees());
    let (min, max) = (a.min(b), a.max(b));
    if min < 0 || max > 4095 {
        return Err(format!(
            "joint '{}' range {}..{} ticks leaves the encoder",
            joint.urdf_joint, min, max
        ));
    }
    Ok((min as u32, max as u32))
}

pub fn lamp_arcs(urdf: &str) -> Result<Vec<MotorArc>, String> {
    LAMP_JOINTS
        .iter()
        .map(|joint| {
            let (min, max) = joint_arc(urdf, joint)?;
            Ok(MotorArc {
                motor_id: joint.motor_id as u32,
                min_angle: min,
                max_angle: max,
                range_freezed: true,
                positions: vec![],
            })
        })
        .collect()
}

async fn write_u8(
    port: &mut tokio_serial::SerialStream,
    motor: u8,
    register: RamRegister,
    value: u8,
) -> Result<(), protocol::Error> {
    protocol::ST3215Request::Write {
        motor,
        address: register.address(),
        data: Bytes::copy_from_slice(&[value]),
    }
    // Writes can save to EEPROM (lock, torque 128) and then reply only after up to ~55 ms.
    .async_readwrite(port, ST3215_EEPROM_TIMEOUT_MS)
    .await
    .map(|_| ())
}

async fn read(
    port: &mut tokio_serial::SerialStream,
    motor: u8,
    register: RamRegister,
) -> Result<Bytes, protocol::Error> {
    match (protocol::ST3215Request::Read {
        motor,
        address: register.address(),
        length: register.size(),
    })
    .async_readwrite(port, ST3215_COMMAND_TIMEOUT_MS)
    .await?
    {
        protocol::ST3215Response::Read { data, .. } => Ok(data),
        other => Err(protocol::Error::InvalidData {
            msg: format!("motor {}: unexpected reply {:?}", motor, other),
            source_packet: Bytes::new(),
            reply_packet: Bytes::new(),
        }),
    }
}

/// Store the present pose as 2048 on one servo, the way the head firmware does.
async fn set_middle(
    port: &mut tokio_serial::SerialStream,
    motor: u8,
) -> Result<u16, protocol::Error> {
    write_u8(port, motor, RamRegister::TorqueEnable, 0).await?;
    tokio::time::sleep(Duration::from_millis(10)).await;
    write_u8(port, motor, RamRegister::Lock, 0).await?;
    tokio::time::sleep(Duration::from_millis(10)).await;
    write_u8(port, motor, RamRegister::TorqueEnable, TORQUE_SET_MIDDLE).await?;
    // The servo writes the offset into EEPROM here.
    tokio::time::sleep(Duration::from_millis(60)).await;
    write_u8(port, motor, RamRegister::Lock, 1).await?;
    tokio::time::sleep(Duration::from_millis(10)).await;
    write_u8(port, motor, RamRegister::TorqueEnable, 0).await?;

    let data = read(port, motor, RamRegister::PresentPosition).await?;
    let position = protocol::normal_position(u16::from_le_bytes([data[0], data[1]]));

    // Torque on later must hold this pose, not jump to the goal from before the new offset.
    protocol::ST3215Request::Write {
        motor,
        address: RamRegister::GoalPosition.address(),
        data: Bytes::copy_from_slice(&position.to_le_bytes()),
    }
    .async_readwrite(port, ST3215_EEPROM_TIMEOUT_MS)
    .await?;
    Ok(position)
}

/// Runs inside the bus worker, so it owns the port; nothing moves.
pub async fn calibrate(
    port: &mut tokio_serial::SerialStream,
    bus_info: &St3215Bus,
    meta: &St3215PortMeta,
) -> Result<(), protocol::Error> {
    let serial = bus_info.serial_number.clone();
    let comm = meta.get_communicator().clone();
    let total = LAMP_MOTOR_COUNT as u32 + 1;
    let fail = |step: u32, msg: String| {
        warn!("Lamp calibration on bus {} failed: {}", serial, msg);
        comm.update_calibration_progress(
            &serial,
            step,
            total,
            "Failed",
            CalibrationStatus::Failed,
            Some(&msg),
        );
        protocol::Error::InvalidData {
            msg,
            source_packet: Bytes::new(),
            reply_packet: Bytes::new(),
        }
    };

    info!(
        "Lamp calibration on bus {}: storing the present pose as init",
        serial
    );
    comm.update_calibration_progress(
        &serial,
        0,
        total,
        "Checking torque",
        CalibrationStatus::InProgress,
        None,
    );

    let arcs = lamp_arcs(LAMP_URDF).map_err(|e| fail(0, e))?;

    // As the firmware: a servo holding torque would jump after its offset changes, and
    // switching it off here would drop the arm. The user switches torque off first.
    for joint in &LAMP_JOINTS {
        let torque = read(port, joint.motor_id, RamRegister::TorqueEnable)
            .await
            .map_err(|e| {
                fail(
                    0,
                    format!("motor {}: torque read failed: {}", joint.motor_id, e),
                )
            })?;
        if torque.first().copied().unwrap_or(0) != 0 {
            return Err(fail(
                0,
                format!(
                    "motor {} has torque on: switch torque off, put the lamp straight (init pose) and run again",
                    joint.motor_id
                ),
            ));
        }
    }

    for (step, joint) in LAMP_JOINTS.iter().enumerate() {
        let step = step as u32 + 1;
        comm.update_calibration_progress(
            &serial,
            step,
            total,
            &format!(
                "Motor {} ({}): set init pose",
                joint.motor_id, joint.urdf_joint
            ),
            CalibrationStatus::InProgress,
            None,
        );
        let position = set_middle(port, joint.motor_id)
            .await
            .map_err(|e| fail(step, format!("motor {}: {}", joint.motor_id, e)))?;
        if (position as i32 - CENTRE_TICKS).abs() >= VERIFY_TOLERANCE {
            return Err(fail(
                step,
                format!(
                    "motor {} reads {} after storing the init pose, expected 2048",
                    joint.motor_id, position
                ),
            ));
        }
        info!(
            "Lamp motor {} ({}): init pose stored, reads {}",
            joint.motor_id, joint.urdf_joint, position
        );
    }

    for arc in &arcs {
        info!(
            "Lamp motor {}: frozen range {}..{}",
            arc.motor_id, arc.min_angle, arc.max_angle
        );
        comm.update_bounds(&serial, arc.motor_id, arc.min_angle, arc.max_angle, true);
    }
    let envelope = MetaEnvelope {
        monotonic_stamp_ns: normfs_time::monotonic_stamp_ns(),
        local_stamp_ns: normfs_time::local_stamp_ns(),
        app_start_id: normfs_time::app_start_id(),
        bus_serial: serial.clone(),
        r#type: MetaEnvelopeType::MetFreezeCalibration as i32,
        arcs,
        ..Default::default()
    };
    comm.send_meta(&envelope)
        .await
        .map_err(|e| fail(total, format!("saving the calibration failed: {}", e)))?;

    comm.update_calibration_progress(
        &serial,
        total,
        total,
        "Completed",
        CalibrationStatus::Done,
        None,
    );
    info!("Lamp calibration on bus {} complete", serial);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_joint_has_urdf_limits() {
        for joint in &LAMP_JOINTS {
            assert!(
                urdf_joint_limits(LAMP_URDF, joint.urdf_joint).is_some(),
                "{}",
                joint.urdf_joint
            );
        }
    }

    #[test]
    fn arcs_follow_the_urdf_and_the_firmware_signs() {
        let arcs = lamp_arcs(LAMP_URDF).unwrap();
        let ranges: Vec<(u32, u32, u32)> = arcs
            .iter()
            .map(|a| (a.motor_id, a.min_angle, a.max_angle))
            .collect();
        // yaw ±90°, shoulder 35..105° around 90°, elbow -80..40°, wrist -30..100°, roll ±80°.
        assert_eq!(
            ranges,
            vec![
                (1, 1024, 3072),
                (2, 1422, 2219),
                (3, 1138, 2503),
                (4, 1707, 3186),
                (5, 1138, 2958)
            ]
        );
        // Every range holds the init pose.
        assert!(arcs
            .iter()
            .all(|a| a.min_angle < 2048 && 2048 < a.max_angle));
    }

    #[test]
    fn negative_sign_flips_the_range() {
        let yaw = &LAMP_JOINTS[0];
        assert_eq!(deg_to_ticks(yaw, 90.0), 1024);
        assert_eq!(deg_to_ticks(yaw, -90.0), 3072);
    }

    #[test]
    fn lamp_bus_is_exactly_ids_one_to_five() {
        assert!(is_lamp_bus(&[1, 2, 3, 4, 5]));
        assert!(!is_lamp_bus(&[1, 2, 3, 4]));
        assert!(!is_lamp_bus(&[1, 2, 3, 4, 6]));
        assert!(!is_lamp_bus(&[1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn limit_parser_reads_attributes_in_any_order() {
        let urdf = r#"<joint name="j" type="revolute"><limit upper="0.5" effort="1" lower="-0.25"/></joint>"#;
        assert_eq!(urdf_joint_limits(urdf, "j"), Some((-0.25, 0.5)));
        assert_eq!(urdf_joint_limits(urdf, "other"), None);
    }
}
