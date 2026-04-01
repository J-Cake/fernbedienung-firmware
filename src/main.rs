#![no_std]
#![no_main]

use core::panic::PanicInfo;
use esp_hal::delay::Delay;
use esp_hal::gpio::DriveStrength;
use esp_hal::gpio::Level;
use esp_hal::gpio::Output;
use esp_hal::gpio::OutputConfig;
use esp_hal::peripherals::LPWR;
use esp_hal::riscv;
use esp_hal::rtc_cntl::Rtc;
use esp_hal::rtc_cntl::sleep::TimerWakeupSource;
use esp_hal::time::{Duration, Instant};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

/// Der Panic-Handler ist eine Hardware-hinterlegte Funktion (eher Subroutine), die der Prozessor aufruft, wenn ein Panic (Notfallzustand) zustande kommt.
/// Dessen Adresse ist in einem ROM oder in der Binärdatei hinterlegt und verändert sich im Laufe des Programms nicht.
///
/// Es dient den Zweck, z. B. Fehlerinformationen zugänglich zu machen, oder den Prozessor herunterzufahren.
/// In unserem Fall ist das nicht notwendig, und wir "behandeln" den Notfall, indem wir einfach die CPU in einen Ruhezustand versetzen und dort bleiben.
#[inline(never)]
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        // *Wait for Interrupt* versetzt die CPU in einen Ruhezustand bis eine Unterbrechung (Interrupt) passiert.
        riscv::asm::wfi();
    }
}

#[esp_hal::main]
fn main() -> ! {
    // Initialisierung liest die verfügbaren Peripheriegeräte und bereitet sie vor
    let config = esp_hal::Config::default();
    let peripherals = esp_hal::init(config);

    // Ein GPIO Pin (General-Purpose Input/Output) muss in den richtigen Modus gesetzt werden.
    // In diesem Fall ist das LED auf der Entwicklungsplatine auf GPIO 8 und muss in den Ausgabemodus gesetzt werden.
    // Gleichzeitig geben wir es dem Standardwert HOCH (an)
    let mut led = Output::new(peripherals.GPIO8, Level::High, OutputConfig::default().with_drive_strength(DriveStrength::_40mA));
    let delay = Delay::new();

    let freq = 240;
    let period = Duration::from_micros(1_000_000 / freq);

    let mut duty = 0.1f32;
    let mut loops = 0u64;

    loop {
        let on = (period.as_micros() as f32 * duty) as u32;
        let off = (period.as_micros() as f32 * (1.0 - duty)) as u32;

        led.set_low();
        delay.delay_micros(on);
        led.set_high();
        delay.delay_micros(off);

        loops = (loops + 1) % u64::MAX;
        duty = ((((loops % freq) as f32 / freq as f32) - 0.5) * 2.0).abs();
    }
}
