//! Keyboard layouts, key repeat and libinput settings.

use crate::protocol::libinput::river_libinput_device_v1::{DwtState, NaturalScrollState, TapState};
use crate::protocol::xkb_config::river_xkb_config_v1::KeymapFormat;
use crate::wm::{Keymap, Wm};
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use xkbcommon::xkb;

/// Put the keymap text in a sealed memfd, as river asks for.
fn keymap_fd(text: &str) -> std::io::Result<OwnedFd> {
    // SAFETY: the name is a valid NUL-terminated string, and the returned
    // descriptor is checked before use.
    let fd = unsafe {
        libc::memfd_create(
            c"glue-keymap".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };

    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }

    // SAFETY: `fd` was just created and is owned by nothing else.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut file = std::fs::File::from(owned);
    file.write_all(text.as_bytes())?;
    file.write_all(&[0])?;
    file.flush()?;
    let owned = OwnedFd::from(file);

    // SAFETY: `owned` is an open memfd created with MFD_ALLOW_SEALING. A
    // failure only leaves the file unsealed, which river then rejects.
    unsafe {
        libc::fcntl(
            owned.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL,
        );
    }

    Ok(owned)
}

impl Wm {
    /// Compile the configured layouts and hand the keymap to river. Until
    /// river confirms it, the keyboards keep the keymap they have, and so
    /// does this: a keymap that does not come about changes nothing.
    pub fn rebuild_keymap(&mut self) {
        let Some(xkb_config) = &self.xkb_config else {
            return;
        };

        let kb = &self.cfg.keyboard;
        let layouts = kb.layouts.join(",");
        let mut variants = kb.variants.clone();
        variants.resize(kb.layouts.len(), String::new());
        let variants = variants.join(",");
        let options = (!kb.options.is_empty()).then(|| kb.options.clone());
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);

        let Some(keymap) = xkb::Keymap::new_from_names(
            &context,
            "",
            &kb.model,
            &layouts,
            &variants,
            options,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        ) else {
            log::error!(
                "keyboard: cannot build a keymap for layouts {layouts:?} \
                 (variants {variants:?}); keeping the current one"
            );

            return;
        };

        let text = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);

        let fd = match keymap_fd(&text) {
            Ok(fd) => fd,
            Err(e) => {
                log::error!("keyboard: cannot create keymap file: {e}");
                return;
            }
        };

        let proxy = xkb_config.create_keymap(fd.as_fd(), KeymapFormat::TextV1, &self.qh, ());

        // One that river has not answered yet is no longer wanted.
        if let Some(stale) = self.keymap_pending.replace(Keymap { proxy, _fd: fd }) {
            stale.proxy.destroy();
        }
    }

    /// River accepted (or rejected) the keymap that was sent last.
    pub fn keymap_result(&mut self, ok: bool, message: Option<String>) {
        let Some(new) = self.keymap_pending.take() else {
            return;
        };

        if !ok {
            log::error!(
                "keyboard: river rejected the keymap: {}; keeping the current one",
                message.unwrap_or_default()
            );

            new.proxy.destroy();
            return;
        }

        if let Some(old) = self.keymap.replace(new) {
            old.proxy.destroy();
        }

        // A keymap starts on its first layout.
        self.layout = 0;

        for k in &mut self.keyboards {
            k.configured = false;
        }

        self.configure_keyboards();
    }

    /// Give the keymap in use to the keyboards that do not have it yet.
    pub fn configure_keyboards(&mut self) {
        let Some(keymap) = &self.keymap else {
            return;
        };

        let numlock = self.cfg.keyboard.numlock;

        for k in self.keyboards.iter_mut().filter(|k| !k.configured) {
            k.proxy.set_keymap(&keymap.proxy);

            if numlock {
                k.proxy.numlock_enable();
            } else {
                k.proxy.numlock_disable();
            }

            k.proxy.set_layout_by_index(self.layout as i32);
            k.configured = true;
        }
    }

    /// Switch every keyboard to the layout at `index` of the configured ones.
    pub fn set_layout(&mut self, index: u32) {
        if index as usize >= self.cfg.keyboard.layouts.len() {
            return;
        }

        self.layout = index;

        for k in &self.keyboards {
            k.proxy.set_layout_by_index(index as i32);
        }
    }

    /// Apply key repeat and libinput settings to every known device.
    pub fn apply_input_config(&mut self) {
        let kb = &self.cfg.keyboard;

        for dev in &self.input_devices {
            // Ignored by river for anything that is not a keyboard.
            dev.set_repeat_info(kb.repeat_rate, kb.repeat_delay);
        }

        for i in 0..self.libinput_devices.len() {
            self.apply_libinput(i);
        }
    }

    /// Apply the libinput settings to one device, once it said what it can
    /// do.
    pub fn apply_libinput(&mut self, index: usize) {
        let input = &self.cfg.input;

        let Some(dev) = self.libinput_devices.get(index) else {
            return;
        };

        if !dev.ready {
            return;
        }

        let qh = &self.qh;

        // Devices that can tap are touchpads; natural scrolling and
        // disable-while-typing are touchpad settings here.
        if dev.caps.tap {
            let state = if input.tap_to_click {
                TapState::Enabled
            } else {
                TapState::Disabled
            };

            dev.proxy.set_tap(state, qh, ());

            if dev.caps.natural_scroll {
                let state = if input.natural_scroll {
                    NaturalScrollState::Enabled
                } else {
                    NaturalScrollState::Disabled
                };

                dev.proxy.set_natural_scroll(state, qh, ());
            }
        }

        if dev.caps.dwt {
            let state = if input.disable_while_typing {
                DwtState::Enabled
            } else {
                DwtState::Disabled
            };

            dev.proxy.set_dwt(state, qh, ());
        }

        dev.proxy
            .set_accel_speed(input.pointer_speed.to_ne_bytes().to_vec(), qh, ());
    }
}
