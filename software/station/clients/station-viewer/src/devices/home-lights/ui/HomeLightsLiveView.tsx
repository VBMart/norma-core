import { useEffect, useId, useRef, useState } from 'react';
import { home_lights } from '@/api/proto.js';
import DeviceMetricPill from '@/components/DeviceMetricPill';
import DeviceStatusBadge from '@/components/DeviceStatusBadge';
import DeviceWidgetShell from '@/components/DeviceWidgetShell';
import {
  HOME_LIGHTS_BRIGHTNESS_MAX,
  HOME_LIGHTS_BRIGHTNESS_MIN,
  homeLightsBrightnessCommand,
  homeLightsCtCommand,
  homeLightsPowerCommand,
  homeLightsPresetCommand,
  homeLightsSignalLabel,
  kelvinToCss,
  lampCtRange,
  sendHomeLightsCommand,
} from '../commands';

export interface HomeLightsLiveViewProps {
  rx?: home_lights.IRxEnvelope;
}

const BUTTON =
  'inline-flex h-7 items-center justify-center rounded border px-2 text-xs font-semibold transition-colors disabled:cursor-not-allowed disabled:opacity-50';

function send(command: home_lights.ICommand) {
  sendHomeLightsCommand(command).catch((error: unknown) => {
    console.error('Failed to send home lights command:', error);
  });
}

interface SliderProps {
  label: string;
  unit: string;
  min: number;
  max: number;
  step: number;
  value: number;
  /** Changes whenever a new state arrives, so a released slider follows the lamp again. */
  stateKey: string;
  disabled: boolean;
  swatch?: (value: number) => string;
  onCommit: (value: number) => void;
}

function Slider({ label, unit, min, max, step, value, stateKey, disabled, swatch, onCommit }: SliderProps) {
  const id = useId();
  const [draft, setDraft] = useState<number | null>(null);
  useEffect(() => setDraft(null), [stateKey]);
  const shown = draft ?? value;
  const commit = () => {
    if (draft !== null && draft !== value) {
      onCommit(draft);
    }
  };

  return (
    <div className="min-w-0">
      <div className="mb-0.5 flex items-center justify-between text-[10px] uppercase text-text-label">
        <label htmlFor={id}>{label}</label>
        <span className="flex items-center gap-1 font-mono text-xs normal-case text-text-primary">
          {swatch && (
            <span
              className="inline-block h-3 w-3 rounded-full border border-border-subtle"
              style={{ backgroundColor: swatch(shown) }}
              aria-hidden="true"
            />
          )}
          {shown}{unit}
        </span>
      </div>
      <input
        id={id}
        type="range"
        className="w-full"
        min={min}
        max={max}
        step={step}
        value={Math.min(max, Math.max(min, shown))}
        disabled={disabled}
        onChange={(event) => setDraft(event.currentTarget.valueAsNumber)}
        onPointerUp={commit}
        onKeyUp={commit}
        onBlur={commit}
      />
    </div>
  );
}

interface LampControlsProps {
  lamp: home_lights.ILamp;
  presets: home_lights.IPreset[];
  stateKey: string;
  serviceOnline: boolean;
}

