pub mod home_lights_proto {
    include!("proto/home_lights.rs");
}

mod driver;
mod service;

pub use driver::{
    DEFAULT_POLL_INTERVAL, FOLLOW_UP_DELAY, HomeLightsDriver, HomeLightsDriverConfig, RX_QUEUE_ID,
    TX_QUEUE_ID, start_home_lights_driver,
};
