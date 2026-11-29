import { st3215Model } from '@/devices/st3215-model';
import {
  LAMP_DEVICE_ID,
  LAMP_MOTOR_COUNT,
  lampBasePos,
  lampBaseRpy,
  lampJointNames,
  lampUrdfPath,
  resolveLampJointValue,
} from './config';

export default st3215Model({
  id: LAMP_DEVICE_ID,
  label: 'Lamp',
  motorCount: LAMP_MOTOR_COUNT,
  kinematics: {
    urdfPath: lampUrdfPath,
    basePos: lampBasePos,
    baseRpy: lampBaseRpy,
    jointNames: lampJointNames,
    resolveJointValue: resolveLampJointValue,
  },
  // The station stores the present pose as 2048 on every servo (as the head
  // firmware's "Set this pose as init") and freezes the URDF limits.
  calibrationUi: {
    autoCalibrateLabel: 'Set init pose',
    instructionsTitle: 'Put the lamp straight, torque off',
    instructions:
      'Arm vertical, every link in line, head looking straight along the arm, back of the arm in line with the back of the base (the side with the cable slot). Then press Set init pose. Nothing moves.',
    manualSave: false,
  },
  loadRenderer: () => import('./Renderer'),
});
