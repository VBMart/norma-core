//! Polls the home lights service and records the lamps; sends lamp commands from
//! the station commands queue to the service.
//!
//! A poll result is written only when it differs from the last known state, so a
//! quiet lamp costs nothing. After a command the lamps are read again
//! [`FOLLOW_UP_DELAY`] later, to catch a lamp that reports its new state late; the
//! regular poll interval then starts over from that read.

use crate::home_lights_proto::{
    ApplyPreset, Command, HomeLightsSignalType, Lamp, Preset, RxEnvelope, SetLamp, TxEnvelope,
};
use crate::service::{ServiceClient, ServiceUrl, is_valid_id};
use bytes::Bytes;
use log::{error, info, warn};
use normfs::{NormFS, QueueId};
use parking_lot::Mutex;
use prost::Message;
use station_iface::StationEngine;
use station_iface::iface_proto::{commands, drivers};
use station_iface::{Backpressure, SnapshotGate, try_enqueue_with};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

pub const RX_QUEUE_ID: &str = "home-lights/rx";
pub const TX_QUEUE_ID: &str = "home-lights/tx";
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(15);
pub const FOLLOW_UP_DELAY: Duration = Duration::from_secs(1);

/// The service's own limits for a change.
const BRIGHTNESS_MAX: u32 = 100;
const CT_MIN: u32 = 1700;
const CT_MAX: u32 = 6500;

type DriverResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug, Clone)]
pub struct HomeLightsDriverConfig {
    /// Plain-HTTP address of the service, e.g. `http://192.168.0.200:8012`.
    pub url: String,
    pub poll_interval: Duration,
}

pub struct HomeLightsDriver {
    _worker: JoinHandle<()>,
}

pub async fn start_home_lights_driver<T: StationEngine>(
    normfs: Arc<NormFS>,
    station_engine: Arc<T>,
    config: HomeLightsDriverConfig,
) -> DriverResult<Arc<HomeLightsDriver>> {
    let url = ServiceUrl::parse(&config.url)?;
    if config.poll_interval < FOLLOW_UP_DELAY {
        return Err(format!(
            "home-lights poll-interval must be at least {} s",
            FOLLOW_UP_DELAY.as_secs()
        )
        .into());
    }

    let rx_queue_id = normfs.resolve(RX_QUEUE_ID);
    let tx_queue_id = normfs.resolve(TX_QUEUE_ID);
    normfs.ensure_queue_exists_for_write(&rx_queue_id).await?;
    normfs.ensure_queue_exists_for_write(&tx_queue_id).await?;
    station_engine.register_queue(
        &rx_queue_id,
        drivers::QueueDataType::QdtHomeLightsRx,
        vec![],
    );
    station_engine.register_queue(
        &tx_queue_id,
        drivers::QueueDataType::QdtHomeLightsTx,
        vec![],
    );

    let recorder = Arc::new(Recorder {
        normfs: normfs.clone(),
        rx_queue_id,
        tx_queue_id,
        service_url: url.as_str().to_string(),
    });
    let known = Arc::new(Mutex::new(Known::default()));
    let (command_tx, command_rx) = mpsc::unbounded_channel();

    subscribe_commands(
        normfs,
        recorder.clone(),
        known.clone(),
        command_tx,
        station_engine.snapshot_gate(),
    )?;

    info!(
        "Started home lights driver for {} (poll every {} s)",
        url.as_str(),
        config.poll_interval.as_secs_f32()
    );
    let worker = tokio::spawn(run_worker(
        ServiceClient::new(url),
        recorder,
        known,
        command_rx,
        config.poll_interval,
    ));
    Ok(Arc::new(HomeLightsDriver { _worker: worker }))
}

/// What the station last learned from the service.
#[derive(Debug, Clone, Default, PartialEq)]
struct Known {
    service_online: bool,
    lamps: Vec<Lamp>,
    presets: Vec<Preset>,
    /// Last poll error, empty while the service answers.
    error: String,
}

