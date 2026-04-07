use crate::key::{read_keys, KEY_QUEUE};
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use embassy_futures::join::join;
use embassy_futures::select::select;
use esp_println::println;
use trouble_host::prelude::*;
use crate::storage;
use crate::storage::{list_known_profiles, MapStorageRegion, StorageKey, StoredBondInformation};
// --- Definitionen ---

const NAME: &str = env!("BROADCAST_NAME");

#[gatt_server]
pub(crate) struct Server {
    battery_service: BatteryService,
    hid_service: HidService,
}

/// Battery service
#[gatt_service(uuid = service::BATTERY)]
struct BatteryService {
    /// Battery Level
    #[descriptor(uuid = descriptors::VALID_RANGE, read, value = [0, 100])]
    #[descriptor(uuid = descriptors::MEASUREMENT_DESCRIPTION, name = "hello", read, value = "Battery Level")]
    #[characteristic(uuid = characteristic::BATTERY_LEVEL, read, notify, value = 100)]
    level: u8,
    #[characteristic(uuid = "408813df-5dd4-1f87-ec11-cdb001100000", write, read, notify)]
    status: bool,
}

static DESC: [u8; 67] = [
    5u8, 1u8, 9u8, 6u8, 161u8, 1u8, 5u8, 7u8, 25u8, 224u8, 41u8, 231u8, 21u8, 0u8, 37u8, 1u8, 117u8, 1u8, 149u8, 8u8, 129u8, 2u8, 21u8, 0u8, 38u8, 255u8, 0u8, 117u8, 8u8, 149u8, 1u8, 129u8, 3u8, 5u8, 8u8, 25u8, 1u8, 41u8, 5u8, 37u8, 1u8, 117u8, 1u8,
    149u8, 5u8, 145u8, 2u8, 149u8, 3u8, 145u8, 3u8, 5u8, 7u8, 25u8, 0u8, 41u8, 221u8, 38u8, 255u8, 0u8, 117u8, 8u8, 149u8, 6u8, 129u8, 0u8, 192u8,
];

#[gatt_service(uuid = service::HUMAN_INTERFACE_DEVICE)]
pub(crate) struct HidService {
    #[characteristic(uuid = "2a4a", read, value = [0x01, 0x01, 0x00, 0x03])]
    pub(crate) hid_info: [u8; 4],

    #[characteristic(uuid = "2a4b", read, value = DESC)]
    pub(crate) report_map: [u8; 67],

    #[characteristic(uuid = "2a4c", write_without_response)]
    pub(crate) hid_control_point: u8,

    #[characteristic(uuid = "2a4e", read, write_without_response, value = 1)]
    pub(crate) protocol_mode: u8,

    #[descriptor(uuid = "2908", read, value = [0u8, 1u8])]
    #[characteristic(uuid = "2a4d", read, notify)]
    pub(crate) input_keyboard: [u8; 8],

    #[descriptor(uuid = "2908", read, value = [0u8, 2u8])]
    #[characteristic(uuid = "2a4d", read, write, write_without_response)]
    pub(crate) output_keyboard: [u8; 1],
}

struct RamBonds {
    bonds: Vec<(Address, BondInformation)>,
}

// --- Der eigentliche Zauber ---

/// Bluetooth System
///
/// Diese Funktion ist der Eintrittspunkt für das Bluetoothsystem.
/// Hier werden die notwendigen Aufgaben sowie regelmäßige Akkustandsmeldungen, Lauschen auf Ereignisse und Botschaften und die Übermittlung von Knopfdrücke angetrieben
pub(crate) async fn run(controller: impl Controller, mut rng: esp_hal::rng::Trng, map: &mut MapStorageRegion<'_>) -> Result<(), String> {
    // Die MAC Adresse soll einzigartig sein. Die kann man aber hier definieren oder von der Hardware auslesen lassen.
    let addr = Address::random([0xea, 0xea, 0xea, 0xea, 0xea, 0xea]);
    let mut resources = HostResources::<DefaultPacketPool, 1, 2>::new();
    let stack = trouble_host::new(controller, &mut resources)
        .set_random_address(addr)
        .set_random_generator_seed(&mut rng);

    for profile in list_known_profiles(map).await {
        println!("[BLE]: Successfully loaded bond {mac:?}", mac=profile.identity.bd_addr);

        if let Err(err) = stack.add_bond_information(profile.into()) {
            println!("[BLE]: Failed to load bond profile: {err:?}");
        };
    }

    let mut host = stack.build();

    // GATT Server erstellen um verfügbare Daten zu definieren
    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: NAME,
        appearance: &appearance::human_interface_device::KEYBOARD,
    }))?;

    // Bluetooth service und Arbeitsschleife gleichzeitig starten
    join(bluetooth_services(host.runner), handle_connections(&mut host.peripheral, &server, map, |bond| {
        stack.add_bond_information(bond).expect("[BLE]: Could not initialise bond information");
    })).await;


    Ok(())
}

