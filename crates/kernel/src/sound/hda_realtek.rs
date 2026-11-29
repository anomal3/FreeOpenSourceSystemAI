//! HDA: board fix-ups, EAPD and headphone auto-mute (30.11, веха «драйверы»).
//!
//! A child module of `hda` (it calls the codec through `Hda::command`); the
//! numbers and the rules live in the `hda-quirks` crate, where host tests
//! check them.
//!
//! - **Fix-ups.** After the audio function group is powered, the codec's
//!   vendor ID names it (`ALC897`, `ALC1220`…), the subsystem ID (the codec's
//!   own, else the controller's PCI one) picks a Linux fix-up: pin
//!   configuration overrides (they are applied where the driver reads
//!   `config default`, so path search and the microphone list see the right
//!   jacks), connection overrides, coefficient writes, pin controls. ALC1220
//!   boards are also matched by their pin configurations.
//! - **EAPD.** Realtek: the EAPD coefficient of `alc_fill_eapd_coef`, then
//!   EAPD on every pin of `EAPD_PINS` that has it (speaker amplifiers that
//!   sit on a pin outside the found path stayed off before).
//! - **Auto-mute.** Output pins with their roles are remembered; while sound
//!   plays (`feed`) the headphone and line-out jacks are sensed four times a
//!   second, and speakers / line-outs are switched off and on by pin control
//!   (Linux `hda_generic` defaults). Unsolicited responses are not used: the
//!   driver has no interrupts.

use hda_quirks::{Fixup, Outputs, Plugged, Role};

use super::{
    DEVICE_HP_OUT, DEVICE_LINE_OUT, DEVICE_SPEAKER, GET_CONFIG_DEFAULT, GET_PIN_SENSE, EXECUTE_PIN_SENSE, Hda,
    HdaError, MAX_NODES, MISC_NO_PRESENCE, P_VENDOR_ID, PIN_HP_ENABLE, PIN_OUT_ENABLE,
    PINCAP_EAPD, PINCAP_HP_DRIVE, PINCAP_PRESENCE, PINCAP_TRIGGER, PORT_FIXED, SET_EAPD, SET_PIN_CONTROL, W_PIN,
    Widget, spin_us,
};
use crate::kprintln;

/// How often the jacks are sensed while sound plays.
const POLL_MS: u64 = 250;

/// An output pin the driver enabled.
#[derive(Clone, Copy)]
pub(super) struct OutPin {
    pin: u8,
    role: Role,
    pin_caps: u32,
    config: u32,
    /// Pin control written last.
    control: u32,
}

/// Fix-up and jack state of the codec that plays.
#[derive(Default)]
pub(super) struct Jack {
    /// Controller's PCI subsystem ID (vendor high, device low).
    pci_ssid: u32,
    codec_id: u32,
    quirk: Option<&'static Fixup>,
    outputs: alloc::vec::Vec<OutPin>,
    summary: Outputs,
    plugged: Plugged,
    checked_ms: u64,
}

impl Jack {
    pub(super) fn new(pci_ssid: u32) -> Self {
        Self { pci_ssid, ..Self::default() }
    }

    /// Microphones want the 50 % reference (ALCS1200A boards).
    pub(super) fn mic_vref50(&self) -> bool {
        self.quirk.is_some_and(|q| q.mic_vref50)
    }

    /// Fix-up's override of a pin's `config default`.
    pub(super) fn pin_config(&self, pin: u8, config: u32) -> u32 {
        self.quirk
            .and_then(|q| q.pins.iter().find(|&&(p, _)| p == pin))
            .map_or(config, |&(_, c)| c)
    }

    /// Fix-up's connection override: the widget sees one input.
    pub(super) fn connections(&self, node: u8, widget: &mut Widget) {
        if let Some(&(_, input)) = self.quirk.and_then(|q| q.conn.iter().find(|&&(n, _)| n == node)) {
            widget.inputs = [0; 16];
            widget.inputs[0] = input;
            widget.input_count = 1;
        }
    }
}

/// PCI subsystem ID from the controller's configuration space.
pub(super) fn pci_ssid(device: &crate::pci::Device) -> u32 {
    let raw = device.config32(0x2c);
    // Configuration space: vendor in the low half, device in the high.
    (raw << 16) | (raw >> 16)
}

impl Hda {
    fn coef_read(&mut self, codec: u8, index: u16) -> Result<u16, HdaError> {
        self.command(codec, hda_quirks::COEF_NODE, hda_quirks::verb::SET_COEF_INDEX, u32::from(index))?;
        Ok(self.command(codec, hda_quirks::COEF_NODE, hda_quirks::verb::GET_PROC_COEF, 0)? as u16)
    }

