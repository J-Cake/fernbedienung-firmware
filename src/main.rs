#![no_std]
#![no_main]
extern crate alloc;

mod ble;
mod config;
mod key;
pub mod storage;

use crate::{
    key::BUTTON_MAP,
    key::ButtonState,
    key::ButtonMap,
    key::INTERRUPT_NOTIFIER
};
use alloc::format;
use core::{
    ops::Deref,
    ops::DerefMut,
    panic::PanicInfo
};
use embassy_embedded_hal::adapter::BlockingAsync;
use embassy_futures::join::{join, join3};
use embassy_time::Duration;
use esp_bootloader_esp_idf::{
    partitions::DataPartitionSubType,
    partitions::FlashRegion,
    partitions::PartitionType
};
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{DriveMode, Event};
use esp_hal::gpio::Input;
use esp_hal::gpio::InputConfig;
use esp_hal::gpio::Io;
use esp_hal::gpio::Level;
use esp_hal::gpio::Output;
use esp_hal::gpio::OutputConfig;
use esp_hal::gpio::Pull;
use esp_hal::handler;
use esp_hal::interrupt::software::SoftwareInterruptControl;
use esp_hal::riscv;
use esp_hal::riscv::_export::critical_section;
use esp_println::println;
use esp_radio::ble::controller::BleConnector;
use esp_storage::FlashStorage;
use sequential_storage::{
    cache::NoCache,
    map::MapConfig,
    map::MapStorage
};
use trouble_host::{
    prelude,
    prelude::*
};

esp_bootloader_esp_idf::esp_app_desc!();

