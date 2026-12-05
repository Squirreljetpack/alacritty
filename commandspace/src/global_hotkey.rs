// #[cfg(target_os = "macos")]

use std::process::Command;

use crate::{
    config::global_bindings::GlobalBindingsMap,
    event::{Event, EventLoopProxy},
};

mod inner {

    use super::*;

    use std::sync::Arc;

    use cba::vecmap::VecMap;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
    use parking_lot::Mutex;
    use tokio::sync::watch;

    pub type BindingsMap = Arc<Mutex<VecMap<u32, GlobalAction>>>;

    pub fn start_hotkeys_task(
        mut receiver: watch::Receiver<GlobalBindingsMap>,
        event_proxy: EventLoopProxy,
    ) {
        let bindings_map: BindingsMap = Arc::new(Mutex::new(VecMap::new()));
        let handler_bindings = Arc::clone(&bindings_map);
        let handler_proxy = event_proxy.clone();

        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if matches!(event.state, HotKeyState::Pressed) {
                log::debug!("Received hotkey {event:?}.");
                let map = handler_bindings.lock();
                if let Some(action) = map.get(&event.id) {
                    action.clone().dispatch(&handler_proxy);
                }
            }
        }));

        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("Failed to create tokio runtime for hotkeys");

            rt.block_on(async move {
                let manager = match GlobalHotKeyManager::new() {
                    Ok(manager) => manager,
                    Err(e) => {
                        log::error!("Failed to initialize hotkeys: {:?}", e);
                        return;
                    },
                };
                let mut registered = Vec::new();

                loop {
                    let bindings = receiver.borrow_and_update().clone();

                    // Release the previous hotkeys before taking them again: registering a key that
                    // this process still holds fails with `AlreadyRegistered`.
                    unregister_hotkeys(&manager, &mut registered);

                    let total = bindings.len();
                    let map = register_hotkeys(&manager, &mut registered, bindings);
                    log::info!("Registered {} of {} global hotkeys", map.len(), total);
                    *bindings_map.lock() = map;

                    if receiver.changed().await.is_err() {
                        break;
                    }
                }
            });
        });
    }

    /// Releases every registered key and keeps tracking any key the OS refused to release.
    fn unregister_hotkeys(manager: &GlobalHotKeyManager, registered: &mut Vec<HotKey>) {
        registered.retain(|hotkey| match manager.unregister(*hotkey) {
            Ok(()) => false,
            Err(error) => {
                log::error!("Failed to release hotkey {hotkey:?}: {error:?}");
                true
            },
        });
    }
    /// Registers every binding it can, logging the keys another client already holds.
    fn register_hotkeys(
        manager: &GlobalHotKeyManager,
        registered: &mut Vec<HotKey>,
        bindings: GlobalBindingsMap,
    ) -> VecMap<u32, GlobalAction> {
        let mut hk_binds = VecMap::new();

        for (hotkey, action) in bindings {
            let mods = hotkey.mods;
            let code = hotkey.key;
            let hk = HotKey::new(Some(mods), code);

            if registered.contains(&hk) {
                hk_binds.insert(hk.id(), action);
                continue;
            }

            match manager.register(hk) {
                Ok(()) => {
                    registered.push(hk);
                    hk_binds.insert(hk.id(), action);
                },
                Err(err) => log::error!("Failed to register {hotkey:?}: {err:?}"),
            }
        }

        hk_binds
    }

    // pub fn init_hotkeys(
    //     bindings: GlobalBindingsMap,
    //     event_proxy: EventLoopProxy,
    // ) -> global_hotkey::Result<GlobalHotKeyManager> {
    //     let (manager, hk_binds) = init_hotkeys_internal(bindings)?;
    //     let hk_binds = Arc::new(Mutex::new(hk_binds));

    //     GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
    //         if matches!(event.state, HotKeyState::Pressed) {
    //             log::debug!("Recieved hotkey {event:?}.");
    //             _dbg!(event);
    //             let map = hk_binds.lock();
    //             if let Some(action) =
    //                 map.iter().find_map(|(id, action)| (*id == event.id).then_some(action))
    //             {
    //                 action.dispatch(&event_proxy);
    //             }
    //         }
    //     }));

    //     Ok(manager)
    // }
}

use crate::config::global_bindings::GlobalAction;
use cba::broc::CommandExt;
use easy_ext::ext;

#[ext]
impl GlobalAction {
    fn dispatch(self, event_proxy: &EventLoopProxy) {
        match self {
            GlobalAction::Window(action) => {
                event_proxy.send_event(Event::new(crate::event::EventType::Global(action), None))
            },
            GlobalAction::Command(cmd) => {
                let mut cmd = Command::new(cmd.command).with_args(cmd.args);
                cmd.spawn_detached();
            },
            GlobalAction::New(cmd) => {
                event_proxy
                    .send_event(Event::new(crate::event::EventType::GlobalNew(cmd), None))
            },
        }
    }
}

// #[cfg(not(target_os = "macos"))]
// mod inner {
//     use crate::{
//         _dbg,
//         config::global_bindings::HotKey,
//         event::{Event, EventLoopProxy},
//     };
//     use rdev::{Event as RdevEvent, EventType, Key, listen};
//     use std::thread::JoinHandle;

//     use winit::keyboard::ModifiersState;

//     #[derive(Debug)]
//     pub enum HotkeyAction {
//         Toggle,
//     }

//     pub fn init_hotkeys(event_proxy: EventLoopProxy) -> Result<JoinHandle<()>, ()> {
//         let hotkeys = {
//             let mut hotkeys = std::collections::HashMap::new();
//             hotkeys.insert(HotKey::new(ModifiersState::CONTROL, Key::Space), HotkeyAction::Toggle);
//             hotkeys
//         };

//         let ret = std::thread::spawn(|| rdev_listen(event_proxy, hotkeys));

//         Ok(ret)
//     }
//     pub type HotkeyMap = std::collections::HashMap<HotKey, HotkeyAction>;

//     pub fn rdev_listen(event_proxy: EventLoopProxy, hotkeys: HotkeyMap) {
//         let mut pressed_mods = Modifiers::empty();

//         let callback = move |event: RdevEvent| match event.event_type {
//             EventType::KeyPress(key) => {
//                 if let Some(m) = modifier_from_key(key) {
//                     pressed_mods |= m;
//                     return;
//                 }
//                 let current = HotKey::new(pressed_mods, key);

//                 if let Some(action) = hotkeys.get(&current) {
//                     _dbg!(action);
//                     log::debug!("Triggered hotkey action: {action:?}");
//                     match action {
//                         HotkeyAction::Toggle => {
//                             let _ = event_proxy.send_event(Event::new(
//                                 crate::event::EventType::ShowWindow(None),
//                                 None,
//                             ));
//                         },
//                     }
//                 }
//             },

//             EventType::KeyRelease(key) => {
//                 if let Some(m) = modifier_from_key(key) {
//                     pressed_mods.remove(m);
//                 }
//             },

//             _ => {},
//         };

//         if let Err(err) = listen(callback) {
//             log::error!("rdev listener failed: {err:?}");
//         }
//     }

//     #[inline]
//     fn modifier_from_key(key: Key) -> Option<ModifiersState> {
//         Some(match key {
//             Key::ControlLeft | Key::ControlRight => ModifiersState::CONTROL,
//             Key::ShiftLeft | Key::ShiftRight => ModifiersState::SHIFT,
//             Key::Alt => ModifiersState::ALT,
//             Key::MetaLeft | Key::MetaRight => ModifiersState::META,
//             _ => return None,
//         })
//     }
// }

pub use inner::*;
