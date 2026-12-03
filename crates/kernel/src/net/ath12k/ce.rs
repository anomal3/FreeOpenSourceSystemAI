//! Copy engines and HTC: the pipes that carry WMI and HTT once the firmware
//! runs (Linux `ath12k/ce.c`, `htc.c`; numbers in `ath12k::ce`, `::hal`,
//! `::htc`).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use ath12k::ce::{self as proto, CeRing};
use ath12k::hal::{self, PtrLoc, RingGeom};
use ath12k::htc;

use super::hw::{Bar, Mem};

/// One SRNG ring in host memory.
pub struct Ring {
    pub mem: Mem,
    pub geom: RingGeom,
    /// The host's pointer (HP of a src ring, TP of a dst ring), in words.
    pub host: u32,
    /// Where the host publishes it.
    pub host_loc: PtrLoc,
    /// Byte offset of the device's pointer in rdp.
    pub device_at: usize,
}

impl Ring {
    pub fn new(kind: hal::RingKind, ring_num: u8, entries: u32) -> Result<Self, String> {
        let geom = RingGeom::of(kind, entries);
        let mem = Mem::new(geom.bytes(), 4096)?;
        let pointers = hal::ring_pointers(kind, ring_num, 0, true).map_err(|err| alloc::format!("{kind:?} {ring_num}: {err:?}"))?;
        let device_at = match pointers.device_ptr {
            PtrLoc::Rdp(at) => at as usize,
            other => return Err(alloc::format!("{kind:?} {ring_num}: device pointer at {other:?}")),
        };
        Ok(Self { mem, geom, host: 0, host_loc: pointers.host_ptr, device_at })
    }

    /// Program the ring's registers (UMAC rings).
    pub fn program(&self, bar: &Bar, setup: &hal::RingSetup) -> Result<usize, String> {
        let writes = hal::ring_init_writes(setup).map_err(|err| alloc::format!("{:?} {}: {err:?}", setup.kind, setup.ring_num))?;
        for (reg, value) in &writes {
            bar.write32(*reg, *value);
        }
        Ok(writes.len())
    }

    /// Publish the host pointer.
    pub fn publish(&self, bar: &Bar, wrp: Option<&Mem>) {
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        match self.host_loc {
            PtrLoc::Mmio(reg) => bar.write32(reg, self.host),
            PtrLoc::Wrp(at) => {
                if let Some(wrp) = wrp {
                    wrp.w32(at as usize, self.host);
                }
            }
            PtrLoc::Rdp(_) => {}
        }
    }

    /// The device's pointer, from rdp.
    pub fn device(&self, rdp: &Mem) -> u32 {
        rdp.r32(self.device_at)
    }

    pub fn entry_bytes(&self) -> usize {
        self.geom.entry_size as usize * 4
    }
}

/// Host → card pipe.
struct Src {
    ring: Ring,
    bufs: Mem,
    buf_len: usize,
}

/// Card → host pipe: buffer ring and completion ring.
struct Dst {
    ring: Ring,
    status: Ring,
    bufs: Mem,
    buf_len: usize,
    /// Dst ring entry of the oldest posted buffer.
    oldest: u32,
}

/// The copy engines of the card.
pub struct Ce {
    pub rdp: Mem,
    src: [Option<Src>; proto::CE_COUNT],
    dst: [Option<Dst>; proto::CE_COUNT],
    /// Frames received, by pipe.
    pub inbox: VecDeque<(usize, Vec<u8>)>,
    pub sent: u64,
    pub received: u64,
}

impl Ce {
    /// Allocate every ring the host owns (Linux `ath12k_ce_alloc_pipes`).
    pub fn new() -> Result<Self, String> {
        let rdp = Mem::new(hal::RDP_BYTES, 4096)?;
        let mut src: [Option<Src>; proto::CE_COUNT] = Default::default();
        let mut dst: [Option<Dst>; proto::CE_COUNT] = Default::default();
        for pipe in 0..proto::CE_COUNT {
            let attr = proto::HOST_CE_CONFIG[pipe];
            let buf_len = attr.src_sz_max as usize;
            let n = proto::ring_entries(pipe, CeRing::Src);
            if n > 0 {
                src[pipe] = Some(Src {
                    ring: Ring::new(hal::RingKind::CeSrc, pipe as u8, n)?,
                    bufs: Mem::new(n as usize * buf_len, 4096)?,
                    buf_len,
                });
            }
            let n = proto::ring_entries(pipe, CeRing::Dst);
            if n > 0 {
                dst[pipe] = Some(Dst {
                    ring: Ring::new(hal::RingKind::CeDst, pipe as u8, n)?,
                    status: Ring::new(hal::RingKind::CeDstStatus, pipe as u8, n)?,
                    bufs: Mem::new(n as usize * buf_len, 4096)?,
                    buf_len,
                    oldest: 0,
                });
            }
        }
        Ok(Self { rdp, src, dst, inbox: VecDeque::new(), sent: 0, received: 0 })
    }

