#![no_std]
#![no_main]

use core::cell::{LazyCell, OnceCell, RefCell};
use core::panic::PanicInfo;
use esp_hal::delay::Delay;
use esp_hal::gpio::{DriveMode, DriveStrength, Event, Input, InputConfig, Io, Pull};
use esp_hal::gpio::Level;
use esp_hal::gpio::Output;
use esp_hal::gpio::OutputConfig;
use esp_hal::interrupt::Priority::Priority1;
use esp_hal::{handler, riscv};
use esp_hal::interrupt::software::SoftwareInterruptControl;
// For LEDC
use esp_hal::ledc::channel::ChannelIFace;
use esp_hal::ledc::timer::TimerIFace;
use esp_hal::ledc::{LSGlobalClkSource, Ledc, LowSpeed, channel, timer};
use esp_hal::riscv::_export::critical_section;
use esp_hal::riscv::_export::critical_section::Mutex;
use esp_hal::time::Rate;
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

static LED: Mutex<RefCell<Option<Output>>> = Mutex::new(RefCell::new(None));

#[handler]
fn interrupt_handler() {
    critical_section::with(|cs| {
        LED.borrow(cs)
            .borrow_mut()
            .as_mut()
            .expect("LED was not properly initialised")
            .toggle();
    });

    unsafe {
        (*esp_hal::peripherals::GPIO::PTR).status_w1tc().write(|w| w.bits(1 << 9));
    }
}

#[esp_hal::main]
fn main() -> ! {
    // Initialisierung liest die verfügbaren Peripheriegeräte und bereitet sie vor
    let config = esp_hal::Config::default();
    let peripherals = esp_hal::init(config);

    let mut io = Io::new(peripherals.IO_MUX);
    io.set_interrupt_handler(interrupt_handler);

    // Ein GPIO Pin (General-Purpose Input/Output) muss in den richtigen Modus gesetzt werden.
    // In diesem Fall ist die LED auf der Entwicklungsplatine auf GPIO 8 und muss in den Ausgabemodus gesetzt werden.
    // Gleichzeitig geben wir es dem Standardwert HOCH (an)
    let mut button = Input::new(peripherals.GPIO9, InputConfig::default()
        .with_pull(Pull::Up));

    critical_section::with(|cs| {
        LED.borrow(cs).replace(Some(Output::new(peripherals.GPIO8, Level::High, OutputConfig::default().with_drive_strength(DriveStrength::_40mA))));
    });

    button.listen(Event::FallingEdge);

    if let Err(err) = esp_hal::interrupt::enable(esp_hal::peripherals::Interrupt::GPIO, Priority1) {
        println!("Error: {err:?}");
    }

    loop {
        riscv::asm::wfi();
    }
}
