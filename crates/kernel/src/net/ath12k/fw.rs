//! Firmware files and the QMI conversation that boots the WLAN side of the
//! card (Linux `ath12k/qmi.c`; the messages are `ath12k::qmi`, the router
//! packets `ath12k::qrtr`, both carried by [`super::mhi::Mhi`]).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use ath12k::qmi;
use ath12k::qrtr::{self, Addr};

use super::hw::{Bar, Mem};
use super::mhi::Mhi;

/// Where the firmware may be, in order: the directory the driver program
/// named, the package `wifi-ath12k`, the system.
pub const SEARCH: [&str; 2] = ["/opt/wifi-ath12k/lib/firmware", "/lib/firmware"];
/// Below each root.
pub const SUBDIR: &str = "ath12k/WCN7850/hw2.0";

/// Our QRTR port for the QMI client.
const OUR_PORT: u32 = 0x4000;

fn open(path: &str) -> Option<alloc::boxed::Box<dyn crate::vfs::Node>> {
    match crate::fs::resolve_as(crate::vfs::perm::Credentials::ROOT, path, crate::vfs::perm::Access::NONE) {
        Some(Ok(node)) => Some(node),
        _ => None,
    }
}

/// Read a whole file.
pub fn read(path: &str) -> Result<Vec<u8>, String> {
    let node = open(path).ok_or_else(|| alloc::format!("{path} is not there"))?;
    let size = node.metadata().size as usize;
    let mut bytes = alloc::vec![0u8; size];
    let mut done = 0;
    while done < size {
        let n = node
            .read_at(done as u64, &mut bytes[done..])
            .map_err(|err| alloc::format!("{path}: read failed at {done}: {err:?}"))?;
        if n == 0 {
            return Err(alloc::format!("{path}: ends at {done} of {size} bytes"));
        }
        done += n;
    }
    Ok(bytes)
}

/// The first firmware directory that has `amss.bin`, `m3.bin` and `board-2.bin`.
pub fn find_dir(hint: Option<&str>) -> Option<String> {
    let mut roots: Vec<&str> = Vec::new();
    if let Some(hint) = hint.filter(|h| !h.is_empty()) {
        roots.push(hint);
    }
    roots.extend(SEARCH);
    for root in roots {
        let dir = alloc::format!("{}/{SUBDIR}", root.trim_end_matches('/'));
        if ["amss.bin", "m3.bin", "board-2.bin"].iter().all(|f| open(&alloc::format!("{dir}/{f}")).is_some()) {
            return Some(dir);
        }
    }
    None
}

/// The files, read.
pub struct Files {
    pub dir: String,
    pub amss: Vec<u8>,
    pub m3: Vec<u8>,
    pub board2: Vec<u8>,
}

pub fn load(dir: &str) -> Result<Files, String> {
    Ok(Files {
        amss: read(&alloc::format!("{dir}/amss.bin"))?,
        m3: read(&alloc::format!("{dir}/m3.bin"))?,
        board2: read(&alloc::format!("{dir}/board-2.bin"))?,
        dir: String::from(dir),
    })
}

/// What the PCI side knows for the board data name.
#[derive(Clone)]
pub struct Ids {
    pub vendor: u16,
    pub device: u16,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
    pub variant: Option<String>,
}

/// What the firmware boot leaves behind: memory the firmware lives in (must
/// stay allocated while it runs) and what it said about itself.
pub struct Booted {
    pub target_mem: Vec<Mem>,
    pub m3: Mem,
    pub cap: qmi::TargetCap,
    pub board_name: String,
}

/// QRTR node + QMI client over the MHI IPCR channels.
pub struct Client<'a> {
    pub mhi: &'a mut Mhi,
    pub bar: &'a Bar,
    remote_node: u32,
    server: Option<Addr>,
    txn: u16,
    responses: VecDeque<Vec<u8>>,
    indications: VecDeque<Vec<u8>>,
    gone: bool,
}

impl<'a> Client<'a> {
    pub fn new(mhi: &'a mut Mhi, bar: &'a Bar) -> Self {
        Self {
            mhi,
            bar,
            remote_node: qrtr::NODE_BCAST,
            server: None,
            txn: 0,
            responses: VecDeque::new(),
            indications: VecDeque::new(),
            gone: false,
        }
    }

