//! Data frames ↔ Ethernet: the 802.11 header with the station's addresses
//! and LLC/SNAP (RFC 1042) in front of the EtherType, A-MSDU on receive.

use alloc::vec::Vec;

use crate::frame::{FROM_DS, Frame, TO_DS};

pub const SNAP: [u8; 6] = [0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00];
/// 802.1H bridge tunnel (IPX and AppleTalk ARP keep it).
pub const BRIDGE_TUNNEL: [u8; 6] = [0xaa, 0xaa, 0x03, 0x00, 0x00, 0xf8];

/// EtherType of EAPOL.
pub const ETH_EAPOL: u16 = 0x888e;

/// Build the data frame to the access point carrying an Ethernet frame
/// (destination, source, EtherType, payload). `qos` — a QoS data frame
/// with TID `tid` (WMM associations). Returns the frame without protection.
#[must_use]
pub fn from_ethernet(eth: &[u8], own: &[u8; 6], bssid: &[u8; 6], qos: bool, tid: u8, seq: u16) -> Option<Vec<u8>> {
    if eth.len() < 14 {
        return None;
    }
    let mut out = Vec::with_capacity(eth.len() + 34);
    out.push(if qos { 0x88 } else { 0x08 });
    out.push(TO_DS);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(bssid);
    // The station sends with its own address; a bridged source (another
    // MAC behind us) would need four addresses, which we do not use.
    out.extend_from_slice(own);
    out.extend_from_slice(&eth[0..6]);
    out.extend_from_slice(&(seq << 4).to_le_bytes());
    if qos {
        out.push(tid & 7);
        out.push(0);
    }
    out.extend_from_slice(&SNAP);
    out.extend_from_slice(&eth[12..]);
    Some(out)
}

/// Ethernet frames from a received data frame (FromDS, already without
/// protection): `frame` is the header, `body` the plaintext after it. One
/// frame, or several for an A-MSDU.
pub fn to_ethernet(frame: &[u8], body: &[u8], out: &mut Vec<Vec<u8>>) {
    let Some(header) = Frame::parse(frame) else { return };
    let (da, sa) = match header.flags() & (TO_DS | FROM_DS) {
        FROM_DS => (header.addr1(), header.addr3()),
        0 => (header.addr1(), header.addr2()),
        _ => return,
    };
    if header.amsdu() {
        let mut rest = body;
        while rest.len() >= 14 {
            let len = usize::from(u16::from_be_bytes([rest[12], rest[13]]));
            let Some(payload) = rest.get(14..14 + len) else { break };
            let mut sub_da = [0u8; 6];
            let mut sub_sa = [0u8; 6];
            sub_da.copy_from_slice(&rest[..6]);
            sub_sa.copy_from_slice(&rest[6..12]);
            if let Some(eth) = llc_to_ethernet(&sub_da, &sub_sa, payload) {
                out.push(eth);
            }
            let step = (14 + len).div_ceil(4) * 4;
            rest = rest.get(step..).unwrap_or(&[]);
        }
        return;
    }
    if let Some(eth) = llc_to_ethernet(&da, &sa, body) {
        out.push(eth);
    }
}

fn llc_to_ethernet(da: &[u8; 6], sa: &[u8; 6], llc: &[u8]) -> Option<Vec<u8>> {
    if llc.len() < 8 || !(llc[..6] == SNAP || llc[..6] == BRIDGE_TUNNEL) {
        return None;
    }
    let mut eth = Vec::with_capacity(llc.len() + 6);
    eth.extend_from_slice(da);
    eth.extend_from_slice(sa);
    eth.extend_from_slice(&llc[6..]);
    Some(eth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ethernet_round_trip() {
        let mut eth = alloc::vec![1, 2, 3, 4, 5, 6, 9, 9, 9, 9, 9, 9, 0x08, 0x00];
        eth.extend_from_slice(b"payload");
        let own = [9u8; 6];
        let bssid = [7u8; 6];
        let frame = from_ethernet(&eth, &own, &bssid, true, 0, 5).unwrap();
        assert_eq!(Frame(&frame).header_len(), 26);
        // As the access point would forward it back: FromDS, DA = A1, SA = A3.
        let mut back = frame.clone();
        back[1] = FROM_DS;
        back[4..10].copy_from_slice(&own);
        back[10..16].copy_from_slice(&bssid);
        back[16..22].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        let mut out = Vec::new();
        to_ethernet(&back[..26], &back[26..], &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(&out[0][..6], &own);
        assert_eq!(&out[0][6..12], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&out[0][12..], &eth[12..]);
    }

    #[test]
    fn amsdu_splits() {
        let mut header = alloc::vec![0x88, FROM_DS, 0, 0];
        header.extend_from_slice(&[9; 6]);
        header.extend_from_slice(&[7; 6]);
        header.extend_from_slice(&[1; 6]);
        header.extend_from_slice(&[0, 0, 0x80, 0]);
        let mut body = Vec::new();
        for n in 0..2u8 {
            body.extend_from_slice(&[9; 6]);
            body.extend_from_slice(&[n; 6]);
            let mut llc = SNAP.to_vec();
            llc.extend_from_slice(&[0x08, 0x06, n, n, n]);
            body.extend_from_slice(&(llc.len() as u16).to_be_bytes());
            body.extend_from_slice(&llc);
            while body.len() % 4 != 0 {
                body.push(0);
            }
        }
        let mut out = Vec::new();
        to_ethernet(&header, &body, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1][6..12], [1; 6]);
        assert_eq!(out[1][12..], [0x08, 0x06, 1, 1, 1]);
    }
}