impl Known {
    /// Takes in a poll result; returns what to record, if anything changed.
    fn apply_poll(
        &mut self,
        result: Result<(Vec<Lamp>, Vec<Preset>), String>,
        first: bool,
    ) -> Option<(HomeLightsSignalType, Option<String>)> {
        match result {
            Ok((lamps, presets)) => {
                let next = Known {
                    service_online: true,
                    lamps,
                    presets,
                    error: String::new(),
                };
                let changed = first || *self != next;
                *self = next;
                changed.then_some((HomeLightsSignalType::HomeLightsState, None))
            }
            Err(message) => {
                // Lamps keep their last known state; the same error is recorded once.
                let changed = first || self.service_online || self.error != message;
                self.service_online = false;
                self.error = message.clone();
                changed.then_some((HomeLightsSignalType::HomeLightsServiceError, Some(message)))
            }
        }
    }

    fn update_lamp(&mut self, lamp: Lamp) {
        match self.lamps.iter_mut().find(|known| known.id == lamp.id) {
            Some(known) => *known = lamp,
            None => self.lamps.push(lamp),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Set { lamp_id: String, set: SetLamp },
    Preset { lamp_id: String, preset_id: String },
}

fn validate_command(command: &Command) -> Result<Action, String> {
    if !is_valid_id(&command.lamp_id) {
        return Err(format!("invalid lamp id '{}'", command.lamp_id));
    }
    match (&command.set, &command.preset) {
        (Some(set), None) => {
            validate_set(set)?;
            Ok(Action::Set {
                lamp_id: command.lamp_id.clone(),
                set: set.clone(),
            })
        }
        (None, Some(ApplyPreset { preset_id })) => {
            if !is_valid_id(preset_id) {
                return Err(format!("invalid preset id '{preset_id}'"));
            }
            Ok(Action::Preset {
                lamp_id: command.lamp_id.clone(),
                preset_id: preset_id.clone(),
            })
        }
        _ => Err("expected exactly one of set or preset".to_string()),
    }
}

fn validate_set(set: &SetLamp) -> Result<(), String> {
    if crate::home_lights_proto::PowerChange::try_from(set.power).is_err() {
        return Err(format!("unknown power change {}", set.power));
    }
    if set.power == 0 && set.brightness == 0 && set.ct == 0 {
        return Err("set changes nothing".to_string());
    }
    if set.brightness > BRIGHTNESS_MAX {
        return Err(format!(
            "brightness {} is outside 1-{BRIGHTNESS_MAX} %",
            set.brightness
        ));
    }
    if set.ct != 0 && !(CT_MIN..=CT_MAX).contains(&set.ct) {
        return Err(format!("ct {} K is outside {CT_MIN}-{CT_MAX} K", set.ct));
    }
    Ok(())
}

struct Recorder {
    normfs: Arc<NormFS>,
    rx_queue_id: QueueId,
    tx_queue_id: QueueId,
    service_url: String,
}

impl Recorder {
    // Runs inside the commands subscriber callback too, so it must not block.
    fn tx(&self, envelope: &TxEnvelope) {
        let data = Bytes::from(envelope.encode_to_vec());
        if let Err(error) =
            try_enqueue_with(&self.normfs, &self.tx_queue_id, data, Backpressure::Keep)
        {
            error!("Failed to publish home lights TX envelope: {}", error);
        }
    }

    fn rx(
        &self,
        signal_type: HomeLightsSignalType,
        known: &Known,
        command: Option<TxEnvelope>,
        error_message: Option<String>,
    ) {
        let envelope = RxEnvelope {
            monotonic_stamp_ns: normfs_time::monotonic_stamp_ns(),
            local_stamp_ns: normfs_time::local_stamp_ns(),
            app_start_id: normfs_time::app_start_id(),
            signal_type: signal_type as i32,
            service_url: self.service_url.clone(),
            service_online: known.service_online,
            lamps: known.lamps.clone(),
            presets: known.presets.clone(),
            command,
            error: error_message.unwrap_or_default(),
        };
        let data = Bytes::from(envelope.encode_to_vec());
        if let Err(error) =
            try_enqueue_with(&self.normfs, &self.rx_queue_id, data, Backpressure::Keep)
        {
            error!("Failed to publish home lights RX envelope: {}", error);
        }
    }
}

fn subscribe_commands(
    normfs: Arc<NormFS>,
    recorder: Arc<Recorder>,
    known: Arc<Mutex<Known>>,
    worker: mpsc::UnboundedSender<(TxEnvelope, Action)>,
    snapshot_gate: SnapshotGate,
) -> Result<(), normfs::Error> {
    let commands_queue_id = normfs.resolve(station_iface::COMMANDS_QUEUE_ID);
    normfs.subscribe(
        &commands_queue_id,
        Box::new(move |entries: &[(normfs::UintN, Bytes)]| {
            for (_, data) in entries {
                let pack = match commands::StationCommandsPack::decode(data.as_ref()) {
                    Ok(pack) => pack,
                    Err(error) => {
                        error!("Failed to decode StationCommandsPack: {}", error);
                        continue;
                    }
                };

                for command in &pack.commands {
                    if command.r#type() != drivers::StationCommandType::StcHomeLightsCommand {
                        continue;
                    }
                    let decoded = match Command::decode(command.body.as_ref()) {
                        Ok(command) => command,
                        Err(error) => {
                            error!("Failed to decode home lights command: {}", error);
                            continue;
                        }
                    };

                    // The TX record and its echo go out as one snapshot.
                    let hold = snapshot_gate.hold();
                    let envelope = TxEnvelope {
                        monotonic_stamp_ns: normfs_time::monotonic_stamp_ns(),
                        local_stamp_ns: normfs_time::local_stamp_ns(),
                        app_start_id: normfs_time::app_start_id(),
                        command_id: command.command_id.clone(),
                        command: Some(decoded.clone()),
                    };
                    recorder.tx(&envelope);
                    let snapshot = known.lock().clone();
                    recorder.rx(
                        HomeLightsSignalType::HomeLightsCommand,
                        &snapshot,
                        Some(envelope.clone()),
                        None,
                    );
                    drop(hold);

                    match validate_command(&decoded) {
                        Ok(action) => {
                            if worker.send((envelope, action)).is_err() {
                                warn!("Home lights worker stopped; command dropped");
                            }
                        }
                        Err(message) => {
                            warn!("Rejected home lights command: {}", message);
                            recorder.rx(
                                HomeLightsSignalType::HomeLightsCommandRejected,
                                &snapshot,
                                Some(envelope),
                                Some(message),
                            );
                        }
                    }
                }
            }
            true
        }),
    )?;
    Ok(())
}

async fn run_worker(
    client: ServiceClient,
    recorder: Arc<Recorder>,
    known: Arc<Mutex<Known>>,
    mut commands: mpsc::UnboundedReceiver<(TxEnvelope, Action)>,
    poll_interval: Duration,
) {
    let mut first = true;
    let mut next_poll = Instant::now();
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => {
                let Some((envelope, action)) = command else {
                    break;
                };
                run_command(&client, &recorder, &known, envelope, action).await;
                next_poll = Instant::now() + FOLLOW_UP_DELAY;
            }
            _ = sleep_until(next_poll) => {
                poll(&client, &recorder, &known, first).await;
                first = false;
                next_poll = Instant::now() + poll_interval;
            }
        }
    }
}