    fn coef_update(&mut self, codec: u8, coef: hda_quirks::Coef) -> Result<(), HdaError> {
        let old = if coef.reads() { self.coef_read(codec, coef.index)? } else { 0 };
        self.command(codec, hda_quirks::COEF_NODE, hda_quirks::verb::SET_COEF_INDEX, u32::from(coef.index))?;
        self.command(codec, hda_quirks::COEF_NODE, hda_quirks::verb::SET_PROC_COEF, u32::from(coef.apply(old)))?;
        Ok(())
    }

    /// Name the codec, pick the board fix-up, write the EAPD and fix-up
    /// coefficients. Before the widgets are read: pin and connection
    /// overrides apply while they are.
    pub(super) fn realtek_setup(&mut self, codec: u8, afg: u8) -> Result<(), HdaError> {
        self.jack.quirk = None;
        self.jack.outputs.clear();
        let id = self.parameter(codec, 0, P_VENDOR_ID)?;
        self.jack.codec_id = id;
        let Some(known) = hda_quirks::codec(id) else {
            return Ok(());
        };
        let own = self.command(codec, afg, hda_quirks::verb::GET_SUBSYSTEM_ID, 0).unwrap_or(0);
        let ssid = hda_quirks::pick_ssid(own, self.jack.pci_ssid);
        let mut board = "";
        if let Some(quirk) = hda_quirks::by_ssid(id, ssid) {
            self.jack.quirk = Some(quirk.fixup);
            board = quirk.board;
        } else {
            // ALC1220 boards matched by the firmware's pin configurations.
            let mut configs = [(0u8, 0u32); 16];
            let mut count = 0;
            for pin in hda_quirks::pin_quirk_pins(id) {
                if count < configs.len() && !configs[..count].iter().any(|&(p, _)| p == pin) {
                    configs[count] = (pin, self.command(codec, pin, GET_CONFIG_DEFAULT, 0)?);
                    count += 1;
                }
            }
            let known_pins = &configs[..count];
            let lookup = |pin: u8| known_pins.iter().find(|&&(p, _)| p == pin).map_or(0, |&(_, c)| c);
            if let Some(quirk) = hda_quirks::by_pins(id, ssid, lookup) {
                self.jack.quirk = Some(quirk.fixup);
                board = quirk.board;
            }
        }
        let coef0 = self.coef_read(codec, 0).unwrap_or(0);
        for &coef in hda_quirks::eapd_coefs(id, coef0) {
            self.coef_update(codec, coef)?;
        }
        if let Some(fixup) = self.jack.quirk {
            for &coef in fixup.coefs {
                self.coef_update(codec, coef)?;
            }
        }
        kprintln!(
            "  hda         : codec {codec} Realtek {} ({id:08x}), subsystem {:04x}:{:04x}{}, coef0 {coef0:#06x}",
            known.name,
            ssid >> 16,
            ssid & 0xffff,
            match self.jack.quirk {
                Some(f) => alloc::format!(", fix-up {} ({board})", f.name),
                None => alloc::string::String::new(),
            }
        );
        Ok(())
    }

    /// After the output paths are on: remember the outputs and their roles,
    /// EAPD on the Realtek amplifier pins, fix-up pin controls, the first
    /// auto-mute.
    pub(super) fn realtek_outputs(
        &mut self,
        codec: u8,
        widgets: &[Widget; MAX_NODES],
        pin_info: &[(u32, u32); MAX_NODES],
    ) -> Result<(), HdaError> {
        self.jack.outputs.clear();
        let mut summary = Outputs::default();
        for &pin in &self.pins[..self.pin_count] {
            let (pin_caps, config) = pin_info[usize::from(pin)];
            let role = match (config >> 20) & 0xF {
                DEVICE_SPEAKER => Role::Speaker,
                DEVICE_HP_OUT => Role::Headphone,
                DEVICE_LINE_OUT => Role::LineOut,
                _ => continue,
            };
            let detect = can_sense(pin_caps, config);
            match role {
                Role::Speaker => summary.speakers = true,
                Role::LineOut => {
                    summary.line_outs = true;
                    summary.detect_lo |= detect;
                }
                Role::Headphone => summary.detect_hp |= detect,
            }
            let mut control = PIN_OUT_ENABLE;
            if pin_caps & PINCAP_HP_DRIVE != 0 {
                control |= PIN_HP_ENABLE;
            }
            self.jack.outputs.push(OutPin { pin, role, pin_caps, config, control });
        }
        self.jack.summary = summary;

        if hda_quirks::codec(self.jack.codec_id).is_some() {
            let eapd_off: &[u8] = self.jack.quirk.map_or(&[], |q| q.eapd_off);
            for pin in hda_quirks::EAPD_PINS {
                let index = usize::from(pin);
                if widgets[index].kind == W_PIN && pin_info[index].0 & PINCAP_EAPD != 0 {
                    let on = !eapd_off.contains(&pin);
                    self.command(codec, pin, SET_EAPD, if on { super::EAPD_ON } else { 0 })?;
                }
            }
            for &pin in eapd_off {
                self.command(codec, pin, SET_EAPD, 0)?;
            }
            if let Some(fixup) = self.jack.quirk {
                for &(pin, value) in fixup.pinctl {
                    self.command(codec, pin, SET_PIN_CONTROL, value)?;
                }
            }
        }
        let roles: alloc::vec::Vec<alloc::string::String> = self
            .jack
            .outputs
            .iter()
            .map(|o| {
                let sense = if can_sense(o.pin_caps, o.config) { "" } else { " (no jack sense)" };
                alloc::format!("{:#04x} {:?}{sense}", o.pin, o.role)
            })
            .collect();
        kprintln!("  hda         : outputs {}", roles.join(", "));
        self.jack.checked_ms = 0;
        self.jack.plugged = Plugged::default();
        self.jack_poll(true);
        Ok(())
    }