    /// Take what came on channel 21 and sort it.
    fn pump(&mut self, log: &mut impl FnMut(String)) {
        self.mhi.pump(self.bar);
        while let Some(raw) = self.mhi.inbox.pop_front() {
            let packet = match qrtr::decode(&raw) {
                Ok(packet) => packet,
                Err(err) => {
                    log(alloc::format!("QRTR: a packet of {} bytes does not parse: {err:?}", raw.len()));
                    continue;
                }
            };
            match qrtr::Type::from_u32(packet.kind) {
                Some(qrtr::Type::Hello) => {
                    if self.remote_node != packet.src.node {
                        log(alloc::format!("QRTR: HELLO from node {}", packet.src.node));
                        self.remote_node = packet.src.node;
                        let _ = self.mhi.send(self.bar, &qrtr::hello(packet.src.node));
                    }
                }
                Some(qrtr::Type::NewServer) => {
                    if let Some(server) = qrtr::server(packet.payload) {
                        log(alloc::format!(
                            "QRTR: NEW_SERVER service {:#x} version {} instance {} at node {} port {:#x}",
                            server.service,
                            server.version(),
                            server.instance_id(),
                            server.node,
                            server.port
                        ));
                        if server.service == qmi::SERVICE_WLFW && server.instance == qmi::QRTR_INSTANCE_WCN7850 {
                            self.server = Some(Addr { node: server.node, port: server.port });
                        } else if server.service == qmi::SERVICE_WLFW && self.server.is_none() {
                            // Another instance number (ath11k cards, newer
                            // firmware): take it, say so.
                            log(String::from("QRTR: WLFW with an unexpected instance; using it"));
                            self.server = Some(Addr { node: server.node, port: server.port });
                        }
                    }
                }
                Some(qrtr::Type::DelServer) | Some(qrtr::Type::Bye) => {
                    if let Some(server) = self.server {
                        if packet.src.node == server.node {
                            log(alloc::format!("QRTR: the firmware's node {} said goodbye", server.node));
                            self.gone = true;
                        }
                    }
                }
                Some(qrtr::Type::Data) => {
                    if packet.confirm_rx {
                        let _ = self.mhi.send(self.bar, &qrtr::resume_tx(packet.dst, packet.src));
                    }
                    if packet.dst.port != OUR_PORT {
                        continue;
                    }
                    match qmi::classify(packet.payload) {
                        Ok(qmi::Incoming::Response { .. }) => self.responses.push_back(packet.payload.to_vec()),
                        Ok(qmi::Incoming::Indication(id)) => {
                            log(alloc::format!("QMI: indication {id:#06x} ({} bytes)", packet.payload.len()));
                            self.indications.push_back(packet.payload.to_vec());
                        }
                        Ok(qmi::Incoming::Request { msg_id, .. }) => {
                            log(alloc::format!("QMI: the firmware sent request {msg_id:#06x}; no handler"));
                        }
                        Err(err) => log(alloc::format!("QMI: a message does not parse: {err:?}")),
                    }
                }
                Some(qrtr::Type::ResumeTx) | Some(qrtr::Type::DelClient) | Some(qrtr::Type::NewLookup) => {}
                _ => log(alloc::format!("QRTR: packet type {} ignored", packet.kind)),
            }
        }
    }

    /// HELLO, then wait for the WLFW server.
    pub fn find_server(&mut self, log: &mut impl FnMut(String)) -> Result<Addr, String> {
        self.mhi.send(self.bar, &qrtr::hello(qrtr::NODE_BCAST))?;
        log(String::from("QRTR: HELLO sent, waiting for the WLFW service (0x45)"));
        let started = crate::time::uptime_ms();
        let mut asked = false;
        loop {
            self.pump(log);
            if let Some(server) = self.server {
                return Ok(server);
            }
            let waited = crate::time::uptime_ms() - started;
            if waited > 3_000 && !asked && self.remote_node != qrtr::NODE_BCAST {
                // The card's name service normally announces on HELLO; ask
                // explicitly as a QMI client's lookup would.
                asked = true;
                let mut payload = [0u8; qrtr::CTRL_LEN];
                payload[..4].copy_from_slice(&(qrtr::Type::NewLookup as u32).to_le_bytes());
                payload[4..8].copy_from_slice(&qmi::SERVICE_WLFW.to_le_bytes());
                payload[8..12].copy_from_slice(&qmi::QRTR_INSTANCE_WCN7850.to_le_bytes());
                let packet = qrtr::encode(
                    qrtr::Type::NewLookup,
                    Addr { node: qrtr::LOCAL_NODE, port: OUR_PORT },
                    Addr { node: self.remote_node, port: qrtr::PORT_CTRL },
                    false,
                    &payload,
                );
                let _ = self.mhi.send(self.bar, &packet);
                log(String::from("QRTR: no announcement in 3 s; NEW_LOOKUP sent"));
            }
            if waited > 15_000 {
                return Err(alloc::format!(
                    "QRTR: no WLFW service in 15 s (remote node {}, {} packets in); {}",
                    if self.remote_node == qrtr::NODE_BCAST { String::from("unknown") } else { alloc::format!("{}", self.remote_node) },
                    self.mhi.counters.rx_packets,
                    self.mhi.registers(self.bar)
                ));
            }
            crate::sched::sleep_ms(2);
        }
    }

