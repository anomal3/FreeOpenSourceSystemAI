//! AR5416-style DMA descriptors of the AR9002 family (`struct ar5416_desc`,
//! `ar9002_set_txdesc`, `ar9002_hw_proc_txdesc`, `ath9k_hw_setuprxdesc`,
//! `ath9k_hw_rxprocdesc`) and the 802.11 header padding the MAC inserts
//! (`ath_tx_prepare`, `ath9k_cmn_rx_skb_postprocess`).
//!
//! A descriptor is little-endian 32-bit words: `link`, `data`, `ctl0`,
//! `ctl1`, then ten more control words and ten status words for transmit,
//! or nine status words for receive.

/// Words of a transmit descriptor (4 + 10 control + 10 status).
pub const TX_WORDS: usize = 24;
/// Words of a receive descriptor (4 + 9 status).
pub const RX_WORDS: usize = 13;
/// `AR_BufLen`: the largest buffer one descriptor can describe.
pub const MAX_BUF_LEN: u32 = 0x0fff;
/// `FCS_LEN`.
pub const FCS_LEN: usize = 4;

// ctl0
const AR_FRAME_LEN: u32 = 0x0000_0fff;
const AR_XMIT_POWER0_S: u32 = 16;
const AR_RTS_ENABLE: u32 = 0x0040_0000;
const AR_CLR_DEST_MASK: u32 = 0x0100_0000;
const AR_TX_INTR_REQ: u32 = 0x2000_0000;
const AR_CTS_ENABLE: u32 = 0x8000_0000;
// ctl1
const AR_FRAME_TYPE_S: u32 = 20;
const AR_NO_ACK: u32 = 0x0100_0000;
// ctl2
const AR_DUR_UPDATE_ENA: u32 = 0x0000_8000;
const AR_XMIT_DATA_TRIES_S: [u32; 4] = [16, 20, 24, 28];
// ctl3
const AR_XMIT_RATE_S: [u32; 4] = [0, 8, 16, 24];
// ctl4/5
const AR_PACKET_DUR: u32 = 0x7fff;
const AR_RTSCTS_QUAL: u32 = 0x8000;
// ctl7
const AR_2040: [u32; 4] = [0x0000_0001, 0x0000_0020, 0x0000_0400, 0x0000_8000];
const AR_GI: [u32; 4] = [0x0000_0002, 0x0000_0040, 0x0000_0800, 0x0001_0000];
const AR_CHAIN_SEL_S: [u32; 4] = [2, 7, 12, 17];
const AR_RTSCTS_RATE_S: u32 = 20;
const AR_STBC: [u32; 4] = [0x1000_0000, 0x2000_0000, 0x4000_0000, 0x8000_0000];
// ctl9..11
const AR_XMIT_POWER_HI_S: u32 = 24;

// tx status
const AR_TX_BA_STATUS: u32 = 0x4000_0000;
const AR_FRM_XMIT_OK: u32 = 0x0000_0001;
const AR_EXCESSIVE_RETRIES: u32 = 0x0000_0002;
const AR_FIFO_UNDERRUN: u32 = 0x0000_0004;
const AR_FILTERED: u32 = 0x0000_0008;
const AR_TX_DELIM_UNDERRUN: u32 = 0x0001_0000;
const AR_TX_DATA_UNDERRUN: u32 = 0x0002_0000;
const AR_DESC_CFG_ERR: u32 = 0x0004_0000;
const AR_TX_TIMER_EXPIRED: u32 = 0x0008_0000;
const AR_TX_DONE: u32 = 0x0000_0001;

