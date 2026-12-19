// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! The client side of the Remote Desktop Protocol: what `/bin/mstsc`
//! («Подключение к удалённому рабочему столу») needs to reach Windows 10/11
//! Pro and Server, xrdp on Linux and our own `rdpd`.
//!
//! # Layers
//!
//! ```text
//!   TCP (mstsc)
//!    └ X.224 Connection Request/Confirm, protocol negotiation  [client, pdu]
//!    └ TLS 1.3 / 1.2 client                                     [tls, certinfo]
//!       └ CredSSP v6 + SPNEGO + NTLMv2 (NLA)                   [credssp, ntlm]
//!       └ MCS Connect (BER) + GCC (PER), channel joins          [pdu, client]
//!       └ Client Info, licensing, capabilities, finalization    [client]
//!       └ fast-path and slow-path output: bitmaps, pointers      [codec, pointer]
//!       └ fast-path input                                       [pdu]
//!       └ static channels: cliprdr, rdpsnd, rdpdr               [cliprdr, rdpsnd, rdpdr]
//! ```
//!
//! No I/O and no system calls, like the server crate (`rdp`): the program
//! feeds the socket's bytes in and writes out what comes back. That is what
//! lets the whole connection run in `cargo test` against our own server
//! (`rdp::server`) and the TLS layer against rustls.
//!
//! # What is not here (yet)
//!
//! GFX/H.264 (deliberately: the server then sends classic bitmap updates),
//! RemoteFX, drawing orders and bitmap caches, Standard RDP Security (RC4
//! without TLS), the licensing exchange of an RDS server, Display Control,
//! redirection of drives and printers. See ROADMAP «RDP-клиент».

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod certinfo;
pub mod clear;
pub mod client;
pub mod cliprdr;
pub mod codec;
pub mod credssp;
pub mod dvc;
pub mod gfx;
pub mod licensing;
pub mod ntlm;
pub mod pdu;
pub mod pointer;
pub mod progressive;
pub mod rdpdr;
pub mod rdpfile;
pub mod rdpsnd;
pub mod rfx;
pub mod tls;
pub mod zgfx;

pub use client::{Client, Closed, Config, Event, GfxHealth, Security};
pub use credssp::Wrap;
pub use pdu::Input;

#[cfg(test)]
mod tests;
