#![no_std]
#![no_main]

use esp_hal::delay::Delay;
use esp_hal::gpio::{DriveStrength, Level, Output, OutputConfig};

#[esp_hal::main]
fn main() -> ! {
    let config = esp_hal::Config::default();
    let peripherals = esp_hal::init(config);

    let mut led = Output::new(peripherals.GPIO2, Level::High, OutputConfig::default()
        .with_drive_strength(DriveStrength::_40mA));
    let delay = Delay::new();

    loop {
        led.toggle();
        delay.delay_millis(500);
    }
}