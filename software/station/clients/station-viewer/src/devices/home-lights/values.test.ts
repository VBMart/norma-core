import { describe, expect, it } from 'vitest';
import { home_lights } from '@/api/proto.js';
import { formatHomeLightsCommand, formatLampState } from './values';

const PowerChange = home_lights.PowerChange;

describe('home lights formatting', () => {
  it('describes a lamp in one line', () => {
    expect(formatLampState({ online: true, power: true, brightness: 80, ct: 4000 })).toBe('on · 80 % · 4000 K');
    expect(formatLampState({ online: true, power: false, brightness: 10, ct: 2700 })).toBe('off');
    expect(formatLampState({ online: false, power: true })).toBe('offline');
  });

  it('describes a command in one line', () => {
    expect(formatHomeLightsCommand({ lampId: 'desk', set: { power: PowerChange.POWER_CHANGE_ON } })).toBe('desk: on');
    expect(formatHomeLightsCommand({ lampId: 'desk', set: { power: PowerChange.POWER_CHANGE_TOGGLE } })).toBe('desk: toggle');
    expect(formatHomeLightsCommand({ lampId: 'desk', set: { brightness: 40, ct: 3000 } })).toBe('desk: 40 % 3000 K');
    expect(formatHomeLightsCommand({ lampId: 'desk', set: {} })).toBe('desk: no change');
    expect(formatHomeLightsCommand({ lampId: 'desk', preset: { presetId: 'night' } })).toBe('desk: preset night');
    expect(formatHomeLightsCommand({ lampId: 'desk' })).toBe('desk: empty command');
    expect(formatHomeLightsCommand(null)).toBe('--');
  });

  it('formats decoded protobuf messages the same way', () => {
    const bytes = home_lights.Command.encode({ lampId: 'desk', set: { power: PowerChange.POWER_CHANGE_OFF, ct: 2700 } }).finish();
    expect(formatHomeLightsCommand(home_lights.Command.decode(bytes))).toBe('desk: off 2700 K');
  });
});