    /// Send a request built for a fresh transaction, wait for its response.
    pub fn request(
        &mut self,
        name: &str,
        msg_id: u16,
        build: impl FnOnce(u16) -> Vec<u8>,
        log: &mut impl FnMut(String),
    ) -> Result<Vec<u8>, String> {
        let server = self.server.ok_or_else(|| String::from("QMI: no server"))?;
        self.txn = self.txn.wrapping_add(1).max(1);
        let txn = self.txn;
        let message = build(txn);
        self.mhi.send(self.bar, &qrtr::data(OUR_PORT, server, &message))?;
        let started = crate::time::uptime_ms();
        loop {
            self.pump(log);
            if let Some(at) = self.responses.iter().position(|r| {
                matches!(qmi::classify(r), Ok(qmi::Incoming::Response { txn: t, msg_id: m }) if t == txn && m == msg_id)
            }) {
                let response = self.responses.remove(at).unwrap_or_default();
                return Ok(response);
            }
            if self.gone {
                return Err(alloc::format!("QMI {name}: the firmware went away"));
            }
            if crate::time::uptime_ms() - started > u64::from(qmi::TIMEOUT_MS) {
                return Err(alloc::format!("QMI {name} ({msg_id:#06x}): no response in 10 s"));
            }
            crate::sched::sleep_ms(1);
        }
    }

    /// Wait for an indication.
    pub fn indication(&mut self, id: u16, ms: u64, log: &mut impl FnMut(String)) -> Result<Vec<u8>, String> {
        let started = crate::time::uptime_ms();
        loop {
            self.pump(log);
            if let Some(at) = self.indications.iter().position(|m| matches!(qmi::classify(m), Ok(qmi::Incoming::Indication(i)) if i == id)) {
                return Ok(self.indications.remove(at).unwrap_or_default());
            }
            if self.gone {
                return Err(alloc::format!("QMI: the firmware went away waiting for indication {id:#06x}"));
            }
            if crate::time::uptime_ms() - started > ms {
                return Err(alloc::format!("QMI: no indication {id:#06x} in {} s", ms / 1000));
            }
            crate::sched::sleep_ms(1);
        }
    }