// rx
const AR_RX_INTR_REQ: u32 = 0x0000_2000;
const AR_DATA_LEN: u32 = 0x0000_0fff;
const AR_RX_MORE: u32 = 0x0000_1000;
const AR_RX_DONE: u32 = 0x0000_0001;
const AR_RX_FRAME_OK: u32 = 0x0000_0002;
const AR_CRC_ERR: u32 = 0x0000_0004;
const AR_DECRYPT_CRC_ERR: u32 = 0x0000_0008;
const AR_PHY_ERR: u32 = 0x0000_0010;
const AR_MICHAEL_ERR: u32 = 0x0000_0020;
const AR_RX_KEY_IDX_VALID: u32 = 0x0000_0100;
const AR_RX_MORE_AGGR: u32 = 0x0001_0000;
const AR_RX_AGGR: u32 = 0x0002_0000;
const AR_POST_DELIM_CRC_ERR: u32 = 0x0004_0000;
const AR_DECRYPT_BUSY_ERR: u32 = 0x4000_0000;
const AR_KEY_MISS: u32 = 0x8000_0000;
const AR_RX_GI: u32 = 0x0000_0001;
const AR_RX_2040: u32 = 0x0000_0002;

/// Rate series flags (`ATH9K_RATESERIES_*`).
pub const SERIES_RTS_CTS: u8 = 0x01;
pub const SERIES_2040: u8 = 0x02;
pub const SERIES_HALFGI: u8 = 0x04;
pub const SERIES_STBC: u8 = 0x08;

/// `ath9k_pkt_type`.
pub const PKT_TYPE_NORMAL: u8 = 0;
pub const PKT_TYPE_ATIM: u8 = 1;
pub const PKT_TYPE_PSPOLL: u8 = 2;
pub const PKT_TYPE_BEACON: u8 = 3;
pub const PKT_TYPE_PROBE_RESP: u8 = 4;

/// One entry of the multi-rate retry series (`ath9k_11n_rate_series`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RateSeries {
    pub tries: u8,
    /// Hardware rate code ([`crate::rate`]).
    pub rate: u8,
    /// Air time of the frame at this rate, µs (RTS/CTS NAV).
    pub pkt_duration: u16,
    /// Transmit chains.
    pub chain_sel: u8,
    pub flags: u8,
}

/// What a transmit descriptor says (`ath_tx_info`, one buffer, no
/// aggregation, no hardware key).
#[derive(Clone, Copy, Debug, Default)]
pub struct TxDescInfo {
    pub link: u32,
    pub buf_addr: u32,
    /// Bytes in the buffer (with the header padding).
    pub buf_len: u16,
    /// Frame length on the air: without padding, with FCS.
    pub pkt_len: u16,
    pub no_ack: bool,
    pub int_req: bool,
    pub clr_dest_mask: bool,
    pub frame_type: u8,
    pub rates: [RateSeries; 4],
    /// Per-series power cap, half dB (`MAX_RATE_POWER` with TPC off).
    pub txpower: u8,
    pub rtscts_rate: u8,
    pub rts: bool,
    pub cts: bool,
    pub dur_update: bool,
}

