#![no_std]
#![no_main]
extern crate alloc;

mod ble;
mod key;

use alloc::vec::Vec;
use core::panic::PanicInfo;
use embassy_sync::once_lock::OnceLock;
use esp_hal::{
    riscv::_export::critical_section,
    clock::CpuClock,
    gpio::Pull,
    gpio::OutputConfig,
    gpio::Output,
    gpio::Level,
    gpio::Io,
    gpio::InputConfig,
    gpio::Input,
    gpio::Event,
    handler,
    riscv,
    interrupt::software::SoftwareInterruptControl
};
use esp_println::println;
use esp_radio::ble::controller::BleConnector;
use trouble_host::prelude::*;
use embassy_futures::join::join;
use esp_hal::rng::Rng;
use crate::key::{ButtonMap, ButtonState, BUTTON_MAP, INTERRUPT_NOTIFIER};

esp_bootloader_esp_idf::esp_app_desc!();

#[handler]
fn interrupt_handler() {
    if let Some(button) = critical_section::with(|cs| BUTTON_MAP.borrow_ref(cs)
        .as_ref()
        .and_then(|btn| btn.get_interrupt_source().map(|(code, input)| match input.is_high() {
            true => ButtonState::Up(code),
            false => ButtonState::Down(code),
        }))) {
        if INTERRUPT_NOTIFIER.try_send(button).is_err() {
            INTERRUPT_NOTIFIER.try_receive().ok();
            INTERRUPT_NOTIFIER.try_send(button).ok();
        }
    }

    unsafe {
        (*esp_hal::peripherals::GPIO::PTR).status_w1tc().write(|w| w.bits(1 << 9));
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    critical_section::with(|cs| {
        println!("Panic! {:?}", info);
        loop {
            riscv::asm::wfi();
        }
    })
}

#[esp_rtos::main]
async fn main(spawner: embassy_executor::Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    let mut io = Io::new(peripherals.IO_MUX);
    io.set_interrupt_handler(interrupt_handler);

    esp_alloc::heap_allocator!(size: 72 * 1024);

    let sw = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    let timg0 = esp_hal::timer::timg::TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, sw.software_interrupt0);

    let radio_init = esp_radio::init().expect("Failed to initialize Wi-Fi/BLE controller");

    let rng = esp_hal::rng::TrngSource::new(peripherals.RNG, peripherals.ADC1);
    let rng = esp_hal::rng::Trng::try_new()
        .expect("Failed to instantiate RNG");

    let mut led = Output::new(peripherals.GPIO8, Level::High, OutputConfig::default().with_pull(Pull::Up));
    let mut button = Input::new(peripherals.GPIO9, InputConfig::default().with_pull(Pull::Up));
    button.listen(Event::AnyEdge);

    ButtonMap::init(alloc::vec![
        (0x04, button)
    ]);

    let connector = BleConnector::new(&radio_init, peripherals.BT, Default::default())
        .expect("Failed to initialize ble connector");

    let ble_controller = ExternalController::<_, 20>::new(connector);
    join(key::read_keys(), ble::run(ble_controller, rng)).await.1
        .expect("Failed to start BLE stack");

    loop {
        riscv::asm::wfi();
    }
}