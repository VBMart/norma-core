// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { home_lights } from '@/api/proto.js';

class FakeWebSocket {
  static readonly OPEN = 1;

  readyState = 0;
  binaryType: BinaryType = 'arraybuffer';
  onopen: (() => void) | null = null;
  onmessage: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;

  close() {}
  send() {}
}

describe('home lights command helpers', () => {
  beforeEach(() => {
    vi.resetModules();
    vi.stubGlobal('WebSocket', FakeWebSocket);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('builds power, brightness, colour temperature and preset commands', async () => {
    const c = await import('./commands');
    const PowerChange = home_lights.PowerChange;

    expect(c.homeLightsPowerCommand('desk', true)).toEqual({ lampId: 'desk', set: { power: PowerChange.POWER_CHANGE_ON } });
    expect(c.homeLightsPowerCommand('desk', false).set?.power).toBe(PowerChange.POWER_CHANGE_OFF);
    expect(c.homeLightsBrightnessCommand('desk', 42.4)).toEqual({ lampId: 'desk', set: { brightness: 42 } });
    expect(c.homeLightsBrightnessCommand('desk', 0).set?.brightness).toBe(1);
    expect(c.homeLightsBrightnessCommand('desk', 250).set?.brightness).toBe(100);
    expect(c.homeLightsBrightnessCommand('desk', Number.NaN).set?.brightness).toBe(1);
    expect(c.homeLightsCtCommand('desk', 5000, { min: 2500, max: 4800 })).toEqual({ lampId: 'desk', set: { ct: 4800 } });
    expect(c.homeLightsCtCommand('desk', 2000, { min: 2500, max: 4800 }).set?.ct).toBe(2500);
    expect(c.homeLightsPresetCommand('desk', 'night')).toEqual({ lampId: 'desk', preset: { presetId: 'night' } });
  });

  it('commands survive a protobuf round trip', async () => {
    const c = await import('./commands');
    const encoded = home_lights.Command.encode(c.homeLightsCtCommand('desk', 3000, { min: 2500, max: 4800 })).finish();
    const decoded = home_lights.Command.decode(encoded);
    expect(decoded.lampId).toBe('desk');
    expect(decoded.set?.ct).toBe(3000);
    expect(decoded.preset).toBeNull();
  });

  it('uses the lamp colour temperature range, or the service range when missing', async () => {
    const { lampCtRange } = await import('./commands');
    expect(lampCtRange({ ctMin: 2500, ctMax: 4800 })).toEqual({ min: 2500, max: 4800 });
    expect(lampCtRange({})).toEqual({ min: 1700, max: 6500 });
    expect(lampCtRange({ ctMin: 5000, ctMax: 3000 })).toEqual({ min: 1700, max: 6500 });
  });

  it('labels signals and colours temperatures', async () => {
    const { homeLightsSignalLabel, kelvinToCss } = await import('./commands');
    expect(homeLightsSignalLabel(home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_FAILED)).toBe('failed');
    expect(homeLightsSignalLabel(undefined)).toBe('--');
    expect(kelvinToCss(6600)).toBe('rgb(255, 255, 255)');
    expect(kelvinToCss(2700)).toMatch(/^rgb\(255, \d+, \d+\)$/);
  });

  it('sends a STC_HOME_LIGHTS_COMMAND through the commands queue', async () => {
    const { commandManager } = await import('@/api/commands');
    const spy = vi.spyOn(commandManager, 'sendHomeLightsCommand').mockResolvedValue();
    const c = await import('./commands');
    await c.sendHomeLightsCommand(c.homeLightsPowerCommand('desk', true));
    expect(spy).toHaveBeenCalledWith({ lampId: 'desk', set: { power: home_lights.PowerChange.POWER_CHANGE_ON } });
  });
});
