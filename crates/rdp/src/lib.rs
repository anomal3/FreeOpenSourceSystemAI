// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! The server side of the Remote Desktop Protocol, our own: what `/bin/rdpd`
//! needs to let `mstsc` (and FreeRDP, Remmina, the Microsoft apps) onto the
//! FossAi desktop.
//!
//! # Layers
//!
//! ```text
//!   TCP (rdpd)
//!    └ X.224 Connection Request/Confirm, protocol negotiation  [server]
//!    └ TLS 1.3 (Enhanced RDP Security)                          [tls13, cert]
//!       └ CredSSP + NTLMv2 (Network Level Authentication)       [credssp, ntlm]
//!       └ MCS Connect (BER) + GCC conference (PER), channels    [pdu, server]
//!       └ Client Info, licensing ("valid client"), capabilities  [server]
//!       └ fast-path output: bitmaps, pointer                    [bitmap, server]
//!       └ fast-path and slow-path input                          [server]
//!       └ drdynvc: Display Control (session size follows mstsc)  [dynvc]
//!       └ drdynvc: graphics pipeline, RemoteFX / planar frames   [gfx, rfx]
//! ```
//!
//! No I/O and no system calls: the service feeds bytes in and takes bytes
//! out, the screen comes in as pixels, input goes out as [`server::Event`]s.
//! That is what lets the whole server run in `cargo test` against a client
//! built from the same specifications, and on the host against FreeRDP.
//!
//! # Why not IronRDP
//!
//! Its acceptor and server stand on `sspi` and `tokio` (std, threads), and
//! our programs are `no_std` with one thread. The protocol is old and fully
//! specified (MS-RDPBCGR, MS-CSSP, MS-NLMP, MS-RDPEGDI); the parts a server
//! needs fit in this crate.

#![no_std]

#[macro_use]
extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod bitmap;
pub mod cert;
pub mod cliprdr;
pub mod credssp;
pub mod crypto;
pub mod der;
pub mod dynvc;
pub mod gfx;
pub mod ntlm;
pub mod pdu;
pub mod rdpsnd;
pub mod rfx;
pub mod server;
pub mod tls13;

#[cfg(test)]
mod tests;