    /// Program the pipes and post receive buffers (Linux
    /// `ath12k_ce_init_pipes` + `ath12k_ce_rx_post_buf`).
    pub fn start(&mut self, bar: &Bar, log: &mut impl FnMut(String)) -> Result<(), String> {
        let mut writes = 0;
        for pipe in 0..proto::CE_COUNT {
            if let Some(src) = &self.src[pipe] {
                let setup = proto::ce_ring_setup(pipe, CeRing::Src, src.ring.mem.phys, self.rdp.phys, None)
                    .ok_or_else(|| alloc::format!("CE {pipe}: no src ring setup"))?;
                writes += src.ring.program(bar, &setup)?;
            }
            if let Some(dst) = &self.dst[pipe] {
                let setup = proto::ce_ring_setup(pipe, CeRing::Dst, dst.ring.mem.phys, self.rdp.phys, None)
                    .ok_or_else(|| alloc::format!("CE {pipe}: no dst ring setup"))?;
                writes += dst.ring.program(bar, &setup)?;
                let ctrl = hal::ce_dst_ctrl_reg(pipe as u8);
                let old = bar.read32(ctrl);
                bar.write32(ctrl, hal::ce_dst_ctrl_value(old, proto::ce_dst_max_len(pipe)));
                let setup = proto::ce_ring_setup(pipe, CeRing::DstStatus, dst.status.mem.phys, self.rdp.phys, None)
                    .ok_or_else(|| alloc::format!("CE {pipe}: no status ring setup"))?;
                writes += dst.status.program(bar, &setup)?;
            }
        }
        let mut posted = 0;
        for pipe in 0..proto::CE_COUNT {
            let Some(dst) = &mut self.dst[pipe] else { continue };
            for _ in 0..proto::rx_buf_needed(pipe) {
                let index = dst.ring.geom.index(dst.ring.host);
                let addr = dst.bufs.phys + (index as usize * dst.buf_len) as u64;
                dst.ring.mem.put(dst.ring.geom.byte_offset(dst.ring.host), &proto::encode_dst_desc(addr));
                dst.ring.host = dst.ring.geom.next(dst.ring.host);
                posted += 1;
            }
            dst.ring.publish(bar, None);
        }
        log(alloc::format!("CE: 9 pipes programmed ({writes} register writes), {posted} receive buffers posted"));
        Ok(())
    }

    /// Send one HTC frame on `pipe` with transfer id `eid`.
    pub fn send(&mut self, bar: &Bar, pipe: usize, eid: u8, frame: &[u8]) -> Result<(), String> {
        let Some(src) = self.src.get_mut(pipe).and_then(Option::as_mut) else {
            return Err(alloc::format!("CE {pipe} has no send ring"));
        };
        if frame.len() > src.buf_len {
            return Err(alloc::format!("a {}-byte frame does not fit CE {pipe} ({} bytes)", frame.len(), src.buf_len));
        }
        let until = crate::time::uptime_ms() + 1_000;
        loop {
            let tp = src.ring.device(&self.rdp);
            if src.ring.geom.src_num_free(src.ring.host, tp) > 0 {
                break;
            }
            if crate::time::uptime_ms() > until {
                return Err(alloc::format!("CE {pipe}: the card takes nothing (HP {} TP {tp})", src.ring.host));
            }
            crate::sched::sleep_ms(1);
        }
        let index = src.ring.geom.index(src.ring.host) as usize;
        let addr = src.bufs.phys + (index * src.buf_len) as u64;
        src.bufs.put(index * src.buf_len, frame);
        src.ring
            .mem
            .put(src.ring.geom.byte_offset(src.ring.host), &proto::encode_src_desc(addr, frame.len() as u16, u16::from(eid), false));
        src.ring.host = src.ring.geom.next(src.ring.host);
        src.ring.publish(bar, None);
        self.sent += 1;
        Ok(())
    }