/// Treibt Framework-ereignisse an. Notwendig damit Aufgaben gleichzeitig laufen können
async fn bluetooth_services(mut runner: Runner<'_, impl Controller, DefaultPacketPool>) {
    loop {
        if let Err(e) = runner.run().await {
            panic!("[ble_task] error: {:?}", e);
        }
    }
}

/// Verbindungsschleife:
///
/// Das Gerät ist bereit Verbindungen anzunehmen. Es schickt regeläßige Broadcasts mit Information zur Funktionalität heraus.
/// Sobald eine Verbindung aufgebaut ist, wechsel in den Arbeitsmodus und agiere als Tastatur.
async fn handle_connections<'values>(peripheral: &mut Peripheral<'values, impl Controller, DefaultPacketPool>, server: &'_ Server<'values>, storage: &mut MapStorageRegion<'_>, mut on_bond: impl FnMut(BondInformation)) {
    loop {
        // Schicke Broadcast heraus
        let dev = match advertise(peripheral, server).await {
            Ok(dev) => dev,
            Err(err) => {
                println!("[advertise]: Error initiating connection: {err}");
                continue;
            }
        };

        // Frage Kopplung an. Ermöglicht schnellere Widerverbindung und verschlüsselte Kommunikation
        if let Err(err) = dev.raw().set_bondable(true) {
            println!("[advertise]: Error setting bondable: {err:?}");
            continue;
        }

        println!("[advertise]: advertised and connected");

        // Der Runner muss gleichzeitig laufen während des Workers um Ereignisse bearbeiten zu können.
        // Es ist ja keine Einwegkommunikation.
        select(drive_hci_events(server, &dev, storage, |bond| on_bond(bond)), worker(server, &dev)).await;
    }
}

/// Bluetooth Verfügbarkeitsbroadcast
///
/// Ermöglicht, dass andere Geräte dieses Peripheriegerät erkennen und eine Verbindung erstellen.
async fn advertise<'values, 'server>(peripheral: &mut Peripheral<'values, impl Controller, DefaultPacketPool>, server: &'server Server<'values>) -> Result<GattConnection<'values, 'server, DefaultPacketPool>, String> {
    let mut advertiser_data = [0; 31];
    let len = AdStructure::encode_slice(&[
        AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
        AdStructure::CompleteLocalName(NAME.as_bytes()),

        // Kleiner Hinweis was das Gerät kann. Die Codes stehen für HID (Human-Interface Device)
        AdStructure::ServiceUuids16(&[[0x12, 0x18]]),
    ], &mut advertiser_data[..])
    .map_err(|e| "Codec error".to_owned())?;

    let advertiser = peripheral
        .advertise(&Default::default(), Advertisement::ConnectableScannableUndirected {
            adv_data: &advertiser_data[..len],
            scan_data: &[],
        })
        .await
        .map_err(|e| format!("Advertise error: {:?}", e))?;

    // Verbindungsversuch annehmen und weitergeben
    let conn = advertiser
        .accept()
        .await
        .map_err(|e| format!("Failed to accept connection: error: {:?}", e))?
        .with_attribute_server(server)
        .map_err(|e| format!("Advertise error: {:?}", e))?;

    Ok(conn)
}

