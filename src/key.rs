use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex as AsyncMutex;
use embassy_sync::channel::Channel;
// use embassy_sync::once_lock::OnceLock;
use esp_hal::gpio::Input;
use esp_hal::riscv::_export::critical_section;
use esp_hal::riscv::_export::critical_section::Mutex;
use esp_println::{print, println};
use crate::key;

pub(crate) type ButtonCode = u8;

pub(crate) static INTERRUPT_NOTIFIER: Channel<CriticalSectionRawMutex, ButtonState, 12> = Channel::new();
pub(crate) static EVENT_QUEUE: Channel<CriticalSectionRawMutex, [Option<ButtonCode>; 6], 8> = Channel::new();
pub(crate) static BUTTON_MAP: Mutex<RefCell<Option<ButtonMap>>> = Mutex::new(RefCell::new(None));

#[derive(Debug)]
pub(crate) struct ButtonMap<'a> {
    pub(crate) buttons: Vec<(ButtonCode, Input<'a>)>, // TODO: optimise by ensuring sorting by button ID.
}

static DOWN: AsyncMutex<CriticalSectionRawMutex, [Option<ButtonCode>; 6]> = AsyncMutex::new([None; 6]);

impl ButtonMap<'_> {
    pub(crate) fn init(buttons: Vec<(ButtonCode, Input<'static>)>) {
        critical_section::with(move |cs| BUTTON_MAP.borrow_ref_mut(cs).replace(key::ButtonMap {
            buttons,
        }));
    }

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
    Down (ButtonCode),
    Up (ButtonCode),
}

pub(crate) async fn read_keys() {
    loop {
        let button = INTERRUPT_NOTIFIER.receive().await;

        let mut down = DOWN.lock().await;

        match button {
            ButtonState::Down(code) => for button in down.as_mut() {
                if button.is_none() || button.is_some_and(|code| code == 0) {
                    button.replace(code);
                    break;
                }
            }
            ButtonState::Up(code) => for button in down.as_mut() {
                if button.is_some_and(|down| down == code) {
                    button.take();
                }
            }
        }

        if EVENT_QUEUE.try_send(down.clone()).is_err() {
            EVENT_QUEUE.try_receive().ok();
            EVENT_QUEUE.try_send(down.clone()).ok();
        }
    }
}