/// `ar9002_set_txdesc` for a single-buffer, unaggregated frame.
#[must_use]
pub fn build_tx(info: &TxDescInfo) -> [u32; TX_WORDS] {
    let mut d = [0u32; TX_WORDS];
    d[0] = info.link;
    d[1] = info.buf_addr;
    let mut ctl2 = if info.dur_update { AR_DUR_UPDATE_ENA } else { 0 };
    let mut ctl3 = 0;
    let mut ctl4 = 0;
    let mut ctl5 = 0;
    let mut ctl7 = (u32::from(info.rtscts_rate) << AR_RTSCTS_RATE_S) & 0x0ff0_0000;
    for (i, s) in info.rates.iter().enumerate() {
        ctl2 |= (u32::from(s.tries) & 0xf) << AR_XMIT_DATA_TRIES_S[i];
        ctl3 |= u32::from(s.rate) << AR_XMIT_RATE_S[i];
        let dur = (u32::from(s.pkt_duration) & AR_PACKET_DUR) | if s.flags & SERIES_RTS_CTS != 0 { AR_RTSCTS_QUAL } else { 0 };
        if i < 2 {
            ctl4 |= dur << (16 * i);
        } else {
            ctl5 |= dur << (16 * (i - 2));
        }
        if s.flags & SERIES_2040 != 0 {
            ctl7 |= AR_2040[i];
        }
        if s.flags & SERIES_HALFGI != 0 {
            ctl7 |= AR_GI[i];
        }
        if s.flags & SERIES_STBC != 0 {
            ctl7 |= AR_STBC[i];
        }
        ctl7 |= (u32::from(s.chain_sel) & 0x7) << AR_CHAIN_SEL_S[i];
    }
    let power = u32::from(info.txpower) & 0x3f;
    d[2] = (u32::from(info.pkt_len) & AR_FRAME_LEN)
        | (power << AR_XMIT_POWER0_S)
        | if info.int_req { AR_TX_INTR_REQ } else { 0 }
        | if info.clr_dest_mask { AR_CLR_DEST_MASK } else { 0 }
        | if info.rts {
            AR_RTS_ENABLE
        } else if info.cts {
            AR_CTS_ENABLE
        } else {
            0
        };
    d[3] = (u32::from(info.buf_len) & MAX_BUF_LEN)
        | ((u32::from(info.frame_type) << AR_FRAME_TYPE_S) & 0x00f0_0000)
        | if info.no_ack { AR_NO_ACK } else { 0 };
    // (One buffer: no AR_TxMore.)
    d[4] = ctl2;
    d[5] = ctl3;
    d[6] = ctl4;
    d[7] = ctl5;
    d[8] = 0; // ctl6: no aggregation, no key (EncrType clear)
    d[9] = ctl7;
    d[10] = 0; // ctl8
    d[11] = power << AR_XMIT_POWER_HI_S;
    d[12] = power << AR_XMIT_POWER_HI_S;
    d[13] = power << AR_XMIT_POWER_HI_S;
    d
}

/// Result of a transmit (`struct ath_tx_status`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TxStatus {
    pub acked: bool,
    pub excessive_retries: bool,
    pub filtered: bool,
    pub fifo_underrun: bool,
    pub data_underrun: bool,
    pub delim_underrun: bool,
    pub desc_cfg_err: bool,
    pub timer_expired: bool,
    /// Index of the rate series the last attempt used.
    pub final_index: u8,
    pub short_retries: u8,
    pub long_retries: u8,
    pub seqnum: u16,
    /// RSSI of the ACK.
    pub ack_rssi: i8,
    pub timestamp: u32,
    pub block_ack: bool,
}

/// `ar9002_hw_proc_txdesc`: `None` while the hardware has not finished.
#[must_use]
pub fn parse_tx_status(d: &[u32; TX_WORDS]) -> Option<TxStatus> {
    let s9 = d[23];
    if s9 & AR_TX_DONE == 0 {
        return None;
    }
    let s0 = d[14];
    let s1 = d[15];
    let s5 = d[19];
    Some(TxStatus {
        acked: s1 & AR_FRM_XMIT_OK != 0,
        excessive_retries: s1 & AR_FRM_XMIT_OK == 0 && s1 & AR_EXCESSIVE_RETRIES != 0,
        filtered: s1 & AR_FRM_XMIT_OK == 0 && s1 & AR_FILTERED != 0,
        fifo_underrun: s1 & AR_FRM_XMIT_OK == 0 && s1 & AR_FIFO_UNDERRUN != 0,
        data_underrun: s1 & AR_TX_DATA_UNDERRUN != 0,
        delim_underrun: s1 & AR_TX_DELIM_UNDERRUN != 0,
        desc_cfg_err: s1 & AR_DESC_CFG_ERR != 0,
        timer_expired: s1 & AR_TX_TIMER_EXPIRED != 0,
        final_index: ((s9 & 0x0060_0000) >> 21) as u8,
        short_retries: ((s1 & 0xf0) >> 4) as u8,
        long_retries: ((s1 & 0xf00) >> 8) as u8,
        seqnum: ((s9 & 0x1ffe) >> 1) as u16,
        ack_rssi: (s5 >> 24) as u8 as i8,
        timestamp: d[16],
        block_ack: s0 & AR_TX_BA_STATUS != 0,
    })
}

