#![no_std]
#![no_main]
extern crate alloc;

mod ble;

use core::panic::PanicInfo;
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
    main,
    riscv,
    interrupt::software::SoftwareInterruptControl
};
use esp_println::println;
use esp_radio::ble::controller::BleConnector;
use trouble_host::prelude::*;

esp_bootloader_esp_idf::esp_app_desc!();

#[handler]
fn interrupt_handler() {
    println!("Interrupt!");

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

    let mut led = Output::new(peripherals.GPIO8, Level::High, OutputConfig::default().with_pull(Pull::Up));
    let mut button = Input::new(peripherals.GPIO9, InputConfig::default().with_pull(Pull::Up));
    button.listen(Event::RisingEdge);

    let connector = BleConnector::new(&radio_init, peripherals.BT, Default::default())
        .expect("Failed to initialize ble connector");

    let ble_controller = ExternalController::<_, 20>::new(connector);
    ble::run(ble_controller).await
        .expect("Failed to start BLE stack");

    loop {
        embassy_time::Timer::after_millis(150).await;
        led.toggle();
    }
}