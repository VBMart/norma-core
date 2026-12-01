import { commandManager } from '@/api/commands';
import { home_lights } from '@/api/proto.js';

/** The service's own limits; a lamp's ct_min/ct_max narrow the colour temperature. */
export const HOME_LIGHTS_BRIGHTNESS_MIN = 1;
export const HOME_LIGHTS_BRIGHTNESS_MAX = 100;
export const HOME_LIGHTS_CT_MIN = 1700;
export const HOME_LIGHTS_CT_MAX = 6500;

const PowerChange = home_lights.PowerChange;

export interface CtRange {
  min: number;
  max: number;
}

function clamp(value: number, min: number, max: number): number {
  return Math.round(Math.min(max, Math.max(min, value)));
}

/** The lamp's colour temperature range, or the service's when the lamp gives none. */
export function lampCtRange(lamp: Pick<home_lights.ILamp, 'ctMin' | 'ctMax'>): CtRange {
  const min = lamp.ctMin && lamp.ctMin >= HOME_LIGHTS_CT_MIN ? lamp.ctMin : HOME_LIGHTS_CT_MIN;
  const max = lamp.ctMax && lamp.ctMax <= HOME_LIGHTS_CT_MAX ? lamp.ctMax : HOME_LIGHTS_CT_MAX;
  return min < max ? { min, max } : { min: HOME_LIGHTS_CT_MIN, max: HOME_LIGHTS_CT_MAX };
}

export function homeLightsPowerCommand(lampId: string, on: boolean): home_lights.ICommand {
  return {
    lampId,
    set: { power: on ? PowerChange.POWER_CHANGE_ON : PowerChange.POWER_CHANGE_OFF },
  };
}

export function homeLightsBrightnessCommand(lampId: string, percent: number): home_lights.ICommand {
  const brightness = Number.isFinite(percent)
    ? clamp(percent, HOME_LIGHTS_BRIGHTNESS_MIN, HOME_LIGHTS_BRIGHTNESS_MAX)
    : HOME_LIGHTS_BRIGHTNESS_MIN;
  return { lampId, set: { brightness } };
}

export function homeLightsCtCommand(lampId: string, kelvin: number, range: CtRange): home_lights.ICommand {
  const ct = Number.isFinite(kelvin) ? clamp(kelvin, range.min, range.max) : range.min;
  return { lampId, set: { ct } };
}

export function homeLightsPresetCommand(lampId: string, presetId: string): home_lights.ICommand {
  return { lampId, preset: { presetId } };
}

export function sendHomeLightsCommand(command: home_lights.ICommand): Promise<void> {
  return commandManager.sendHomeLightsCommand(command);
}

export { homeLightsSignalLabel, kelvinToCss } from './values';