async fn poll(client: &ServiceClient, recorder: &Recorder, known: &Mutex<Known>, first: bool) {
    let result = match client.lamps().await {
        Ok(lamps) => client.presets().await.map(|presets| (lamps, presets)),
        Err(error) => Err(error),
    };
    if let Err(message) = &result {
        warn!(
            "Home lights poll of {} failed: {}",
            client.url().as_str(),
            message
        );
    }

    let mut known = known.lock();
    if let Some((signal, message)) = known.apply_poll(result, first) {
        recorder.rx(signal, &known, None, message);
    }
}

async fn run_command(
    client: &ServiceClient,
    recorder: &Recorder,
    known: &Mutex<Known>,
    envelope: TxEnvelope,
    action: Action,
) {
    let result = match &action {
        Action::Set { lamp_id, set } => client.set_lamp(lamp_id, set).await,
        Action::Preset { lamp_id, preset_id } => client.apply_preset(lamp_id, preset_id).await,
    };

    let mut known = known.lock();
    match result {
        Ok(lamp) => {
            if let Some(lamp) = lamp {
                known.update_lamp(lamp);
            }
            recorder.rx(
                HomeLightsSignalType::HomeLightsCommandSuccess,
                &known,
                Some(envelope),
                None,
            );
        }
        Err(message) => {
            warn!("Home lights command {:?} failed: {}", action, message);
            recorder.rx(
                HomeLightsSignalType::HomeLightsCommandFailed,
                &known,
                Some(envelope),
                Some(message),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home_lights_proto::PowerChange;

    fn lamp(id: &str, power: bool) -> Lamp {
        Lamp {
            id: id.into(),
            online: true,
            power,
            brightness: 50,
            ct: 3000,
            ..Default::default()
        }
    }

    fn set(power: PowerChange, brightness: u32, ct: u32) -> Command {
        Command {
            lamp_id: "desk".into(),
            set: Some(SetLamp {
                power: power as i32,
                brightness,
                ct,
            }),
            preset: None,
        }
    }

    #[test]
    fn first_poll_is_always_recorded() {
        let mut known = Known::default();
        let signal = known.apply_poll(Ok((vec![lamp("desk", false)], vec![])), true);
        assert_eq!(signal, Some((HomeLightsSignalType::HomeLightsState, None)));
        assert!(known.service_online);
    }

    #[test]
    fn unchanged_poll_is_not_recorded() {
        let mut known = Known::default();
        known.apply_poll(Ok((vec![lamp("desk", false)], vec![])), true);
        assert_eq!(
            known.apply_poll(Ok((vec![lamp("desk", false)], vec![])), false),
            None
        );
        assert_eq!(
            known.apply_poll(Ok((vec![lamp("desk", true)], vec![])), false),
            Some((HomeLightsSignalType::HomeLightsState, None))
        );
    }

    #[test]
    fn the_same_service_error_is_recorded_once_and_lamps_are_kept() {
        let mut known = Known::default();
        known.apply_poll(Ok((vec![lamp("desk", true)], vec![])), true);
        let error = || Err::<(Vec<Lamp>, Vec<Preset>), _>("down".to_string());
        assert_eq!(
            known.apply_poll(error(), false),
            Some((
                HomeLightsSignalType::HomeLightsServiceError,
                Some("down".to_string())
            ))
        );
        assert_eq!(known.apply_poll(error(), false), None);
        assert!(!known.service_online);
        assert_eq!(known.lamps, vec![lamp("desk", true)]);
        // Back online with the same lamps is still a change.
        assert!(
            known
                .apply_poll(Ok((vec![lamp("desk", true)], vec![])), false)
                .is_some()
        );
    }

    #[test]
    fn command_reply_replaces_the_lamp() {
        let mut known = Known::default();
        known.apply_poll(
            Ok((vec![lamp("desk", false), lamp("floor", false)], vec![])),
            true,
        );
        known.update_lamp(lamp("desk", true));
        assert_eq!(known.lamps, vec![lamp("desk", true), lamp("floor", false)]);
        known.update_lamp(lamp("new", true));
        assert_eq!(known.lamps.len(), 3);
    }

    #[test]
    fn accepts_valid_commands() {
        assert!(validate_command(&set(PowerChange::Toggle, 0, 0)).is_ok());
        assert!(validate_command(&set(PowerChange::Keep, 1, 0)).is_ok());
        assert!(validate_command(&set(PowerChange::Keep, 0, 6500)).is_ok());
        let preset = Command {
            lamp_id: "desk".into(),
            set: None,
            preset: Some(ApplyPreset {
                preset_id: "night".into(),
            }),
        };
        assert_eq!(
            validate_command(&preset),
            Ok(Action::Preset {
                lamp_id: "desk".into(),
                preset_id: "night".into()
            })
        );
    }

    #[test]
    fn rejects_bad_commands() {
        assert!(validate_command(&set(PowerChange::Keep, 0, 0)).is_err());
        assert!(validate_command(&set(PowerChange::Keep, 101, 0)).is_err());
        assert!(validate_command(&set(PowerChange::Keep, 0, 1000)).is_err());
        assert!(validate_command(&set(PowerChange::Keep, 0, 7000)).is_err());

        let mut bad_power = set(PowerChange::On, 0, 0);
        bad_power.set.as_mut().unwrap().power = 9;
        assert!(validate_command(&bad_power).is_err());

        let mut bad_lamp = set(PowerChange::On, 0, 0);
        bad_lamp.lamp_id = "../health".into();
        assert!(validate_command(&bad_lamp).is_err());

        let both = Command {
            preset: Some(ApplyPreset {
                preset_id: "night".into(),
            }),
            ..set(PowerChange::On, 0, 0)
        };
        assert!(validate_command(&both).is_err());
        let neither = Command {
            lamp_id: "desk".into(),
            ..Default::default()
        };
        assert!(validate_command(&neither).is_err());
    }
}