    /// Take completed receives into `inbox`, give the buffers back.
    pub fn poll(&mut self, bar: &Bar) {
        for pipe in 0..proto::CE_COUNT {
            let Some(dst) = self.dst.get_mut(pipe).and_then(Option::as_mut) else { continue };
            let hp = dst.status.device(&self.rdp);
            let mut count = 0;
            while dst.status.host != hp && dst.status.geom.dst_num_pending(hp, dst.status.host) > 0 {
                let at = dst.status.geom.byte_offset(dst.status.host);
                let mut desc = [0u8; proto::DST_STATUS_DESC_LEN];
                dst.status.mem.get(at, &mut desc);
                let len = proto::dst_status_length(&desc).unwrap_or(0) as usize;
                let word0 = u32::from_le_bytes([desc[0], desc[1], desc[2], desc[3]]);
                dst.status.mem.w32(at, proto::dst_status_clear_length(word0));
                dst.status.host = dst.status.geom.next(dst.status.host);
                let index = dst.oldest as usize;
                dst.oldest = (dst.oldest + 1) % dst.ring.geom.num_entries;
                if len > 0 && len <= dst.buf_len {
                    let mut frame = alloc::vec![0u8; len];
                    dst.bufs.get(index * dst.buf_len, &mut frame);
                    self.inbox.push_back((pipe, frame));
                    self.received += 1;
                }
                // Give a buffer back at the ring's head.
                let slot = dst.ring.geom.index(dst.ring.host) as usize;
                let addr = dst.bufs.phys + (slot * dst.buf_len) as u64;
                dst.ring.mem.put(dst.ring.geom.byte_offset(dst.ring.host), &proto::encode_dst_desc(addr));
                dst.ring.host = dst.ring.geom.next(dst.ring.host);
                count += 1;
            }
            if count > 0 {
                dst.status.publish(bar, None);
                dst.ring.publish(bar, None);
            }
        }
    }

    /// Pointers of every ring, for `ath12k diag`.
    pub fn describe(&self) -> String {
        let mut out = String::new();
        for pipe in 0..proto::CE_COUNT {
            if let Some(src) = &self.src[pipe] {
                out.push_str(&alloc::format!(" CE{pipe}s {}/{}", src.ring.host, src.ring.device(&self.rdp)));
            }
            if let Some(dst) = &self.dst[pipe] {
                out.push_str(&alloc::format!(
                    " CE{pipe}d {} st {}/{}",
                    dst.ring.host,
                    dst.status.host,
                    dst.status.device(&self.rdp)
                ));
            }
        }
        out
    }
}

/// HTC over the copy engines.
pub struct Htc {
    pub control: htc::Endpoint,
    pub wmi: Option<htc::Endpoint>,
    pub htt: Option<htc::Endpoint>,
    pub credit_size: u16,
    pub credits: u16,
    /// WMI/HTT payloads received: (endpoint id, payload).
    pub inbox: VecDeque<(u8, Vec<u8>)>,
}

impl Htc {
    pub fn new() -> Self {
        Self { control: htc::Endpoint::control(), wmi: None, htt: None, credit_size: 0, credits: 0, inbox: VecDeque::new() }
    }

    /// Sort what the copy engines received: credits, control messages,
    /// endpoint payloads.
    pub fn take(&mut self, ce: &mut Ce, log: &mut impl FnMut(String)) {
        while let Some((pipe, frame)) = ce.inbox.pop_front() {
            let rx = match htc::parse_rx(&frame) {
                Ok(rx) => rx,
                Err(err) => {
                    log(alloc::format!("HTC: a {}-byte frame on CE {pipe} does not parse: {err:?}", frame.len()));
                    continue;
                }
            };
            if !rx.trailer.is_empty() {
                if let Ok(reports) = htc::parse_credit_reports(rx.trailer) {
                    for report in reports {
                        if let Some(wmi) = self.wmi.as_mut().filter(|e| e.eid == report.eid) {
                            wmi.add_credits(u32::from(report.credits));
                        }
                    }
                }
            }
            self.inbox.push_back((rx.hdr.eid, rx.payload.to_vec()));
        }
    }

    fn wait_control(
        &mut self,
        bar: &Bar,
        ce: &mut Ce,
        id: u16,
        ms: u64,
        log: &mut impl FnMut(String),
    ) -> Result<Vec<u8>, String> {
        let until = crate::time::uptime_ms() + ms;
        loop {
            ce.poll(bar);
            self.take(ce, log);
            if let Some(at) = self
                .inbox
                .iter()
                .position(|(eid, payload)| *eid == htc::EP_CONTROL && htc::control_msg_id(payload) == Some(id))
            {
                return Ok(self.inbox.remove(at).map(|(_, p)| p).unwrap_or_default());
            }
            if crate::time::uptime_ms() > until {
                return Err(alloc::format!(
                    "HTC: no control message {id} in {} ms (CE sent {}, received {};{})",
                    ms,
                    ce.sent,
                    ce.received,
                    ce.describe()
                ));
            }
            crate::sched::sleep_ms(1);
        }
    }