/// Verarbeitet HCI Ereignisse (Host-Controller Interface - as Byte-protokoll hinter USB worauf sich Bluetooth aufbaut).
///
/// `trouble` abstrahiert uns einige Details wie das eigentliche Radioprotokoll.
/// Was wir rausbekommen, ist eine asynchrone Funktion die blockiert bis ein Ereignis bereit zum Verarbeiten ist.
async fn drive_hci_events(server: &Server<'_>, connection: &GattConnection<'_, '_, DefaultPacketPool>, storage: &mut MapStorageRegion<'_>, mut on_bond: impl FnMut(BondInformation)) -> Result<(), Error> {

    let mut data_buffer = [0; 32];

    loop {
        // Was ist's für ein Ereignis
        let event = match connection.next().await {
            GattConnectionEvent::Disconnected { reason } => {
                println!("[GATT]: disconnected: {reason:?}");
                return Ok(());
            }
            GattConnectionEvent::Gatt { event: GattEvent::Read(event) } if event.handle() == server.battery_service.handle => {
                // Akku auslesen (steht im Service drin. Wir brauchen nichts "auslesen", sondern nur den Wert zurückzugeben, den wir schon kennen)
                println!("[GATT]: Reading battery level: {level:?}", level = server.get(&server.battery_service.level));
                Some(GattEvent::Read(event))
            }
            GattConnectionEvent::Gatt { event: GattEvent::Write(event) } if event.handle() == server.battery_service.handle => {
                // Akkuwert kann man nicht schreiben, aber zur Demo kann man's ja mal versuchen
                println!("[GATT]: Writing battery level: {level:?}", level = server.get(&server.battery_service.level));
                Some(GattEvent::Write(event))
            }
            GattConnectionEvent::PairingComplete { bond: Some(bond), .. } => {
                // Kopplungsinformation in persistenten Speicher übertragen
                println!("[BLE]: Stored bond information: {bond:?}");

                on_bond(bond.clone());

                let bond: StoredBondInformation = bond.into();
                storage::store_new_bond(storage, bond).await;

                continue;
            }
            _ => None,
        };

        // Abschließend müssen wir der Zentrale zurückmelden, dass wir das Signal bekommen und ggf. verarbeitet haben.
        // Passiert i.d.R. automatisch, aber ist trotzdem ein Best Practice, weil man sich explizid nicht auf das Verhalten des Frameworks verlassen soll.
        match event.map(GattEvent::accept) {
            Some(Ok(reply)) => reply.send().await,
            Some(Err(err)) => println!("[GATT]: Error sending reply: {err:?}"),
            None => {}
        }
    }
}

/// Eigene Arbeit.
///
/// Hier wird der Akkustand ermittelt, Tastendrücke versandt und Konfigurationsdaten eingelesen.
async fn worker(server: &Server<'_>, connection: &GattConnection<'_, '_, DefaultPacketPool>) {
    loop {
        // Warten auf Ereignis auf der Tastenreihe
        let button = KEY_QUEUE.receive().await;

        // TODO: Akku regelmäßig auslesen
        // TODO: Auf Konfigurationspush lauschen

        // Spezifische Bluetooth-verpackung
        // Du kannst bis zu 6 Tasten gleichzeitig gedrückt haben.
        // Dessen Tastennummern (Keycodes) werden hier als einzelne Bytes übermittelt.
        //  - Das erste Byte ist eine Bitmaske der verschiedenen Modifikationstasten (Strg, Alt usw)
        //  - Das zweite ist reserviert und muss/soll auf 0x00 stehen.
        //  - Ab dann kommen die Tasten. Die werden aus der Konfig herausgelesen und brauchen keine weitere Verarbeitung.
        // 0 wird vom Bluetooth Standard ignoriert und kann als Platzhalter verwendet.
        // Also wenn wir ein `None` typ kriegen, den `.unwrap`pen, steht zum Ende dann eine `0`.
        let hid_report = [
            0x00,
            0x00,
            button[0].unwrap_or_default(),
            button[1].unwrap_or_default(),
            button[2].unwrap_or_default(),
            button[3].unwrap_or_default(),
            button[4].unwrap_or_default(),
            button[5].unwrap_or_default(),
        ];

        // Keycodes abschicken
        server.hid_service.input_keyboard.notify(connection, &hid_report).await.ok();
    }
}
