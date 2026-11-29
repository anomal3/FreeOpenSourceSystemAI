//! The disk step's table: disks, their partitions and the changes the person
//! asked for (29.11).
//!
//! Like Windows Setup the table has "Delete", "Format", "New" and "Extend",
//! but nothing is written when they are pressed: FossAi is installed onto a
//! whole disk (`gpt::Scheme::Slots` - EFI, two system slots for updates and
//! the state partition), and the target disk is erased and laid out at
//! installation time. The buttons change this model; installation is allowed
//! on a disk that has no live partitions left (all deleted, never had any, or
//! the FossAi layout created with "New"). Changes on other disks are dropped -
//! the screen says so.

use alloc::string::String;
use alloc::vec::Vec;

use disk::gpt;
use disk::guid::Guid;

use crate::disks::{Disk, Layout};
use crate::install::Plan;

/// What a partition is, by its type GUID.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Esp,
    Msr,
    Basic,
    Recovery,
    FossRoot,
    FossRootB,
    FossState,
    FossData,
    Linux,
    Other,
}

const MSR_TYPE: Guid = guid(0xE3C9_E316, 0x0B5C, 0x4DB8, [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE]);
const BASIC_TYPE: Guid = guid(0xEBD0_A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);
const RECOVERY_TYPE: Guid = guid(0xDE94_BBA4, 0x06D1, 0x4D40, [0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC]);
const LINUX_TYPE: Guid = guid(0x0FC6_3DAF, 0x8483, 0x4772, [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4]);

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
    Guid::new(a, b, c, d)
}

impl Kind {
    fn of(type_guid: Guid) -> Self {
        if type_guid == gpt::ESP_TYPE {
            Kind::Esp
        } else if type_guid == gpt::FREEOS_ROOT_TYPE {
            Kind::FossRoot
        } else if type_guid == gpt::FREEOS_ROOT_B_TYPE {
            Kind::FossRootB
        } else if type_guid == gpt::FREEOS_STATE_TYPE {
            Kind::FossState
        } else if type_guid == gpt::FREEOS_DATA_TYPE {
            Kind::FossData
        } else if type_guid == MSR_TYPE {
            Kind::Msr
        } else if type_guid == BASIC_TYPE {
            Kind::Basic
        } else if type_guid == RECOVERY_TYPE {
            Kind::Recovery
        } else if type_guid == LINUX_TYPE {
            Kind::Linux
        } else {
            Kind::Other
        }
    }
}

/// One partition of the model.
#[derive(Clone)]
pub struct Part {
    pub first: u64,
    pub last: u64,
    pub kind: Kind,
    pub name: String,
    pub deleted: bool,
    /// "Format" was pressed: it will be formatted (erased) at installation.
    pub format: bool,
}

/// How a disk was found.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Gpt,
    Empty,
    Mbr,
    Unreadable,
}

/// One disk of the model.
pub struct View {
    pub table: Table,
    pub parts: Vec<Part>,
    /// "New" was pressed: the FossAi layout is planned on the whole disk.
    pub created: bool,
    /// The MBR / unreadable table was "deleted" as a whole.
    pub cleared: bool,
}

impl View {
    /// Read a disk.
    #[must_use]
    pub fn read(disk: &Disk) -> Self {
        if !disk.is_usable() && disk.is_install_media {
            // The medium is not touched, not even read here: its table is
            // what the firmware booted from and nothing to choose.
            return Self { table: Table::Unreadable, parts: Vec::new(), created: false, cleared: false };
        }
        let (table, parts) = match crate::disks::read_layout(disk) {
            Layout::Gpt(table) => {
                let mut parts: Vec<Part> = table
                    .partitions
                    .iter()
                    .map(|p| Part {
                        first: p.first_lba,
                        last: p.last_lba,
                        kind: Kind::of(p.type_guid),
                        name: p.name_string(),
                        deleted: false,
                        format: false,
                    })
                    .collect();
                parts.sort_by_key(|p| p.first);
                (Table::Gpt, parts)
            }
            Layout::Empty => (Table::Empty, Vec::new()),
            Layout::Mbr => (Table::Mbr, Vec::new()),
            Layout::Unreadable => (Table::Unreadable, Vec::new()),
        };
        crate::logln!(
            "[setup] disk {} {}: {} partition(s){}",
            disk.bus,
            disk.size_text(),
            parts.len(),
            match table {
                Table::Mbr => ", MBR",
                Table::Unreadable => ", unreadable table",
                _ => "",
            }
        );
        Self { table, parts, created: false, cleared: false }
    }

