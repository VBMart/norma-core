import type { st3215 } from '@/api/proto.js';
import type {
  JointValueResolver,
  RobotJointNames,
  St3215RobotRendererComponent,
} from '@/st3215/robot-rendering/types';

export interface St3215Kinematics {
  urdfPath: string;
  basePos: [number, number, number];
  baseRpy: [number, number, number];
  jointNames: RobotJointNames;
  resolveJointValue?: JointValueResolver;
}

/**
 * How the calibration page presents a robot whose auto-calibration does not
 * sweep the joints (the lamp stores the pose it stands in as its init pose).
 */
export interface St3215CalibrationUi {
  autoCalibrateLabel: string;
  instructionsTitle: string;
  instructions: string;
  /** False hides Save: a manual sweep cannot produce this robot's ranges. */
  manualSave: boolean;
}

export interface St3215Model {
  id: string;
  label: string;
  motorCount: number;
  /**
   * Picked when several registered models share this motor count and the
   * user has not chosen one. Exactly one model per ambiguous count sets it.
   */
  defaultForMotorCount: boolean;
  kinematics: St3215Kinematics;
  calibrationUi?: St3215CalibrationUi;
  loadRenderer: () => Promise<{ default: St3215RobotRendererComponent }>;
  supportsBus: (bus: st3215.InferenceState.IBusState) => boolean;
  /**
   * True when bus data positively identifies this model (not just a
   * compatible motor count). A detected model beats the user's selection.
   */
  detectsBus: (bus: st3215.InferenceState.IBusState) => boolean;
  supportsJointCount: (jointCount: number) => boolean;
}

interface St3215ModelDefinition {
  id: string;
  label: string;
  motorCount: number;
  defaultForMotorCount?: boolean;
  kinematics: St3215Kinematics;
  calibrationUi?: St3215CalibrationUi;
  loadRenderer: St3215Model['loadRenderer'];
  matchesBus?: (bus: st3215.InferenceState.IBusState) => boolean;
  detectBus?: (bus: st3215.InferenceState.IBusState) => boolean;
}

export function st3215Model(definition: St3215ModelDefinition): St3215Model {
  return {
    id: definition.id,
    label: definition.label,
    motorCount: definition.motorCount,
    defaultForMotorCount: definition.defaultForMotorCount ?? false,
    kinematics: definition.kinematics,
    calibrationUi: definition.calibrationUi,
    loadRenderer: definition.loadRenderer,
    supportsBus: (bus) =>
      (bus.motors?.length ?? 0) === definition.motorCount
      && (definition.matchesBus?.(bus) ?? true),
    detectsBus: (bus) =>
      (bus.motors?.length ?? 0) === definition.motorCount
      && (definition.detectBus?.(bus) ?? false),
    supportsJointCount: (jointCount) => jointCount === definition.motorCount,
  };
}
