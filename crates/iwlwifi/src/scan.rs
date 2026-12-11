//! The UMAC scan request, versions 14–17 (`iwl_scan_req_umac_v17`, 1940
//! bytes; Linux `iwl_mvm_scan_umac_v14_and_above`). The firmware walks the
//! channels itself, sends probe requests built from our template and hands
//! every beacon and probe response to the host as an ordinary received frame
//! (`REPLY_RX_MPDU_CMD`); `SCAN_COMPLETE_UMAC` ends the scan.

use crate::cmd::Band;
use alloc::vec;
use alloc::vec::Vec;

/// Size of the request.
pub const SCAN_REQ_SIZE: usize = 1940;
/// Channels a request holds (`SCAN_MAX_NUM_CHANS_V3`).
pub const MAX_CHANNELS: usize = 67;
/// Directed SSIDs a request holds (`PROBE_OPTION_MAX`).
pub const MAX_SSIDS: usize = 20;
/// The `uid` this driver gives its scans.
pub const UID: u32 = 0;

// General flags (`IWL_UMAC_SCAN_GEN_FLAGS_V2_*`).
pub const GEN_PASS_ALL: u16 = 1 << 1;
pub const GEN_USE_ALL_RX_CHAINS: u16 = 1 << 6;
pub const GEN_ADAPTIVE_DWELL: u16 = 1 << 7;
pub const GEN_FORCE_PASSIVE: u16 = 1 << 11;
/// Channel list flags.
pub const CHANNEL_FLAG_ENABLE_CHAN_ORDER: u8 = 1 << 5;

const GENERAL: usize = 8;
const CHANNELS: usize = 8 + 36;
const PERIODIC: usize = 8 + 576;
const PROBE: usize = 8 + 588;
/// The probe template inside the request: four segments, then 512 bytes.
const PREQ_BUF: usize = PROBE + 20;

/// Supported rates of a 2.4 GHz probe request (1, 2, 5.5, 11 basic; 6–54).
const IES_2GHZ: [u8; 16] = [1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 50, 4, 0x30, 0x48, 0x60, 0x6c];
/// Supported rates of a 5 GHz probe request (6, 12, 24 basic; 6–54).
const IES_5GHZ: [u8; 10] = [1, 8, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c];

