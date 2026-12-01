import { home_lights } from '@/api/proto.js';

// Pure formatting shared by the live card and the History page.

function clamp(value: number, min: number, max: number): number {
  return Math.round(Math.min(max, Math.max(min, value)));
}

export function homeLightsSignalLabel(signalType: home_lights.HomeLightsSignalType | null | undefined): string {
  switch (signalType) {
    case home_lights.HomeLightsSignalType.HOME_LIGHTS_STATE:
      return 'polled';
    case home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND:
      return 'sending';
    case home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_SUCCESS:
      return 'done';
    case home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_REJECTED:
      return 'rejected';
    case home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_FAILED:
      return 'failed';
    case home_lights.HomeLightsSignalType.HOME_LIGHTS_SERVICE_ERROR:
      return 'service error';
    default:
      return '--';
  }
}

/** Approximate colour of a white light at this temperature, for the slider swatch. */
export function kelvinToCss(kelvin: number): string {
  const t = clamp(kelvin, 1000, 40000) / 100;
  const red = t <= 66 ? 255 : 329.7 * (t - 60) ** -0.1332;
  const green = t <= 66 ? 99.47 * Math.log(t) - 161.12 : 288.12 * (t - 60) ** -0.0755;
  const blue = t >= 66 ? 255 : t <= 19 ? 0 : 138.52 * Math.log(t - 10) - 305.04;
  const channel = (value: number) => clamp(value, 0, 255);
  return `rgb(${channel(red)}, ${channel(green)}, ${channel(blue)})`;
}

/** One line for a lamp: "on · 80 % · 4000 K", "off", or "offline". */
export function formatLampState(lamp: home_lights.ILamp): string {
  if (!lamp.online) {
    return 'offline';
  }
  if (!lamp.power) {
    return 'off';
  }
  return `on · ${lamp.brightness ?? 0} % · ${lamp.ct ?? 0} K`;
}

/** One line for a command: "desk: on", "desk: 40 % 3000 K", "desk: preset night". */
export function formatHomeLightsCommand(command: home_lights.ICommand | null | undefined): string {
  if (!command) {
    return '--';
  }
  const lamp = command.lampId || '?';
  if (command.preset) {
    return `${lamp}: preset ${command.preset.presetId || '?'}`;
  }
  const set = command.set;
  if (!set) {
    return `${lamp}: empty command`;
  }
  const parts: string[] = [];
  switch (set.power) {
    case home_lights.PowerChange.POWER_CHANGE_ON:
      parts.push('on');
      break;
    case home_lights.PowerChange.POWER_CHANGE_OFF:
      parts.push('off');
      break;
    case home_lights.PowerChange.POWER_CHANGE_TOGGLE:
      parts.push('toggle');
      break;
    default:
      break;
  }
  if (set.brightness) {
    parts.push(`${set.brightness} %`);
  }
  if (set.ct) {
    parts.push(`${set.ct} K`);
  }
  return `${lamp}: ${parts.length > 0 ? parts.join(' ') : 'no change'}`;
}
