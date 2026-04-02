use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use esp_hal::uart::IoError;
use trouble_host::prelude::*;
use embassy_futures::join::join_array as join;
use embassy_futures::join::join as join2;
use embassy_futures::select::select_array as select;
use esp_println::println;
use esp_radio::ble::controller::BleConnector;
use esp_radio::Controller as EspRadioController;
use log::error;

const NAME: &'static str = env!("BROADCAST_NAME");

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
    #[descriptor(uuid = descriptors::MEASUREMENT_DESCRIPTION, name = "hello", read, value = "Battery Level", type = &'static str)]
    #[characteristic(uuid = characteristic::BATTERY_LEVEL, read, notify, value = 10)]
    level: u8,
    #[characteristic(uuid = "408813df-5dd4-1f87-ec11-cdb001100000", write, read, notify)]
    status: bool,
}

#[gatt_service(uuid = service::HUMAN_INTERFACE_DEVICE)]
struct HidService {

}

pub(crate) async fn run<'controller>(controller: impl Controller) -> Result<(), String> {
    let addr = Address::random([0xea, 0xea, 0xea, 0xea, 0xea, 0xea]);
    let mut resources = HostResources::<DefaultPacketPool, 1, 2>::new();
    let stack = trouble_host::new(controller, &mut resources).set_random_address(addr);
    let mut host = stack.build();

    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: "Homelab Fernbedienung",
        appearance: &appearance::power_device::GENERIC_POWER_DEVICE,
    }))?;

    let res = join2(bluetooth_services(host.runner), handle_connections(&mut host.peripheral, &server)).await;

    Ok(())
}

async fn bluetooth_services(mut runner: Runner<'_, impl Controller, impl PacketPool>) {
    loop {
        if let Err(e) = runner.run().await {
            panic!("[ble_task] error: {:?}", e);
        }
    }
}

async fn handle_connections<'values, 'server>(peripheral: &mut Peripheral<'values, impl Controller, DefaultPacketPool>, server: &'server Server<'values>) -> ! {
    loop {
        let dev = advertise(peripheral, server).await;

        println!("[advertise] advertised and connected");
    }
}

async fn advertise<'values, 'server>(peripheral: &mut Peripheral<'values, impl Controller, DefaultPacketPool>, server: &'server Server<'values>) -> Result<GattConnection<'values, 'server, DefaultPacketPool>, String> {
    let mut advertiser_data = [0; 31];
    let len = AdStructure::encode_slice(&[
        AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
        AdStructure::CompleteLocalName(NAME.as_bytes()),
    ], &mut advertiser_data[..])
        .map_err(|e| "Codec error".to_owned())?;

    let advertiser = peripheral
        .advertise(&Default::default(), Advertisement::ConnectableScannableUndirected {
            adv_data: &advertiser_data[..len],
            scan_data: &[],
        })
        .await
        .map_err(|e| format!("Advertise error: {:?}", e))?;

    // info!("[adv] advertising");
    let conn = advertiser.accept().await
        .map_err(|e| format!("Failed to accept connection: error: {:?}", e))?
        .with_attribute_server(server)
        .map_err(|e| format!("Advertise error: {:?}", e))?;
    // info!("[adv] connection established");

    Ok(conn)
}