fn put16(out: &mut [u8], at: usize, v: u16) {
    out[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Build a one-shot scan.
///
/// `version`: the `SCAN_REQ_UMAC` version of the firmware (14–17);
/// `mac_id`: the MAC context (or link) the scan reports TSF against;
/// `ssids`: networks to probe by name (empty: one wildcard probe; hidden
/// networks need their name here); `passive`: listen only; `associated`:
/// leave the home channel for at most 120 ms and come back for 30 ms between
/// channels (`IWL_SCAN_TYPE_WILD`), else no limits.
#[must_use]
pub fn request(version: u8, mac_id: u8, addr: [u8; 6], channels: &[(Band, u8)], ssids: &[&[u8]], passive: bool, associated: bool) -> Vec<u8> {
    let mut out = vec![0u8; SCAN_REQ_SIZE];
    put32(&mut out, 0, UID);
    put32(&mut out, 4, 6); // ooc_priority: IWL_SCAN_PRIORITY_EXT_6

    // general_params (v11)
    let directed = ssids.iter().any(|s| !s.is_empty());
    let mut flags = GEN_PASS_ALL | GEN_ADAPTIVE_DWELL;
    if passive {
        flags |= GEN_FORCE_PASSIVE;
    } else if ssids.len() == 1 && directed {
        flags |= GEN_USE_ALL_RX_CHAINS;
    }
    put16(&mut out, GENERAL, flags);
    out[GENERAL + 3] = mac_id;
    out[GENERAL + 4] = 10; // active dwell, LMAC 0 and 1
    out[GENERAL + 5] = 10;
    out[GENERAL + 6] = 2; // adaptive dwell: APs on 2.4 GHz
    out[GENERAL + 7] = 8; // on 5 GHz
    out[GENERAL + 8] = 10; // on social channels
    put16(&mut out, GENERAL + 10, if directed { 100 } else { 300 });
    if associated {
        for lmac in 0..2 {
            put32(&mut out, GENERAL + 12 + lmac * 4, 120); // max_out_of_time
            put32(&mut out, GENERAL + 20 + lmac * 4, 30); // suspend_time
        }
    }
    put32(&mut out, GENERAL + 28, 6); // scan_priority
    out[GENERAL + 32] = 110; // passive dwell
    out[GENERAL + 33] = 110;

    // channel_params (v7): flags, count, n_aps_override, 67 × 8 bytes
    let n = channels.len().min(MAX_CHANNELS);
    out[CHANNELS] = CHANNEL_FLAG_ENABLE_CHAN_ORDER;
    out[CHANNELS + 1] = n as u8;
    out[CHANNELS + 2] = 10; // IWL_SCAN_ADWELL_N_APS_GO_FRIENDLY
    out[CHANNELS + 3] = 2; // IWL_SCAN_ADWELL_N_APS_SOCIAL_CHS
    // Probe with every SSID of the request on every channel (bitmap of
    // `direct_scan` entries); a passive scan probes nothing.
    let n_ssids = if ssids.is_empty() { 1 } else { ssids.len().min(MAX_SSIDS) };
    let bitmap: u32 = if passive { 0 } else { (1u32 << n_ssids) - 1 };
    for (i, &(band, number)) in channels.iter().take(n).enumerate() {
        let at = CHANNELS + 4 + i * 8;
        let mut cfg_flags = bitmap;
        if band == Band::B6 {
            cfg_flags = 1 << 0; // IWL_UHB_CHAN_CFG_FLAG_FORCE_PASSIVE
        }
        if version >= 17 {
            cfg_flags |= u32::from(band.phy()) << 30;
        }
        put32(&mut out, at, cfg_flags);
        out[at + 4] = number;
        if version < 17 {
            out[at + 5] = band.phy();
        }
        out[at + 6] = 1; // iter_count
        out[at + 7] = 0; // iter_interval
    }

    // periodic_params: one iteration now.
    put16(&mut out, PERIODIC, 0);
    out[PERIODIC + 2] = 1;

    // probe_params (v4): the template
    let mut at = PREQ_BUF;
    // mac header: probe request, DA/BSSID broadcast, SA ours, then SSID IE
    // of length 0 (the firmware puts the probed SSID there).
    out[at] = 0x40;
    out[at + 4..at + 10].copy_from_slice(&[0xff; 6]);
    out[at + 10..at + 16].copy_from_slice(&addr);
    out[at + 16..at + 22].copy_from_slice(&[0xff; 6]);
    out[at + 24] = 0;
    out[at + 25] = 0;
    put16(&mut out, PROBE, 0);
    put16(&mut out, PROBE + 2, 26);
    at += 26;
    let segment = |out: &mut Vec<u8>, index: usize, ies: &[u8], at: &mut usize| {
        put16(out, PROBE + 4 + index * 4, (*at - PREQ_BUF) as u16);
        put16(out, PROBE + 6 + index * 4, ies.len() as u16);
        out[*at..*at + ies.len()].copy_from_slice(ies);
        *at += ies.len();
    };
    segment(&mut out, 0, &IES_2GHZ, &mut at);
    segment(&mut out, 1, &IES_5GHZ, &mut at);
    segment(&mut out, 2, &[], &mut at);
    // common_data: nothing more.
    put16(&mut out, PROBE + 16, (at - PREQ_BUF) as u16);
    put16(&mut out, PROBE + 18, 0);

    // direct_scan: SSID elements, the wildcard when none named.
    let direct = PROBE + 536;
    if !passive {
        let names: Vec<&[u8]> = if ssids.is_empty() { vec![&[][..]] } else { ssids.iter().take(MAX_SSIDS).copied().collect() };
        for (i, name) in names.iter().enumerate() {
            let e = direct + i * 34;
            let len = name.len().min(32);
            out[e] = 0; // WLAN_EID_SSID
            out[e + 1] = len as u8;
            out[e + 2..e + 2 + len].copy_from_slice(&name[..len]);
        }
    }
    out
}

/// Channels for a full scan from the NVM/MCC channel flags: valid ones,
/// 6 GHz only when `uhb`.
#[must_use]
pub fn channels_from_flags(flags: &[u32], uhb: bool) -> Vec<(Band, u8)> {
    let mut out = Vec::new();
    for (index, &f) in flags.iter().enumerate() {
        if f & crate::cmd::chan::VALID == 0 {
            continue;
        }
        if let Some((band, number)) = crate::cmd::nvm_channel(index) {
            if band == Band::B6 && !uhb {
                continue;
            }
            out.push((band, number));
        }
    }
    out.truncate(MAX_CHANNELS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_scan_layout() {
        let r = request(15, 0, [2, 0, 0, 0, 0, 7], &[(Band::B2, 1), (Band::B5, 36)], &[], false, false);
        assert!(r[20..36].iter().all(|&b| b == 0));
        let a = request(15, 0, [0; 6], &[(Band::B2, 1)], &[], false, true);
        assert_eq!(&a[20..28], &[120, 0, 0, 0, 120, 0, 0, 0]);
        assert_eq!(&a[28..36], &[30, 0, 0, 0, 30, 0, 0, 0]);
        assert_eq!(r.len(), SCAN_REQ_SIZE);
        assert_eq!(u32::from_le_bytes(r[4..8].try_into().unwrap()), 6);
        assert_eq!(u16::from_le_bytes([r[8], r[9]]), GEN_PASS_ALL | GEN_ADAPTIVE_DWELL);
        assert_eq!(&r[12..14], &[10, 10]);
        assert_eq!(u16::from_le_bytes([r[18], r[19]]), 300);
        assert_eq!(&r[40..42], &[110, 110]);
        // channel list at 44: flags, count 2, overrides
        assert_eq!(&r[44..48], &[CHANNEL_FLAG_ENABLE_CHAN_ORDER, 2, 10, 2]);
        // first channel: ssid bitmap 1, channel 1, band 2.4 (1), iter 1
        assert_eq!(&r[48..56], &[1, 0, 0, 0, 1, 1, 1, 0]);
        assert_eq!(&r[56..64], &[1, 0, 0, 0, 36, 0, 1, 0]);
        // periodic at 584: interval 0, one iteration
        assert_eq!(&r[584..588], &[0, 0, 1, 0]);
        // template: header length 26, frame control 0x40, SA ours
        assert_eq!(&r[596..600], &[0, 0, 26, 0]);
        assert_eq!(r[616], 0x40);
        assert_eq!(&r[626..632], &[2, 0, 0, 0, 0, 7]);
        // 2.4 GHz IEs right after the header
        assert_eq!(&r[600..604], &[26, 0, 16, 0]);
        assert_eq!(&r[616 + 26..616 + 28], &[1, 8]);
        assert_eq!(&r[604..608], &[42, 0, 10, 0]);
        // wildcard SSID element in direct_scan[0]
        assert_eq!(&r[1132..1134], &[0, 0]);
    }

    #[test]
    fn directed_and_v17() {
        let r = request(17, 3, [0; 6], &[(Band::B5, 149)], &[b"Home"], false, false);
        assert_eq!(u16::from_le_bytes([r[8], r[9]]), GEN_PASS_ALL | GEN_ADAPTIVE_DWELL | GEN_USE_ALL_RX_CHAINS);
        assert_eq!(r[11], 3);
        assert_eq!(u16::from_le_bytes([r[18], r[19]]), 100);
        // v17: band in bits 30–31 of the flags (5 GHz is 0), not in the byte
        assert_eq!(&r[48..56], &[1, 0, 0, 0, 149, 0, 1, 0]);
        assert_eq!(&r[1132..1138], &[0, 4, b'H', b'o', b'm', b'e']);
        let p = request(15, 0, [0; 6], &[(Band::B2, 6)], &[], true, false);
        assert_eq!(u16::from_le_bytes([p[8], p[9]]) & GEN_FORCE_PASSIVE, GEN_FORCE_PASSIVE);
        assert_eq!(&p[48..52], &[0, 0, 0, 0]);
    }

    #[test]
    fn channel_list_from_flags() {
        let mut flags = alloc::vec![0u32; 110];
        flags[0] = crate::cmd::chan::VALID;
        flags[14] = crate::cmd::chan::VALID;
        flags[60] = crate::cmd::chan::VALID;
        assert_eq!(channels_from_flags(&flags, false), alloc::vec![(Band::B2, 1), (Band::B5, 36)]);
        assert_eq!(channels_from_flags(&flags, true).len(), 3);
    }
}