/// Diese Funktion wird ausgeführt, wenn das System eine Unterbrechung erlebt.
/// Sie muss unbedingt so wenig wie möglich machen.
#[handler]
fn interrupt_handler() {
    // Da sie so wenig tun darf, lesen wir die gedrückten Knöpfe aus und schicken sie zur Verarbeitung an eine Asynchrone Aufgabe weiter. [`key::read_keys`](./key.rs#L50)
    if let Some(button) = critical_section::with(|cs| {
        BUTTON_MAP.borrow_ref(cs).as_ref().and_then(|btn| {
            btn.get_interrupt_source().map(|(code, input)| match input.is_high() {
                true => ButtonState::Up(code),
                false => ButtonState::Down(code),
            })
        })
    }) {
        if INTERRUPT_NOTIFIER.try_send(button).is_err() {
            INTERRUPT_NOTIFIER.try_receive().ok();
            INTERRUPT_NOTIFIER.try_send(button).ok();
        }
    }

    // Leere das Interruptregister. Sonst würde beim Nächsten Takt die Unterbrechungsfunktion nochmal laufen.
    unsafe {
        (*esp_hal::peripherals::GPIO::PTR)
            .status_w1tc()
            .write(|w| w.bits(1 << 9));
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // critical_section::with(|_| {
        println!("Panic! {:?}", info);
        loop {
            riscv::asm::wfi();
        }
    // })
}

const PARTITION_NAME: &str = env!("NVS_PARTITION_NAME");

/// Einstiegspunkt
///
/// In einem Betriebssystem übernimmt der Kern des Systems das Laden und Starten von Programmen.
/// Wir laufen aber auf bare-metal wo kein Betriebssystem uns helfen kann.
/// Rust muss auch informiert werden, dass wir unseren eigenen Eintrittspunkt definieren wollen und das Program selber antreiben werden.
///
/// Das `esp_rtos` Paket ist eine Asynchrone Laufzeit die es ermöglicht Hardwaretimer des ESPs zu benutzen, um Aufgaben zu unterbrechen und zu wechseln.
/// Das hat den schönen Vorteil, dass wir Rust's ´async´ System nutzen können und nicht mit Threads arbeiten zu müssen.
/// Wir haben ja kein Betriebssystem, welches uns Threads zur Verfügung stellen kann.
/// Außerdem hat der ESP32C3 bloß einen Kern und wahre Parallele Arbeit ist sowieso unmöglich.
///
/// Diese Funktion "bootstrappt" also die Hardware. Unter Anderem passiert hier folgendes:
/// 1. Lese die verfügbare Hardware aus
/// 2. Schaue, dass alles richtig gestartet ist
/// 3. Bereite RAM vor und erstelle Strukturen für spätere Arbeit.
/// 4. Fahre die Radios hoch
/// 5. Lese die Partitionstabelle aus, damit wir wissen wo wir sicher speichern können, ohne unser eigenes Programm zu überschreiben.
/// (Ja wirklich. Wir haben kein Betriebssystem das uns sagen kann, "nein das darfst du nicht".
/// Wir haben absolute Vollmacht über das System, und entsprechend viele Möglichkeiten sachen Kaputt zu machen.
/// Es herrscht absolute Vorsicht!)
/// 6. Starte das Bluetooth System
use esp_hal::ledc::channel::{ChannelHW, ChannelIFace};
use esp_hal::ledc::LowSpeed;
use esp_hal::ledc::timer::TimerIFace;
use esp_hal::peripherals::LEDC;
use esp_hal::time::Rate;

#[esp_rtos::main]
async fn main(spawner: embassy_executor::Spawner) -> ! {
    // Setze die CPU auf geringe Taktfrequenz. Wir brauchen nicht viel
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::default());
    let peripherals = esp_hal::init(config);
    let mut io = Io::new(peripherals.IO_MUX);

    // Sage der CPU wo sie hinspringen muss wenn eine Unterbrechung durch Hardware passiert.
    io.set_interrupt_handler(interrupt_handler);

    // 72KB Heapspeicher (gar nicht mal Stack) ist absolut überflüssig, aber wir haben es ja, warum nicht
    esp_alloc::heap_allocator!(size: 72 * 1024);

    // Timer für das RTOS (Realtime Operating System) initialisieren.
    // Es heißt so weil es uns ermöglicht das System zu betreieben, nicht weil es ein wahres Betriebssystem ist.
    // Allerdings gab es von Espressif ein RTOS auf Basis von FreeRTOS, welches aber unnötig viele Ressourcen aufwändet und nicht für unsere Zwecke geeignet ist.
    // Aber die Bibliothek stellt uns nützliche Funktionen bereit.
    let sw = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    let timg0 = esp_hal::timer::timg::TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, sw.software_interrupt0);

    // Initialisiere die Radios
    let radio_init = esp_radio::init().expect("Failed to initialize Wi-Fi/BLE controller");

    // Zufallszahlen sind für Verschlüsselung extrem wichtig.
    // Der ESP32-C3 hat Hardware-basierte Zufallsgeneratoren die sich für Kryptographie eigenen.
    // Die werden hier gestartet.
    let rng = esp_hal::rng::TrngSource::new(peripherals.RNG, peripherals.ADC1);
    let rng = esp_hal::rng::Trng::try_new().expect("Failed to instantiate RNG");

    // Partitionstabelle auslesen
    let mut partition_table = [0u8; 256];
    let mut storage = FlashStorage::new(peripherals.FLASH);
    let partition_table = esp_bootloader_esp_idf::partitions::read_partition_table(&mut storage, &mut partition_table)
        .expect("Failed to read partition table");

    // Suche die Partition die wir für Konfig und Bluetooth Profile benutzen können.
    // Wichtig ist dabei zu beachten, dass es verschiedene Arten von Partitionen gibt.
    // Wir dürfen ausschließlich NVS (Non-Volatile Storage) Partitionen verwenden, da der Softwaretreiber Abnutzungsverteilung auf NVS Basis ermöglicht.
    // Aber wir können auch weiter beschränken, welche Partition wir verwenden möchten.
    // Dazu muss die Umgebungsvariable `NVS_PARTITION_NAME` beim Kompilierprozess gesetzt sein.
    let nvs = partition_table
        .iter()
        .find(|part| part.partition_type() == PartitionType::Data(DataPartitionSubType::Nvs) && part.label_as_str().eq_ignore_ascii_case(PARTITION_NAME))
        .expect(format!("Partition {} not found", PARTITION_NAME).as_str());

    // Initialisere unseren Schlüssel/Wert Speichersystem mit Abnutzungsverteilung
    let mut map = MapStorage::new(BlockingAsync::new(nvs.as_embedded_storage(&mut storage)), MapConfig::new(0..nvs.len()), NoCache::new());

    // `LED` (GPIO8) Konfigurieren
    let mut led = Output::new(peripherals.GPIO8, Level::High, OutputConfig::default().with_pull(Pull::Up));
    let mut ledc = esp_hal::ledc::Ledc::new(peripherals.LEDC);

    // `BOOT` Button auf der Entwicklungsplatine in Eingabemodus setzten und beim Drücken eine Unterbrechung auslösen lassen.
    let mut button = Input::new(peripherals.GPIO9, InputConfig::default().with_pull(Pull::Up));
    button.listen(Event::AnyEdge);

    ButtonMap::init(alloc::vec![(0x04, button)]);

    // Die verschiedenen Schichten des Bluetoothsystems agieren mit verschiedenen Abstraktionsebenen.
    // Die `BleConnector` Struktur übersetzt diese für uns
    let connector = BleConnector::new(&radio_init, peripherals.BT, Default::default())
        .expect("Failed to initialize ble connector");

    // Das gleiche für die nächste Schicht
    let ble_controller = ExternalController::<_, 20>::new(connector);

    // Starte das Bluetoothsystem und lausche Knopfdrücke gleichzeitig ab
    join3(key::read_keys(), ble::run(ble_controller, rng, &mut map), begin_ready_indicator(&mut ledc, &mut led))
        .await.1.expect("Failed to start BLE stack");

    loop {
        riscv::asm::wfi();
    }
}

async fn begin_ready_indicator(ledc: &mut esp_hal::ledc::Ledc<'_>, led: &mut Output<'_>) {
    use esp_hal::ledc::channel;
    use esp_hal::ledc::timer;
    use esp_hal::ledc::LowSpeed;

    ledc.set_global_slow_clock(esp_hal::ledc::LSGlobalClkSource::APBClk);
    let mut lstimer0 = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    lstimer0
        .configure(timer::config::Config {
            duty: timer::config::Duty::Duty5Bit,
            clock_source: timer::LSClockSource::APBClk,
            frequency: Rate::from_khz(24),
        })
        .unwrap();

    let mut channel0 = ledc.channel(channel::Number::Channel0, led);
    channel0
        .configure(channel::config::Config {
            timer: &lstimer0,
            duty_pct: 10,
            drive_mode: DriveMode::PushPull,
        })
        .unwrap();

    let mut loops = 0;
    loop {
        let duty_pct = ((((loops % 100) as f32 / 100.0) - 0.5) * 2.0).abs();
        channel0.set_duty((100.0 * duty_pct) as u8).unwrap();
        embassy_time::Timer::after_millis(25).await;
        loops = (loops + 1) % u64::MAX;
    }
}