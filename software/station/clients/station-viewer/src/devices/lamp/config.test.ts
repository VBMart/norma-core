import { readFileSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { LAMP_JOINTS, lampUrdfPath, resolveLampJointValue } from './config';

const repoRoot = path.resolve(__dirname, '../../../../../../..');
const viewerUrdf = readFileSync(path.resolve(__dirname, '../../../public', lampUrdfPath), 'utf8');
const hardwareUrdf = readFileSync(path.join(repoRoot, 'hardware/lamp/simulation/nc_lamp.urdf'), 'utf8');

describe('Lamp config', () => {
  it('ships the same URDF as hardware/lamp, which the station takes its ranges from', () => {
    expect(viewerUrdf).toBe(hardwareUrdf);
  });

  it('names every servo joint the URDF has', () => {
    for (const { joint } of LAMP_JOINTS) {
      expect(viewerUrdf).toContain(`<joint name="${joint}" type="revolute">`);
    }
  });

  it('maps the frozen range onto the joint limits, inverted for negative-sign joints', () => {
    const limits = { lowerLimit: -1, upperLimit: 1 };
    expect(resolveLampJointValue({ jointName: 'shoulder', position: 0, ...limits })).toBe(-1);
    expect(resolveLampJointValue({ jointName: 'shoulder', position: 1, ...limits })).toBe(1);
    expect(resolveLampJointValue({ jointName: 'base_yaw', position: 0, ...limits })).toBe(1);
    expect(resolveLampJointValue({ jointName: 'head_roll', position: 1, ...limits })).toBe(-1);
    expect(resolveLampJointValue({ jointName: 'base_yaw', position: 0.5, ...limits })).toBe(0);
  });
});