    /// Partitions that will still be there (not deleted).
    pub fn live(&self) -> impl Iterator<Item = (usize, &Part)> {
        self.parts.iter().enumerate().filter(|(_, p)| !p.deleted)
    }

    /// The disk holds something the installation would erase that the person
    /// has not deleted: then the installer refuses it.
    #[must_use]
    pub fn occupied(&self) -> bool {
        if self.created {
            return false;
        }
        match self.table {
            Table::Mbr | Table::Unreadable => !self.cleared,
            _ => self.live().next().is_some(),
        }
    }

    /// Is there an installed FossAi (its first system slot).
    #[must_use]
    pub fn has_fossai(&self) -> bool {
        self.parts.iter().any(|p| p.kind == Kind::FossRoot)
    }

}

/// What a table row stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    /// A partition of the disk (`View::parts` index).
    Part(usize),
    /// A partition of the planned FossAi layout: 0 EFI, 1 slot A, 2 slot B, 3 data.
    Planned(u8),
    /// Unallocated space (the whole disk or what is left).
    Free,
    /// A whole disk the installer cannot read or choose (MBR, the medium).
    Whole,
}

/// One row of the table.
#[derive(Clone, Copy)]
pub struct Row {
    pub disk: usize,
    pub what: What,
    pub bytes: u64,
}

/// Rows of every disk, in the table's order.
#[must_use]
pub fn rows(disks: &[Disk], views: &[View], plans: &[Result<Plan, crate::install::Error>]) -> Vec<Row> {
    let mut out = Vec::new();
    for (index, (disk, view)) in disks.iter().zip(views).enumerate() {
        let sector = u64::from(disk.block_size);
        if view.created {
            if let Some(Ok(plan)) = plans.get(index) {
                let layout = &plan.layout;
                out.push(Row { disk: index, what: What::Planned(0), bytes: layout.esp.bytes(disk.block_size as usize) });
                if let Some(root) = layout.root {
                    out.push(Row { disk: index, what: What::Planned(1), bytes: root.bytes(disk.block_size as usize) });
                }
                if let Some(root_b) = layout.root_b {
                    out.push(Row { disk: index, what: What::Planned(2), bytes: root_b.bytes(disk.block_size as usize) });
                }
                if let Some(state) = layout.state {
                    out.push(Row { disk: index, what: What::Planned(3), bytes: state.bytes(disk.block_size as usize) });
                }
                continue;
            }
        }
        if disk.is_install_media || ((view.table == Table::Mbr || view.table == Table::Unreadable) && !view.cleared) {
            out.push(Row { disk: index, what: What::Whole, bytes: disk.bytes() });
            continue;
        }
        let mut live = view.live().peekable();
        if live.peek().is_none() {
            out.push(Row { disk: index, what: What::Free, bytes: disk.bytes() });
            continue;
        }
        let mut used = 0u64;
        for (at, part) in live {
            let bytes = (part.last.saturating_sub(part.first) + 1) * sector;
            used += bytes;
            out.push(Row { disk: index, what: What::Part(at), bytes });
        }
        // What is left outside the partitions (the GPT's own sectors aside).
        let free = disk.bytes().saturating_sub(used);
        if free > 16 * 1024 * 1024 {
            out.push(Row { disk: index, what: What::Free, bytes: free });
        }
    }
    out
}
