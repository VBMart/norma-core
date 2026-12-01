import { home_lights } from '@/api/proto.js';
import {
  formatHomeLightsCommand,
  homeLightsSignalLabel,
  kelvinToCss,
} from '@/devices/home-lights/values';

interface HomeLightsExpandedProps {
  data: home_lights.IRxEnvelope | home_lights.ITxEnvelope;
}

const FAILED_SIGNALS = new Set<number>([
  home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_REJECTED,
  home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_FAILED,
  home_lights.HomeLightsSignalType.HOME_LIGHTS_SERVICE_ERROR,
]);

function commandId(bytes: Uint8Array | null | undefined): string {
  if (!bytes || bytes.length === 0) {
    return '--';
  }
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

function LampRow({ lamp }: { lamp: home_lights.ILamp }) {
  const online = !!lamp.online;
  const on = online && !!lamp.power;
  return (
    <tr className="border-t border-border-default">
      <td className="py-1 pr-2">
        <span
          className={`mr-1.5 inline-block h-2 w-2 rounded-full ${online ? 'bg-accent-success' : 'bg-accent-critical'}`}
          title={online ? 'online' : 'offline'}
        />
        <span className="text-text-primary">{lamp.name || lamp.id}</span>
        {lamp.room && <span className="ml-1 text-text-muted">{lamp.room}</span>}
      </td>
      <td className={`py-1 pr-2 font-semibold ${on ? 'text-accent-warning' : 'text-text-muted'}`}>
        {online ? (lamp.power ? 'on' : 'off') : 'offline'}
      </td>
      <td className="py-1 pr-2 text-right font-mono">{lamp.brightness ?? 0} %</td>
      <td className="py-1 pr-2 text-right font-mono">
        {lamp.ct ? (
          <span className="inline-flex items-center gap-1">
            <span
              className="inline-block h-2.5 w-2.5 rounded-full border border-border-subtle"
              style={{ backgroundColor: kelvinToCss(lamp.ct) }}
              aria-hidden="true"
            />
            {lamp.ct} K
          </span>
        ) : '--'}
      </td>
      <td className="py-1 text-text-muted font-mono">
        {lamp.ctMin && lamp.ctMax ? `${lamp.ctMin}-${lamp.ctMax} K` : ''}
      </td>
    </tr>
  );
}

function CommandBox({ envelope }: { envelope: home_lights.ITxEnvelope }) {
  return (
    <div className="rounded bg-surface-primary p-2 text-xs">
      <span className="text-text-label">Command </span>
      <span className="font-mono text-accent-data">{formatHomeLightsCommand(envelope.command)}</span>
      <span className="ml-2 font-mono text-text-muted">id {commandId(envelope.commandId)}</span>
    </div>
  );
}

function isRx(data: HomeLightsExpandedProps['data']): data is home_lights.IRxEnvelope {
  return data instanceof home_lights.RxEnvelope;
}

export default function HomeLightsExpanded({ data }: HomeLightsExpandedProps) {
  if (!isRx(data)) {
    return <CommandBox envelope={data} />;
  }

  const lamps = data.lamps ?? [];
  const presets = data.presets ?? [];
  const signal = data.signalType ?? null;
  const failed = signal !== null && FAILED_SIGNALS.has(signal);

  return (
    <div className="space-y-2 text-xs">
      <div className="flex flex-wrap items-center gap-3">
        <span className={data.serviceOnline ? 'text-accent-success' : 'text-accent-critical'}>
          {data.serviceOnline ? 'Service online' : 'Service offline'}
        </span>
        <span className={failed ? 'text-accent-warning' : 'text-accent-data'}>
          {homeLightsSignalLabel(signal)}
        </span>
        {data.serviceUrl && <span className="font-mono text-text-muted">{data.serviceUrl}</span>}
      </div>

      {data.error && (
        <div className="rounded bg-surface-primary px-2 py-1 text-accent-critical">{data.error}</div>
      )}

      {data.command && <CommandBox envelope={data.command} />}

      {lamps.length === 0 ? (
        <div className="text-text-muted">No lamps</div>
      ) : (
        <table className="w-full border-collapse">
          <thead>
            <tr className="text-left text-[10px] uppercase text-text-label">
              <th className="pb-1 pr-2 font-normal">Lamp</th>
              <th className="pb-1 pr-2 font-normal">Power</th>
              <th className="pb-1 pr-2 text-right font-normal">Brightness</th>
              <th className="pb-1 pr-2 text-right font-normal">Colour temp</th>
              <th className="pb-1 font-normal">Range</th>
            </tr>
          </thead>
          <tbody>
            {lamps.map((lamp) => <LampRow key={lamp.id ?? lamp.name} lamp={lamp} />)}
          </tbody>
        </table>
      )}

      {lamps.some((lamp) => lamp.error) && (
        <div className="space-y-0.5">
          {lamps.filter((lamp) => lamp.error).map((lamp) => (
            <div key={lamp.id ?? lamp.name} className="text-accent-critical">
              {lamp.name || lamp.id}: {lamp.error}
            </div>
          ))}
        </div>
      )}

      {presets.length > 0 && (
        <div className="text-text-muted">
          Presets:{' '}
          {presets.map((preset) => `${preset.name || preset.id} (${preset.brightness ?? 0} %, ${preset.ct ?? 0} K)`).join(', ')}
        </div>
      )}
    </div>
  );
}
