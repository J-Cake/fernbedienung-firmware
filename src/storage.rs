use alloc::boxed::Box;
use alloc::vec::Vec;
use embassy_embedded_hal::adapter::BlockingAsync;
use esp_bootloader_esp_idf::{
    partitions::FlashRegion,
};
use esp_println::println;
use esp_storage::FlashStorage;
use sequential_storage::{
    cache::NoCache,
    map::PostcardValue,
    map::MapStorage
};
use serde::Deserialize;
use serde::Serialize;
use trouble_host::{
    prelude,
    prelude::*
};

pub(crate) type Storage<'a> = BlockingAsync<FlashRegion<'a, FlashStorage<'a>>>;
pub(crate) type MapStorageRegion<'a> = MapStorage<StorageKey, Storage<'a>, NoCache>;

pub(crate) type StorageKey = u32;

#[repr(u32)]
pub(crate) enum WellKnownSettings {
    LatestProfile = 0,
}

pub(crate) const MAX_PROFILES: usize = 6;

#[derive(Serialize, Deserialize, Debug)]
pub(crate) struct StoredBondInformation {
    pub(crate) ltk: LongTermKey,
    pub(crate) identity: Identity,
    pub(crate) is_bonded: bool,
    pub(crate) security_level: SecurityLevel
}

pub(crate) type LongTermKey = u128;
pub(crate) type IdentityResolvingKey = u128;

#[derive(Serialize, Deserialize, Debug)]
pub(crate) struct Identity {
    pub(crate) bd_addr: [u8; 6],
    pub(crate) irk: Option<IdentityResolvingKey>
}

#[derive(Serialize, Deserialize, Debug)]
pub(crate) enum SecurityLevel {
    NoEncryption,
    Encrypted,
    EncryptedAuthenticated
}

impl From<BondInformation> for StoredBondInformation {
    fn from(value: BondInformation) -> Self {
        Self {
            ltk: value.ltk.0,
            identity: Identity {
                bd_addr: value.identity.bd_addr.into_inner(),
                irk: value.identity.irk.map(|i| i.0),
            },
            is_bonded: value.is_bonded,
            security_level: match value.security_level {
                prelude::SecurityLevel::NoEncryption => SecurityLevel::NoEncryption,
                prelude::SecurityLevel::Encrypted => SecurityLevel::Encrypted,
                prelude::SecurityLevel::EncryptedAuthenticated => SecurityLevel::EncryptedAuthenticated
            },
        }
    }
}

impl From<StoredBondInformation> for BondInformation {
    fn from(value: StoredBondInformation) -> Self {
        Self {
            ltk: prelude::LongTermKey(value.ltk),
            identity: prelude::Identity {
                bd_addr: prelude::BdAddr::new(value.identity.bd_addr),
                irk: value.identity.irk.map(|i| prelude::IdentityResolvingKey(i)),
            },
            is_bonded: value.is_bonded,
            security_level: match value.security_level {
                SecurityLevel::NoEncryption => prelude::SecurityLevel::NoEncryption,
                SecurityLevel::Encrypted => prelude::SecurityLevel::Encrypted,
                SecurityLevel::EncryptedAuthenticated => prelude::SecurityLevel::EncryptedAuthenticated,
            },
        }
    }
}

impl<'a> PostcardValue<'a> for StoredBondInformation {}

const PROFILE_OFFSET: u32 = 1;

pub(crate) async fn find_profile_by_irk<'a>(storage: &mut MapStorageRegion<'_>, key: IdentityResolvingKey) -> Option<StoredBondInformation> {
    let mut buf = Box::new([0u8; (size_of::<StorageKey>() + size_of::<StoredBondInformation>())
        .next_multiple_of(FlashStorage::WORD_SIZE as usize)]);

    // TODO: Parallelise (or make async)

    for profile in PROFILE_OFFSET..(PROFILE_OFFSET + MAX_PROFILES as u32) {
        match storage.fetch_item::<StoredBondInformation>(&mut buf[..], &profile).await {
            Ok(Some(profile)) if profile.identity.irk.is_some_and(|irk| irk == key) => return Some(profile),
            Err(err) => {
                println!("[Profile lookup]: Failed to look up profile by IRK {key}: {err:?}");
                return None;
            }
            _ => continue,
        };
    }

    None
}

pub(crate) async fn get_next_profile_storage_key(storage: &mut MapStorageRegion<'_>) -> StorageKey {
    let mut buf = Box::new([0u8; (2 * size_of::<StorageKey>())
        .next_multiple_of(FlashStorage::WORD_SIZE as usize)]);

    match storage.fetch_item::<StorageKey>(&mut buf[..], &(WellKnownSettings::LatestProfile as StorageKey)).await {
        Ok(Some(key)) => (key - PROFILE_OFFSET + 1) % MAX_PROFILES as u32 + PROFILE_OFFSET,
        _ => PROFILE_OFFSET
    }
}

pub(crate) async fn store_new_bond(storage: &mut MapStorageRegion<'_>, bond: StoredBondInformation) {
    if let Some(ref irk) = bond.identity.irk && find_profile_by_irk(storage, *irk).await.is_none() {
        let key = get_next_profile_storage_key(storage).await;
        // TODO: update latestprofile key

        let mut buf = Box::new([0u8; (size_of::<StorageKey>() + size_of::<Option<StoredBondInformation>>())
            .next_multiple_of(FlashStorage::WORD_SIZE as usize)]);

        storage.store_item(&mut buf[..], &key, &Some(bond)).await.expect("[Profile save]: Failed to store new bond");
    }
}

pub(crate) async fn list_known_profiles(storage: &mut MapStorageRegion<'_>) -> Vec<StoredBondInformation> {
    let mut buf = Box::new([0u8; (size_of::<StorageKey>() + size_of::<Option<StoredBondInformation>>())
        .next_multiple_of(FlashStorage::WORD_SIZE as usize)]);

    let mut profiles = alloc::vec![];

    for profile in PROFILE_OFFSET..PROFILE_OFFSET + MAX_PROFILES as u32 {
        match storage.fetch_item::<Option<StoredBondInformation>>(&mut buf[..], &profile).await {
            Ok(Some(Some(profile))) => profiles.push(profile),
            _ => continue,
        };
    }

    return profiles
}