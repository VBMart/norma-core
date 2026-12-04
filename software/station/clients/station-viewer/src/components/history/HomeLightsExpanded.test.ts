import { describe, expect, it } from 'vitest';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { home_lights } from '@/api/proto.js';
import HomeLightsExpanded from './HomeLightsExpanded';

const Signal = home_lights.HomeLightsSignalType;

function decodeRx(rx: home_lights.IRxEnvelope) {
  return home_lights.RxEnvelope.decode(home_lights.RxEnvelope.encode(rx).finish());
}

describe('HomeLightsExpanded', () => {
  it('shows each lamp, the service state, the command and presets', () => {
    const html = renderToStaticMarkup(createElement(HomeLightsExpanded, { data: decodeRx({
      signalType: Signal.HOME_LIGHTS_COMMAND_SUCCESS,
      serviceUrl: 'http://192.168.0.200:8012',
      serviceOnline: true,
      lamps: [{ id: 'desk', name: 'Desk lamp', online: true, power: true, brightness: 80, ct: 4000, ctMin: 2500, ctMax: 4800 }],
      presets: [{ id: 'work', name: 'Work', brightness: 80, ct: 4000 }],
      command: { commandId: Uint8Array.of(0, 0, 0, 7), command: { lampId: 'desk', preset: { presetId: 'work' } } },
    }) }));

    expect(html).toContain('Service online');
    expect(html).toContain('done');
    expect(html).toContain('Desk lamp');
    expect(html).toContain('80 %');
    expect(html).toContain('4000 K');
    expect(html).toContain('2500-4800 K');
    expect(html).toContain('desk: preset work');
    expect(html).toContain('id 00000007');
    expect(html).toContain('Work (80 %, 4000 K)');
  });

  it('shows a failed command with its reason and an offline lamp', () => {
    const html = renderToStaticMarkup(createElement(HomeLightsExpanded, { data: decodeRx({
      signalType: Signal.HOME_LIGHTS_COMMAND_FAILED,
      serviceOnline: true,
      error: 'HTTP 404: unknown lamp',
      lamps: [{ id: 'desk', name: 'Desk lamp', online: false, error: 'timed out' }],
    }) }));

    expect(html).toContain('failed');
    expect(html).toContain('HTTP 404: unknown lamp');
    expect(html).toContain('offline');
    expect(html).toContain('Desk lamp: timed out');
  });

  it('shows a TX envelope as its command', () => {
    const tx = home_lights.TxEnvelope.decode(home_lights.TxEnvelope.encode({
      commandId: Uint8Array.of(1),
      command: { lampId: 'desk', set: { brightness: 40 } },
    }).finish());
    const html = renderToStaticMarkup(createElement(HomeLightsExpanded, { data: tx }));
    expect(html).toContain('desk: 40 %');
    expect(html).toContain('id 01');
  });
});
