use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use trouble_host::prelude::*;
use embassy_futures::join::join;
use embassy_futures::select::select;
use esp_hal::riscv::_export::critical_section;
use esp_println::println;
use crate::key::{ButtonMap, ButtonState, BUTTON_MAP, EVENT_QUEUE};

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
    5u8, 1u8, 9u8, 6u8, 161u8, 1u8, 5u8, 7u8, 25u8, 224u8, 41u8, 231u8, 21u8, 0u8, 37u8, 1u8, 117u8, 1u8, 149u8, 8u8,
    129u8, 2u8, 21u8, 0u8, 38u8, 255u8, 0u8, 117u8, 8u8, 149u8, 1u8, 129u8, 3u8, 5u8, 8u8, 25u8, 1u8, 41u8, 5u8, 37u8,
    1u8, 117u8, 1u8, 149u8, 5u8, 145u8, 2u8, 149u8, 3u8, 145u8, 3u8, 5u8, 7u8, 25u8, 0u8, 41u8, 221u8, 38u8, 255u8,
    0u8, 117u8, 8u8, 149u8, 6u8, 129u8, 0u8, 192u8,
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
    bonds: heapless::Vec<(Address, BondInformation), 4>,
}

pub(crate) async fn run<'controller>(controller: impl Controller, mut rng: esp_hal::rng::Trng) -> Result<(), String> {
    let addr = Address::random([0xea, 0xea, 0xea, 0xea, 0xea, 0xea]);
    let mut resources = HostResources::<DefaultPacketPool, 1, 2>::new();
    let mut stack = trouble_host::new(controller, &mut resources)
        .set_random_address(addr)
        .set_random_generator_seed(&mut rng);

    // let info = BondInformation::new(
    //
    // );
    //
    // stack.add_bond_information()
    //     .map_err(|err| format!("Error initiating bond security: {err:?}"))?;

    let mut host = stack.build();

    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: NAME,
        appearance: &appearance::human_interface_device::KEYBOARD,
    }))?;

    join(bluetooth_services(host.runner), handle_connections(&mut host.peripheral, &server)).await;

    Ok(())
}

async fn bluetooth_services(mut runner: Runner<'_, impl Controller, DefaultPacketPool>) {
    loop {
        if let Err(e) = runner.run().await {
            panic!("[ble_task] error: {:?}", e);
        }
    }
}

async fn handle_connections<'values, 'server>(peripheral: &mut Peripheral<'values, impl Controller, DefaultPacketPool>, server: &'server Server<'values>) {
    loop {
        let dev = match advertise(peripheral, server).await {
            Ok(dev) => dev,
            Err(err) => {
                println!("[advertise]: Error initiating connection: {err}");
                continue;
            }
        };

        if let Err(err) = dev.raw().set_bondable(true) {
            println!("[advertise]: Error setting bondable: {err:?}");
            continue
        }

        println!("[advertise]: advertised and connected");

        select(drive_hci_events(server, &dev), worker(server, &dev)).await;
    }
}

async fn advertise<'values, 'server>(peripheral: &mut Peripheral<'values, impl Controller, DefaultPacketPool>, server: &'server Server<'values>) -> Result<GattConnection<'values, 'server, DefaultPacketPool>, String> {
    let mut advertiser_data = [0; 31];
    let len = AdStructure::encode_slice(&[
        AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
        AdStructure::CompleteLocalName(NAME.as_bytes()),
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

    let conn = advertiser.accept().await
        .map_err(|e| format!("Failed to accept connection: error: {:?}", e))?
        .with_attribute_server(server)
        .map_err(|e| format!("Advertise error: {:?}", e))?;

    Ok(conn)
}

async fn drive_hci_events(server: &Server<'_>, connection: &GattConnection<'_, '_, DefaultPacketPool>) -> Result<(), Error> {
    loop {
        let event = match connection.next().await {
            GattConnectionEvent::Disconnected { reason } => {
                println!("[GATT] disconnected: {reason:?}");
                return Ok(());
            }
            GattConnectionEvent::Gatt { event: GattEvent::Read(event) } if event.handle() == server.battery_service.handle => {
                println!("[GATT] Reading battery level: {level:?}", level=server.get(&server.battery_service.level));
                Some(GattEvent::Read(event))
            }
            GattConnectionEvent::Gatt { event: GattEvent::Write(event) } if event.handle() == server.battery_service.handle => {
                println!("[GATT] Writing battery level: {level:?}", level=server.get(&server.battery_service.level));
                Some(GattEvent::Write(event))
            }

            _ => None
        };

        match event.map(GattEvent::accept) {
            Some(Ok(reply)) => reply.send().await,
            Some(Err(err)) => println!("[GATT] Error sending reply: {err:?}"),
            None => {}
        }
    }
}

async fn worker(server: &Server<'_>, connection: &GattConnection<'_, '_, DefaultPacketPool>) {
    loop {
        // Read battery level
        // Check for keyboard presses

        let button = EVENT_QUEUE.receive().await;
        println!("Button pressed: {:?}", button);

        let hid_report = [0x00, 0x00,
            button[0].unwrap_or_default(),
            button[1].unwrap_or_default(),
            button[2].unwrap_or_default(),
            button[3].unwrap_or_default(),
            button[4].unwrap_or_default(),
            button[5].unwrap_or_default(),
        ];

        server.hid_service.input_keyboard.notify(connection, &hid_report).await.ok();
    }
}