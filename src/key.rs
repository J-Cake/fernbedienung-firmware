use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
// use embassy_sync::once_lock::OnceLock;
use esp_hal::gpio::Input;
use esp_hal::riscv::_export::critical_section;
use esp_hal::riscv::_export::critical_section::Mutex;
use esp_println::{print, println};

pub(crate) static INTERRUPT_NOTIFIER: Channel<CriticalSectionRawMutex, u8, 12> = Channel::new();
pub(crate) static EVENT_QUEUE: Channel<CriticalSectionRawMutex, ButtonState, 6> = Channel::new();
// pub(crate) static BUTTON_MAP: OnceLock<ButtonMap> = OnceLock::new();
pub(crate) static BUTTON_MAP: Mutex<RefCell<Option<ButtonMap>>> = Mutex::new(RefCell::new(None));

#[derive(Debug)]
pub(crate) struct ButtonMap<'a> {
    pub(crate) buttons: Vec<(u8, Input<'a>)> // TODO: optimise by ensuring sorting by button ID.
}

impl ButtonMap<'_> {
    pub(crate) fn get_interrupt_source(&self) -> Option<(u8, &Input)> {
        for (code, button) in &self.buttons {
            if button.is_interrupt_set() {
                return Some((*code, button));
            }
        }

        return None;
    }
}

#[derive(Debug, Copy, Clone)]
pub(crate) enum ButtonState {
    Down (u8),
    Up (u8),
}

pub(crate) async fn read_keys() {
    loop {
        let button = INTERRUPT_NOTIFIER.receive().await;

        let Some((code, is_high)) = critical_section::with(|cs| {
            let buttons = BUTTON_MAP.borrow_ref(cs);
            let Some(buttons) = buttons.as_ref() else {
                return None;
            };

            buttons.buttons.iter()
                .find(|(code, ..)| code.eq(&button))
                .map(|(code, input)| (*code, input.is_high()))
        }) else {
            continue;
        };

        let event = match is_high {
            true => ButtonState::Up(code),
            false => ButtonState::Down(code),
        };

        if EVENT_QUEUE.try_send(event).is_err() {
            EVENT_QUEUE.try_receive().ok();
            EVENT_QUEUE.try_send(event).ok();
        }
    }
}