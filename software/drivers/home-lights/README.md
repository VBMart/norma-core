# Home lights

Station driver for lamps behind a home lights service: a small HTTP service
that lists lamps with their live state and changes power, brightness (1-100 %)
and colour temperature (Kelvin), plus named presets.

## Configuration

```yaml
drivers:
  home-lights:
    enabled: true
    url: http://192.168.0.200:8012   # plain http only
    poll-interval: 15s               # default 15s, at least 1s
```

## How it works

- Every `poll-interval` the driver reads `GET /api/lamps` and `GET /api/presets`.
  It writes an `RxEnvelope` (`HOME_LIGHTS_STATE`) to `home-lights/rx` only when
  the result differs from the last known state. A failed poll writes
  `HOME_LIGHTS_SERVICE_ERROR` once per distinct error and keeps the last known
  lamps.
- Commands arrive on the station `commands` queue as
  `STC_HOME_LIGHTS_COMMAND` (`home_lights.Command`): either `set` (power
  on/off/toggle, brightness, colour temperature; 0 = keep) or `preset`.
  Each command is recorded in `home-lights/tx` and echoed as
  `HOME_LIGHTS_COMMAND`, then sent to the service. The reply's lamp state is
  written at once with `HOME_LIGHTS_COMMAND_SUCCESS` (or `..._FAILED` /
  `..._REJECTED` with the reason), and the lamps are read again one second
  later. The poll interval starts over from that read.
- Every `RxEnvelope` carries all lamps and presets, so the newest entry is enough
  to show the lamps at any moment of a recording.
