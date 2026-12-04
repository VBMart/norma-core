import type { JointValueContext, RobotJointNames } from '@/st3215/robot-rendering/types';

export const LAMP_DEVICE_ID = 'lamp';
export const LAMP_MOTOR_COUNT = 5;

// Copy of hardware/lamp/simulation/nc_lamp.urdf and its meshes.
export const lampUrdfPath = 'devices/lamp/nc_lamp.urdf';

// URDF is Z-up with base_link on the desk; the scene is Y-up.
export const lampBasePos: [number, number, number] = [0, 0, 0];
export const lampBaseRpy: [number, number, number] = [-Math.PI / 2, 0, 0];

/**
 * Servo ids 1..5 base to head, and the direction of each joint from the head
 * firmware's JOINT_TABLE (hardware/lamp/firmware/esp32-s3/main/config.h):
 * ticks = 2048 + sign * (deg - centre) * 4096 / 360.
 */
export const LAMP_JOINTS: readonly { joint: string; sign: 1 | -1 }[] = [
  { joint: 'base_yaw', sign: -1 },
  { joint: 'shoulder', sign: 1 },
  { joint: 'elbow', sign: 1 },
  { joint: 'wrist', sign: 1 },
  { joint: 'head_roll', sign: -1 },
];

// One-element groups route every joint through resolveLampJointValue
// (plain names bypass the resolver).
export const lampJointNames: RobotJointNames = LAMP_JOINTS.map(({ joint }) => [joint]);

const INVERTED = new Set(LAMP_JOINTS.filter(({ sign }) => sign < 0).map(({ joint }) => joint));

/**
 * The station freezes each lamp range at exactly the URDF limits in ticks, so
 * the normalised position maps straight onto the joint range; joints whose
 * ticks fall as the angle rises run from the upper limit down.
 */
export function resolveLampJointValue({
  jointName,
  position,
  lowerLimit,
  upperLimit,
}: JointValueContext): number {
  return INVERTED.has(jointName)
    ? upperLimit - position * (upperLimit - lowerLimit)
    : lowerLimit + position * (upperLimit - lowerLimit);
}
