import { forwardRef } from 'react';
import BaseRobotRenderer from '@/st3215/robot-rendering/BaseRobotRenderer';
import type {
  BaseRobotRendererRef,
  St3215RobotRendererProps,
} from '@/st3215/robot-rendering/types';
import {
  lampBasePos,
  lampBaseRpy,
  lampJointNames,
  lampUrdfPath,
  resolveLampJointValue,
} from './config';

// The lamp has one role and its servos share one URDF material, so there is
// no leader URDF and no per-motor status colouring.
const LampDeviceRenderer = forwardRef<BaseRobotRendererRef, St3215RobotRendererProps>(
  function LampDeviceRenderer({ busSerialNumber, bus }, ref) {
    return (
      <BaseRobotRenderer
        ref={ref}
        busSerialNumber={busSerialNumber}
        bus={bus}
        urdfPath={lampUrdfPath}
        jointNames={lampJointNames}
        basePos={lampBasePos}
        baseRpy={lampBaseRpy}
        resolveJointValue={resolveLampJointValue}
      />
    );
  },
);

export default LampDeviceRenderer;