    /// READY, connect HTT and WMI, SETUP_COMPLETE_EX (Linux
    /// `ath12k_htc_wait_target` … `ath12k_htc_start`).
    pub fn start(&mut self, bar: &Bar, ce: &mut Ce, log: &mut impl FnMut(String)) -> Result<(), String> {
        let ready = self.wait_control(bar, ce, htc::MSG_READY, 3_000, log)?;
        let ready = htc::parse_ready(&ready).map_err(|err| alloc::format!("HTC READY: {err:?}"))?;
        if ready.credit_count == 0 || ready.credit_size == 0 {
            return Err(alloc::format!("HTC READY without credits: {ready:?}"));
        }
        self.credit_size = ready.credit_size;
        self.credits = ready.credit_count;
        log(alloc::format!(
            "HTC: READY, {} credits of {} bytes, {} endpoints",
            ready.credit_count,
            ready.credit_size,
            ready.max_endpoints
        ));
        for service in [htc::SVC_HTT_DATA_MSG, htc::SVC_WMI_CONTROL] {
            let alloc = if service == htc::SVC_WMI_CONTROL { htc::wmi_credit_allocation(self.credits, 1) } else { 0 };
            let request = htc::connect_service_req(service, htc::connect_flags(service, alloc));
            let frame = self.control.wrap(&request, self.credit_size).map_err(|err| alloc::format!("HTC: {err:?}"))?;
            ce.send(bar, usize::from(self.control.ul_pipe), self.control.eid, &frame)?;
            let response = self.wait_control(bar, ce, htc::MSG_CONNECT_SERVICE_RESP, 3_000, log)?;
            let response = htc::parse_connect_resp(&response).map_err(|err| alloc::format!("HTC connect {service:#x}: {err:?}"))?;
            let endpoint =
                htc::Endpoint::from_connect(service, &response, alloc).map_err(|err| alloc::format!("HTC connect {service:#x}: {err:?}"))?;
            log(alloc::format!(
                "HTC: service {service:#06x} on endpoint {} (pipes {} up / {} down, max {} bytes, {} credits)",
                endpoint.eid,
                endpoint.ul_pipe,
                endpoint.dl_pipe,
                endpoint.max_msg_len,
                endpoint.tx_credits
            ));
            if service == htc::SVC_WMI_CONTROL {
                self.wmi = Some(endpoint);
            } else {
                self.htt = Some(endpoint);
            }
        }
        let frame = self
            .control
            .wrap(&htc::setup_complete_ex(), self.credit_size)
            .map_err(|err| alloc::format!("HTC: {err:?}"))?;
        ce.send(bar, usize::from(self.control.ul_pipe), self.control.eid, &frame)?;
        log(String::from("HTC: setup complete"));
        Ok(())
    }

    /// Send a WMI message (command header + TLVs), waiting for credits.
    pub fn send_wmi(&mut self, bar: &Bar, ce: &mut Ce, message: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        let until = crate::time::uptime_ms() + 3_000;
        loop {
            let Some(wmi) = self.wmi.as_mut() else {
                return Err(String::from("WMI endpoint not connected"));
            };
            match wmi.wrap(message, self.credit_size) {
                Ok(frame) => {
                    let (pipe, eid) = (usize::from(wmi.ul_pipe), wmi.eid);
                    return ce.send(bar, pipe, eid, &frame);
                }
                Err(htc::HtcError::NoCredit { .. }) if crate::time::uptime_ms() < until => {
                    ce.poll(bar);
                    self.take(ce, log);
                    crate::sched::sleep_ms(1);
                }
                Err(err) => return Err(alloc::format!("WMI send: {err:?}")),
            }
        }
    }

    /// Send an HTT message (no credits).
    pub fn send_htt(&mut self, bar: &Bar, ce: &mut Ce, message: &[u8]) -> Result<(), String> {
        let Some(htt) = self.htt.as_mut() else {
            return Err(String::from("HTT endpoint not connected"));
        };
        let frame = htt.wrap(message, self.credit_size).map_err(|err| alloc::format!("HTT send: {err:?}"))?;
        let (pipe, eid) = (usize::from(htt.ul_pipe), htt.eid);
        ce.send(bar, pipe, eid, &frame)
    }

    /// Next payload of the WMI endpoint, if any.
    pub fn next_wmi(&mut self) -> Option<Vec<u8>> {
        let eid = self.wmi?.eid;
        let at = self.inbox.iter().position(|(e, _)| *e == eid)?;
        self.inbox.remove(at).map(|(_, p)| p)
    }

    /// Next payload of the HTT endpoint, if any.
    pub fn next_htt(&mut self) -> Option<Vec<u8>> {
        let eid = self.htt?.eid;
        let at = self.inbox.iter().position(|(e, _)| *e == eid)?;
        self.inbox.remove(at).map(|(_, p)| p)
    }
}
