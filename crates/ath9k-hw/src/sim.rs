//! A register file that behaves enough like an AR9002 for the sequences to
//! run on the host: the RTC comes up, calibrations finish, the EEPROM
//! window returns an image, RX DMA stops when asked.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::hw::Hw;
use crate::regs::*;

pub struct Sim {
    pub regs: BTreeMap<u32, u32>,
    pub writes: Vec<(u32, u32)>,
    pub log: Vec<String>,
    pub eeprom: Vec<u16>,
    latch: u32,
    pub time_us: u64,
}

impl Sim {
    pub fn new(srev: u32, eeprom: Vec<u16>) -> Self {
        let mut regs = BTreeMap::new();
        regs.insert(AR_SREV, srev);
        regs.insert(AR_RTC_STATUS, AR_RTC_STATUS_ON);
        Self { regs, writes: Vec::new(), log: Vec::new(), eeprom, latch: 0, time_us: 0 }
    }

    /// Last value written to `reg`.
    pub fn last(&self, reg: u32) -> Option<u32> {
        self.writes.iter().rev().find(|(r, _)| *r == reg).map(|(_, v)| *v)
    }

    pub fn get(&self, reg: u32) -> u32 {
        self.regs.get(&reg).copied().unwrap_or(0)
    }
}

impl Hw for Sim {
    fn read(&mut self, reg: u32) -> u32 {
        if (AR5416_EEPROM_OFFSET..AR5416_EEPROM_OFFSET + 0x2000).contains(&reg) {
            let word = ((reg - AR5416_EEPROM_OFFSET) >> 2) as usize;
            self.latch = u32::from(self.eeprom.get(word).copied().unwrap_or(0xffff));
            return 0;
        }
        match reg {
            AR_EEPROM_STATUS_DATA => self.latch,
            // Calibrations and the NF measurement finish at once.
            AR9002_PHY_AGC_CONTROL => {
                let v = self.get(reg) & !(AR_PHY_AGC_CONTROL_CAL | AR_PHY_AGC_CONTROL_NF);
                self.regs.insert(reg, v);
                v
            }
            r if r == ar_phy_timing_ctrl4(0) => {
                let v = self.get(reg) & !AR_PHY_TIMING_CTRL4_DO_CAL;
                self.regs.insert(reg, v);
                v
            }
            _ => self.get(reg),
        }
    }

    fn write(&mut self, reg: u32, value: u32) {
        self.writes.push((reg, value));
        let value = match reg {
            // RX DMA stops when told to.
            AR_CR if value & AR_CR_RXD != 0 => 0,
            AR_SREV => return,
            AR_RTC_STATUS => return,
            _ => value,
        };
        self.regs.insert(reg, value);
    }

    fn delay_us(&mut self, us: u32) {
        self.time_us += u64::from(us);
    }

    fn now_us(&mut self) -> u64 {
        self.time_us
    }

    fn log(&mut self, line: core::fmt::Arguments<'_>) {
        self.log.push(alloc::format!("{line}"));
    }
}