/// `ath9k_hw_setuprxdesc`: a fresh receive descriptor for a buffer of
/// `size` bytes, link to nothing yet.
#[must_use]
pub fn rx_desc(buf_addr: u32, size: u32, int_req: bool) -> [u32; RX_WORDS] {
    let mut d = [0u32; RX_WORDS];
    d[1] = buf_addr;
    d[3] = (size & MAX_BUF_LEN) | if int_req { AR_RX_INTR_REQ } else { 0 };
    d
}

/// A received frame's status (`struct ath_rx_status`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RxStatus {
    /// Bytes DMA'd into the buffer (frame with FCS, header padding included).
    pub datalen: u16,
    /// The frame continues in the next descriptor.
    pub more: bool,
    /// Combined RSSI over the noise floor, dB (`ATH9K_RSSI_BAD` = -128).
    pub rssi: i8,
    pub rssi_ctl: [i8; 3],
    /// Hardware rate code (bit 7: MCS).
    pub rate: u8,
    pub keyix: Option<u8>,
    pub crc_error: bool,
    pub phy_error: Option<u8>,
    pub decrypt_error: bool,
    pub mic_error: bool,
    pub key_miss: bool,
    /// The status words contradict each other.
    pub corrupt: bool,
    pub is_aggr: bool,
    pub more_aggr: bool,
    pub short_gi: bool,
    pub ht40: bool,
    pub decrypt_busy: bool,
    pub timestamp: u32,
    pub antenna: u32,
}

/// `ATH9K_RSSI_BAD`.
pub const RSSI_BAD: i8 = -128;

impl RxStatus {
    /// Anything that means "drop this frame" (CRC, PHY, corrupt
    /// descriptor). Decryption errors and key misses do not count: with no
    /// keys in the cache, every protected frame is a key miss and passes up
    /// as it is (`ath9k_cmn_rx_accept`).
    #[must_use]
    pub const fn is_bad(&self) -> bool {
        self.crc_error || self.phy_error.is_some() || self.corrupt
    }
}

/// `ath9k_hw_rxprocdesc`: `None` while the hardware still owns it.
#[must_use]
pub fn parse_rx_status(d: &[u32; RX_WORDS]) -> Option<RxStatus> {
    let s = |i: usize| d[4 + i];
    let s8 = s(8);
    if s8 & AR_RX_DONE == 0 {
        return None;
    }
    let mut rs = RxStatus {
        datalen: (s(1) & AR_DATA_LEN) as u16,
        more: s(1) & AR_RX_MORE != 0,
        rate: (s(0) >> 24) as u8,
        timestamp: s(2),
        antenna: s(3) >> 8,
        short_gi: s(3) & AR_RX_GI != 0,
        ht40: s(3) & AR_RX_2040 != 0,
        is_aggr: s8 & AR_RX_AGGR != 0,
        more_aggr: s8 & AR_RX_MORE_AGGR != 0,
        decrypt_busy: s8 & AR_DECRYPT_BUSY_ERR != 0,
        keyix: if s8 & AR_RX_KEY_IDX_VALID != 0 { Some(((s8 & 0xfe00) >> 9) as u8) } else { None },
        ..RxStatus::default()
    };
    if s8 & AR_POST_DELIM_CRC_ERR != 0 {
        rs.rssi = RSSI_BAD;
        rs.rssi_ctl = [RSSI_BAD; 3];
    } else {
        rs.rssi = (s(4) >> 24) as u8 as i8;
        rs.rssi_ctl = [s(0) as u8 as i8, (s(0) >> 8) as u8 as i8, (s(0) >> 16) as u8 as i8];
    }
    if s8 & AR_RX_FRAME_OK == 0 {
        if s8 & AR_PHY_ERR != 0 {
            rs.phy_error = Some(((s8 & 0xff00) >> 8) as u8);
        } else if s8 & AR_CRC_ERR != 0 {
            rs.crc_error = true;
        } else if s8 & AR_DECRYPT_CRC_ERR != 0 {
            rs.decrypt_error = true;
        } else if s8 & AR_MICHAEL_ERR != 0 {
            rs.mic_error = true;
        }
    } else {
        if s8 & (AR_CRC_ERR | AR_PHY_ERR | AR_DECRYPT_CRC_ERR | AR_MICHAEL_ERR) != 0 {
            rs.corrupt = true;
        }
        // Only up to MCS16; everything above is invalid.
        if rs.rate >= 0x90 {
            rs.corrupt = true;
        }
    }
    if s8 & AR_KEY_MISS != 0 {
        rs.key_miss = true;
    }
    Some(rs)
}