    /// The whole WLFW sequence up to "firmware ready" and mission mode
    /// (Linux `ath12k_qmi_event_server_arrive` … `ath12k_core_qmi_firmware_ready`).
    pub fn boot(&mut self, files: &Files, ids: &Ids, log: &mut impl FnMut(String)) -> Result<Booted, String> {
        let check = |name: &str, msg_id: u16, response: &[u8]| -> Result<(), String> {
            qmi::parse_response(response, msg_id)
                .map(|_| ())
                .map_err(|err| alloc::format!("QMI {name}: {err:?}"))
        };

        // 1. Capabilities, indications, host capabilities.
        let phy = match self.request("PHY_CAP", qmi::MSG_PHY_CAP, qmi::phy_cap_req, log) {
            Ok(response) => match qmi::parse_phy_cap_resp(&response) {
                Ok(phy) => {
                    log(alloc::format!("QMI: PHY capability {phy:?}"));
                    Some(phy)
                }
                Err(err) => {
                    log(alloc::format!("QMI: PHY capability refused ({err:?}); assuming 2 links, no MLO"));
                    None
                }
            },
            Err(err) => {
                log(alloc::format!("{err}; assuming 2 links, no MLO"));
                None
            }
        };
        let response = self.request("IND_REGISTER", qmi::MSG_IND_REGISTER, qmi::ind_register_req, log)?;
        match qmi::parse_ind_register_resp(&response) {
            Ok(status) => log(alloc::format!("QMI: indications registered, fw_status {status:?}")),
            Err(err) => return Err(alloc::format!("QMI IND_REGISTER: {err:?}")),
        }
        let host_cap = qmi::HostCap::wcn7850(phy.as_ref(), 0);
        let response = self.request("HOST_CAP", qmi::MSG_HOST_CAP, |txn| qmi::host_cap_req(txn, &host_cap), log)?;
        check("HOST_CAP", qmi::MSG_HOST_CAP, &response)?;
        log(String::from("QMI: host capabilities accepted"));

        // 2. Memory for the firmware (possibly asked twice).
        let mut target_mem: Vec<Mem> = Vec::new();
        loop {
            let ind = self.indication(qmi::IND_REQUEST_MEM, 10_000, log)?;
            let segments = qmi::parse_request_mem_ind(&ind).map_err(|err| alloc::format!("QMI REQUEST_MEM: {err:?}"))?;
            let total: u64 = segments.iter().map(|s| u64::from(s.size)).sum();
            log(alloc::format!("QMI: the firmware asks for {} segments, {} KiB", segments.len(), total / 1024));
            target_mem.clear();
            let mut answer = Vec::new();
            let mut failed = false;
            for segment in &segments {
                if !qmi::mem_type_host_allocates(segment.mem_type) || segment.size == 0 {
                    answer.push(qmi::MemSegResponse { addr: 0, size: segment.size, mem_type: segment.mem_type, restore: 0 });
                    continue;
                }
                match Mem::new(segment.size as usize, qmi::MEM_CHUNK_ALIGN as usize) {
                    Ok(mem) => {
                        answer.push(qmi::MemSegResponse { addr: mem.phys, size: segment.size, mem_type: segment.mem_type, restore: 0 });
                        target_mem.push(mem);
                    }
                    Err(err) => {
                        log(alloc::format!("QMI: segment of {} KiB type {}: {err}", segment.size / 1024, segment.mem_type));
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                // Linux: answer with no segments; the firmware asks again in
                // smaller chunks.
                target_mem.clear();
                let response = self.request("RESPOND_MEM", qmi::MSG_RESPOND_MEM, |txn| qmi::respond_mem_req(txn, &[]), log)?;
                log(alloc::format!("QMI: told the firmware to ask in smaller chunks ({:?})", qmi::parse_response(&response, qmi::MSG_RESPOND_MEM).err()));
                continue;
            }
            let response = self.request("RESPOND_MEM", qmi::MSG_RESPOND_MEM, |txn| qmi::respond_mem_req(txn, &answer), log)?;
            check("RESPOND_MEM", qmi::MSG_RESPOND_MEM, &response)?;
            log(alloc::format!("QMI: {} segments given to the firmware", target_mem.len()));
            break;
        }
        self.indication(qmi::IND_FW_MEM_READY, 10_000, log)?;
        log(String::from("QMI: firmware memory ready"));

        // 3. Who the chip is, board data, M3.
        let response = self.request("CAP", qmi::MSG_CAP, qmi::cap_req, log)?;
        let cap = qmi::parse_cap_resp(&response).map_err(|err| alloc::format!("QMI CAP: {err:?}"))?;
        log(alloc::format!(
            "QMI: chip id {:?} family {:?} board id {:?} soc id {:?} fw version {:#x} '{}' build '{}'",
            cap.chip_id,
            cap.chip_family,
            cap.board_id,
            cap.soc_id,
            cap.fw_version.unwrap_or(0),
            String::from_utf8_lossy(&cap.fw_build_timestamp),
            String::from_utf8_lossy(&cap.fw_build_id)
        ));
        let identity = ath12k::bdf::Identity {
            vendor: ids.vendor,
            device: ids.device,
            subsystem_vendor: ids.subsystem_vendor,
            subsystem_device: ids.subsystem_device,
            chip_id: cap.chip_id.unwrap_or(0),
            board_id: cap.board_id_or_default(),
            variant: ids.variant.clone(),
        };
        let file_id = cap.board_id_or_default();
        match ath12k::bdf::regdb(&files.board2, &identity) {
            Ok((name, data)) => {
                let data = &data[..data.len().min(qmi::BOARD_SIZE_WCN7850)];
                self.download("REGDB", file_id, qmi::BDF_TYPE_REGDB, data, log)?;
                log(alloc::format!("QMI: regulatory database ({} bytes, '{name}') downloaded", data.len()));
            }
            Err(err) => log(alloc::format!("QMI: no regulatory database in board-2.bin ({err:?}); going on")),
        }
        let (board_name, board) = match ath12k::bdf::board_data(&files.board2, &identity) {
            Ok(found) => found,
            Err(err) => {
                let known = ath12k::bdf::names(&files.board2, ath12k::bdf::Kind::Board).unwrap_or_default();
                let near: Vec<&String> = known.iter().filter(|n| n.contains(&alloc::format!("{:04x}", ids.subsystem_vendor))).take(6).collect();
                return Err(alloc::format!(
                    "board data '{}' not in board-2.bin ({err:?}; {} names, e.g. {near:?})",
                    identity.board_name(),
                    known.len()
                ));
            }
        };
        let board = &board[..board.len().min(qmi::BOARD_SIZE_WCN7850)];
        self.download("BDF", file_id, qmi::bdf_type_for(board), board, log)?;
        log(alloc::format!("QMI: board data ({} bytes) for '{board_name}' downloaded", board.len()));
        let m3 = Mem::new(files.m3.len(), 64 * 1024)?;
        m3.put(0, &files.m3);
        let response = self.request("M3_INFO", qmi::MSG_M3_INFO, |txn| qmi::m3_info_req(txn, m3.phys, files.m3.len() as u32), log)?;
        check("M3_INFO", qmi::MSG_M3_INFO, &response)?;
        log(alloc::format!("QMI: M3 image ({} bytes at {:#x}) accepted", files.m3.len(), m3.phys));

        // 4. Firmware ready → INI, CE configuration, mission mode.
        self.indication(qmi::IND_FW_READY, 30_000, log)?;
        log(String::from("QMI: FIRMWARE READY"));
        Ok(Booted { target_mem, m3, cap, board_name })
    }

    fn download(&mut self, name: &str, file_id: u32, bdf_type: u8, data: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        for segment in qmi::bdf_segments(data) {
            let response =
                self.request(name, qmi::MSG_BDF_DOWNLOAD, |txn| qmi::bdf_download_req(txn, file_id, bdf_type, &segment), log)?;
            qmi::parse_response(&response, qmi::MSG_BDF_DOWNLOAD)
                .map_err(|err| alloc::format!("QMI {name} segment {}: {err:?}", segment.seg_id))?;
        }
        Ok(())
    }

    /// After FIRMWARE READY: INI, CE configuration with the shadow
    /// registers, mission mode (Linux `ath12k_qmi_firmware_start`).
    pub fn start_mission(&mut self, shadow: &[u32], log: &mut impl FnMut(String)) -> Result<(), String> {
        let response = self.request("WLAN_INI", qmi::MSG_WLAN_INI, |txn| qmi::wlan_ini_req(txn, true), log)?;
        if let Err(err) = qmi::parse_response(&response, qmi::MSG_WLAN_INI) {
            log(alloc::format!("QMI: WLAN_INI refused ({err:?}); going on"));
        }
        let response = self.request("WLAN_CFG", qmi::MSG_WLAN_CFG, |txn| qmi::wlan_cfg_req(txn, shadow), log)?;
        qmi::parse_response(&response, qmi::MSG_WLAN_CFG).map_err(|err| alloc::format!("QMI WLAN_CFG: {err:?}"))?;
        let response = self.request("WLAN_MODE", qmi::MSG_WLAN_MODE, |txn| qmi::wlan_mode_req(txn, qmi::MODE_NORMAL), log)?;
        qmi::parse_response(&response, qmi::MSG_WLAN_MODE).map_err(|err| alloc::format!("QMI WLAN_MODE: {err:?}"))?;
        log(alloc::format!("QMI: CE configuration ({} shadow registers) taken, mission mode on", shadow.len()));
        Ok(())
    }

    /// Keep the QRTR side alive while other layers work (answers
    /// RESUME_TX, notices the firmware leaving).
    pub fn idle(&mut self, log: &mut impl FnMut(String)) -> bool {
        self.pump(log);
        !self.gone
    }
}