    /// Sense the jacks and mute/unmute outputs; `force` — apply even
    /// without a change (start-up) and without the time limit.
    pub(super) fn jack_poll(&mut self, force: bool) {
        let now = crate::time::uptime_ms();
        if !force && now.saturating_sub(self.jack.checked_ms) < POLL_MS {
            return;
        }
        self.jack.checked_ms = now;
        if self.jack.outputs.is_empty() {
            return;
        }
        let summary = self.jack.summary;
        if !summary.detect_hp && !summary.detect_lo && !force {
            return;
        }
        let codec = self.codec;
        let mut plugged = Plugged::default();
        for index in 0..self.jack.outputs.len() {
            let out = self.jack.outputs[index];
            if out.role == Role::Speaker || !can_sense(out.pin_caps, out.config) {
                continue;
            }
            let Ok(Some(present)) = self.pin_present(codec, out.pin, out.pin_caps) else {
                continue;
            };
            match out.role {
                Role::Headphone => plugged.headphones |= present,
                Role::LineOut => plugged.line_out |= present,
                Role::Speaker => {}
            }
        }
        if plugged == self.jack.plugged && !force {
            return;
        }
        let no_automute = self.jack.quirk.is_some_and(|q| q.no_automute);
        let vref_pin = self.jack.quirk.and_then(|q| q.hp_vref_pin);
        let mut muted = alloc::vec::Vec::new();
        for index in 0..self.jack.outputs.len() {
            let out = self.jack.outputs[index];
            let mute = !no_automute && hda_quirks::automute(out.role, summary, plugged);
            let mut control = if mute {
                0
            } else {
                let mut c = PIN_OUT_ENABLE;
                if out.pin_caps & PINCAP_HP_DRIVE != 0 {
                    c |= PIN_HP_ENABLE;
                }
                c
            };
            if Some(out.pin) == vref_pin && plugged.headphones && !mute {
                control |= hda_quirks::pinctl::VREF_100;
            }
            if mute {
                muted.push(alloc::format!("{:#04x}", out.pin));
            }
            if control != out.control || force {
                if self.command(codec, out.pin, SET_PIN_CONTROL, control).is_ok() {
                    self.jack.outputs[index].control = control;
                }
            }
        }
        if let Some(pin) = vref_pin {
            if !self.jack.outputs.iter().any(|o| o.pin == pin) {
                let control = if plugged.headphones {
                    hda_quirks::pinctl::HP | hda_quirks::pinctl::VREF_100
                } else {
                    hda_quirks::pinctl::HP
                };
                let _ = self.command(codec, pin, SET_PIN_CONTROL, control);
            }
        }
        if plugged != self.jack.plugged || force {
            kprintln!(
                "  hda         : jacks: headphones {}, line out {}; muted: {}",
                if plugged.headphones { "in" } else { "out" },
                if plugged.line_out { "in" } else { "out" },
                if muted.is_empty() { alloc::string::String::from("none") } else { muted.join(", ") }
            );
        }
        self.jack.plugged = plugged;
    }

    /// Plug in an output jack; `None` — the pin cannot tell.
    fn pin_present(&mut self, codec: u8, pin: u8, pin_caps: u32) -> Result<Option<bool>, HdaError> {
        if pin_caps & PINCAP_PRESENCE == 0 {
            return Ok(None);
        }
        if pin_caps & PINCAP_TRIGGER != 0 {
            self.command(codec, pin, EXECUTE_PIN_SENSE, 0)?;
            spin_us(200);
        }
        let sense = self.command(codec, pin, GET_PIN_SENSE, 0)?;
        Ok(Some(sense & (1 << 31) != 0))
    }
}

/// Whether a jack can report a plug: presence capability, not «no
/// presence detection» in the firmware's config, not a fixed device.
fn can_sense(pin_caps: u32, config: u32) -> bool {
    pin_caps & PINCAP_PRESENCE != 0 && config & MISC_NO_PRESENCE == 0 && config >> 30 != PORT_FIXED
}