/// `ieee80211_hdrlen` from the frame control field (little-endian u16).
#[must_use]
pub const fn hdrlen(fc: u16) -> usize {
    let ftype = (fc >> 2) & 0x3;
    let order = fc & 0x8000 != 0;
    match ftype {
        // Extension frames.
        3 => 4,
        // Data: 4-address, QoS, HT control.
        2 => {
            let mut len = if fc & 0x0300 == 0x0300 { 30 } else { 24 };
            if fc & 0x0080 != 0 {
                len += 2;
                if order {
                    len += 4;
                }
            }
            len
        }
        0 => {
            if order {
                28
            } else {
                24
            }
        }
        // Control: CTS and ACK are 10 bytes, the rest 16.
        _ => {
            if fc & 0x00e0 == 0x00c0 {
                10
            } else {
                16
            }
        }
    }
}

/// Bytes the MAC puts after the 802.11 header so the body starts 4-byte
/// aligned (0 or 2).
#[must_use]
pub const fn pad_size(fc: u16) -> usize {
    hdrlen(fc) & 3
}

/// Copy a frame into a transmit buffer with the header padding inserted
/// (`ath_tx_prepare`). Returns the bytes used, `None` if it does not fit.
#[must_use]
pub fn copy_tx_frame(frame: &[u8], buf: &mut [u8]) -> Option<usize> {
    if frame.len() < 2 {
        return None;
    }
    let fc = u16::from_le_bytes([frame[0], frame[1]]);
    let hdr = hdrlen(fc);
    let pad = pad_size(fc);
    if pad != 0 && frame.len() > hdr {
        let total = frame.len() + pad;
        if total > buf.len() {
            return None;
        }
        buf[..hdr].copy_from_slice(&frame[..hdr]);
        buf[hdr..hdr + pad].fill(0);
        buf[hdr + pad..total].copy_from_slice(&frame[hdr..]);
        Some(total)
    } else {
        if frame.len() > buf.len() {
            return None;
        }
        buf[..frame.len()].copy_from_slice(frame);
        Some(frame.len())
    }
}

/// Take a received frame out of its DMA buffer: drop the header padding
/// (`ath9k_cmn_rx_skb_postprocess`) and the FCS. `data` is the `datalen`
/// bytes the MAC wrote. Returns the 802.11 frame length written to `out`.
#[must_use]
pub fn copy_rx_frame(data: &[u8], out: &mut [u8]) -> Option<usize> {
    if data.len() < 2 + FCS_LEN {
        return None;
    }
    let fc = u16::from_le_bytes([data[0], data[1]]);
    let hdr = hdrlen(fc);
    let pad = pad_size(fc);
    let (src_hdr, body): (&[u8], &[u8]) = if pad != 0 && data.len() >= hdr + pad + FCS_LEN {
        (&data[..hdr], &data[hdr + pad..data.len() - FCS_LEN])
    } else {
        (&data[..0], &data[..data.len() - FCS_LEN])
    };
    let len = src_hdr.len() + body.len();
    if len > out.len() {
        return None;
    }
    out[..src_hdr.len()].copy_from_slice(src_hdr);
    out[src_hdr.len()..len].copy_from_slice(body);
    Some(len)
}