function LampControls({ lamp, presets, stateKey, serviceOnline }: LampControlsProps) {
  const lampId = lamp.id ?? '';
  const online = serviceOnline && !!lamp.online;
  const power = !!lamp.power;
  const range = lampCtRange(lamp);
  const brightness = lamp.brightness || HOME_LIGHTS_BRIGHTNESS_MIN;
  const ct = lamp.ct || range.min;
  const disabled = !lampId || !serviceOnline;

  return (
    <div className="rounded bg-surface-primary/70 px-2 py-1.5">
      <div className="mb-1.5 flex min-w-0 items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span
            className={`inline-block h-2 w-2 shrink-0 rounded-full ${online ? 'bg-accent-success' : 'bg-accent-critical'}`}
            title={online ? 'online' : 'offline'}
          />
          <span className="truncate text-xs font-semibold text-text-primary" title={lamp.name || lampId}>
            {lamp.name || lampId}
          </span>
          {lamp.room && <span className="truncate text-[10px] text-text-muted">{lamp.room}</span>}
        </div>
        <button
          type="button"
          disabled={disabled}
          aria-pressed={power}
          onClick={() => send(homeLightsPowerCommand(lampId, !power))}
          className={`${BUTTON} min-w-12 ${power
            ? 'border-accent-warning bg-accent-warning/20 text-accent-warning hover:bg-accent-warning/30'
            : 'border-border-subtle text-text-muted hover:bg-surface-tertiary'}`}
        >
          {power ? 'On' : 'Off'}
        </button>
      </div>

      <div className="grid grid-cols-1 gap-1.5">
        <Slider
          label="Brightness"
          unit="%"
          min={HOME_LIGHTS_BRIGHTNESS_MIN}
          max={HOME_LIGHTS_BRIGHTNESS_MAX}
          step={1}
          value={brightness}
          stateKey={stateKey}
          disabled={disabled}
          onCommit={(value) => send(homeLightsBrightnessCommand(lampId, value))}
        />
        <Slider
          label="Colour temperature"
          unit=" K"
          min={range.min}
          max={range.max}
          step={50}
          value={ct}
          stateKey={stateKey}
          disabled={disabled}
          swatch={kelvinToCss}
          onCommit={(value) => send(homeLightsCtCommand(lampId, value, range))}
        />
      </div>

      {presets.length > 0 && (
        <div className="mt-1.5 flex flex-wrap gap-1">
          {presets.map((preset) => (
            <button
              key={preset.id ?? preset.name}
              type="button"
              disabled={disabled || !preset.id}
              title={`${preset.brightness ?? 0}% · ${preset.ct ?? 0} K`}
              onClick={() => send(homeLightsPresetCommand(lampId, preset.id ?? ''))}
              className={`${BUTTON} border-border-subtle text-text-secondary hover:bg-surface-tertiary`}
            >
              {preset.name || preset.id}
            </button>
          ))}
        </div>
      )}

      {lamp.error && (
        <div className="mt-1 truncate text-[11px] text-accent-critical" title={lamp.error}>
          {lamp.error}
        </div>
      )}
    </div>
  );
}

function HomeLightsLiveView({ rx }: HomeLightsLiveViewProps) {
  const lamps = rx?.lamps ?? [];
  const presets = rx?.presets ?? [];
  const serviceOnline = !!rx?.serviceOnline;
  const signal = rx?.signalType ?? null;
  // A command echo still carries the old lamp state: keep a released slider where
  // it was until the reply (or a poll) arrives.
  const stateKeyRef = useRef('');
  if (signal !== home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND) {
    stateKeyRef.current = `${rx?.monotonicStampNs?.toString() ?? ''}:${signal ?? ''}`;
  }
  const stateKey = stateKeyRef.current;
  const failed = signal === home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_FAILED
    || signal === home_lights.HomeLightsSignalType.HOME_LIGHTS_COMMAND_REJECTED
    || signal === home_lights.HomeLightsSignalType.HOME_LIGHTS_SERVICE_ERROR;

  return (
    <DeviceWidgetShell
      title="Home Lights"
      subtitle={rx?.serviceUrl || '--'}
      error={rx?.error || null}
    >
      <div className="mb-1.5 flex items-center gap-1.5">
        <DeviceStatusBadge tone={serviceOnline ? 'success' : 'critical'}>
          {serviceOnline ? 'service online' : 'service offline'}
        </DeviceStatusBadge>
        <DeviceMetricPill
          label="Last"
          value={homeLightsSignalLabel(signal)}
          tone={failed ? 'text-accent-warning' : 'text-accent-data'}
        />
      </div>
      {lamps.length === 0 ? (
        <div className="text-xs text-text-muted">No lamps</div>
      ) : (
        <div className="grid grid-cols-1 gap-1.5">
          {lamps.map((lamp) => (
            <LampControls
              key={lamp.id ?? lamp.name}
              lamp={lamp}
              presets={presets}
              stateKey={stateKey}
              serviceOnline={serviceOnline}
            />
          ))}
        </div>
      )}
    </DeviceWidgetShell>
  );
}

export default HomeLightsLiveView;
