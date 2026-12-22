//! Образцы второй волны доходят вглубь разбора, а не отваливаются на первом
//! поле. Без этой проверки фаззер молча гонял бы отказы: цель, у которой образец
//! не разбирается, проверяет только первую строку разборщика.

use freeos_fuzz::more;

#[test]
fn fzc_seed_opens_and_reads() {
    for seed in more::fzc_containers() {
        let mut src: &[u8] = &seed;
        let mut reader = fzc::Reader::open(&mut src, 2).expect("образец .fzc открывается");
        let mut buf = [0u8; 100];
        assert_eq!(reader.read_at(&mut src, 0, &mut buf).expect("чтение"), 100);
    }
}

#[test]
fn iso_seed_lists_and_finds() {
    let image = &more::iso_volumes()[0];
    let mut reader = disk::iso9660::Reader::open(freeos_fuzz::view::View::new(image)).expect("том ISO");
    assert!(reader.lookup("FREEOS/BIN/VDSO").is_ok());
    assert!(disk::iso9660::read_file(image, "EFI/BOOT/BOOTX64.EFI").is_some());
}

#[test]
fn edid_seeds_have_extensions() {
    let blocks = more::edid_blocks();
    let base = edid::parse(&blocks[0]).expect("базовый блок");
    let cea = edid::parse(&blocks[1]).expect("CEA");
    let did = edid::parse(&blocks[2]).expect("DisplayID");
    assert!(cea.modes.len() > base.modes.len(), "CEA ничего не добавил");
    assert!(did.modes.iter().any(|m| m.source == edid::Source::DisplayId), "DisplayID ничего не добавил");
}

#[test]
fn ssh_seeds_are_understood() {
    let seeds = more::ssh_inputs();
    // Пакет транспорта.
    let mut transport = ssh::Transport::new([1; 32], [2; 32]);
    let mut packet = seeds[0][1..].to_vec();
    let (len, _) = transport.open_packet(&mut packet).expect("пакет открывается");
    assert!(len > 20);
    // KEXINIT, обмен, вход, SFTP.
    let mut transport = ssh::Transport::new([1; 32], [2; 32]);
    let mut out = [0u8; 1024];
    transport.write_kexinit([0; 16], &mut out).unwrap();
    transport.read_kexinit(&seeds[1][1..]).expect("KEXINIT");
    let _ = transport.set_peer_version(b"SSH-2.0-x");
    assert!(transport.reply_to_kex(&seeds[2][1..], &mut out).is_ok(), "KEX_ECDH_INIT");
    let request = ssh::auth::parse_request(&seeds[4][1..]).expect("запрос входа");
    assert!(ssh::auth::key_from_blob(request.key_blob).is_some());
    let file = std::str::from_utf8(&seeds[6][1..]).unwrap();
    assert!(file.contains("ssh-ed25519"));
    assert!(ssh::auth::authorized(&seeds[6][1..], &[0x42; 32]), "ключ из образца найден в authorized_keys");
}

#[test]
fn smb_script_goes_to_the_end() {
    let seeds = more::smb_inputs();
    let script = seeds.last().unwrap();
    assert_eq!(more::smb_session(&script[1..]), 6);
    assert!(smb::smb2::Header::parse(&seeds[0][1..]).is_some());
    assert!(smb::ntlm::Challenge::parse(&seeds[1][1..]).unwrap().computer_name().is_some());
    assert!(smb::spnego::parse(&seeds[2][1..]).unwrap().token.is_some());
    let mut out = Vec::new();
    smb::client::parse_directory(&seeds[5][1..], &mut out).unwrap();
    assert_eq!(out.len(), 2);
    assert!(smb::names::nb_parse_query(&seeds[6][1..]).is_some());
}

#[test]
fn rdp_seeds_parse() {
    let seeds = more::rdp_inputs();
    let by_role = |role: u8| -> Vec<&[u8]> { seeds.iter().filter(|s| s[0] == role).map(|s| &s[1..]).collect() };
    let request = rdp::pdu::parse_connection_request(by_role(0)[0]).expect("X.224");
    assert_eq!(request.protocols, Some(11));
    let client = rdp::pdu::parse_connect_initial(by_role(1)[0]).expect("Connect-Initial");
    assert_eq!((client.width, client.channels.len(), client.monitors.len()), (1920, 2, 1));
    assert!(matches!(rdp::pdu::parse_mcs(rdp::pdu::x224_payload(by_role(2)[0]).unwrap()), Some(rdp::pdu::Mcs::SendData { .. })));
    let info = rdp::pdu::parse_client_info(by_role(3)[0]).expect("Client Info");
    assert_eq!(info.user, "user");
    let (_, body) = rdp::pdu::parse_share_control(by_role(4)[0]).expect("Share Control");
    let caps = rdp::pdu::parse_confirm_active(body).expect("Confirm Active");
    assert_eq!(caps.width, 1920);
    assert!(!rdp::pdu::parse_fastpath_input(by_role(5)[0]).is_empty());
    assert_eq!(rdp::pdu::parse_slowpath_input(by_role(5)[1]).len(), 2);
    let mut credssp = rdp::credssp::CredSsp::new(vec![0x66; 40], [1; 8], 1, "pc");
    assert!(matches!(credssp.feed(by_role(6)[0], |_, _| None), rdp::credssp::Outcome::Reply(_)));
    assert!(rdp::ntlm::NtlmServer::claimed(by_role(6)[3]).unwrap().user == "user");
    let mut clipboard = rdp::cliprdr::Clipboard::default();
    assert!(matches!(clipboard.on_message(by_role(7)[1]), rdp::cliprdr::Action::Send(_)));
    let mut sound = rdp::rdpsnd::Sound::default();
    assert!(!sound.on_message(by_role(8)[0], 5).is_empty());
    let hello = by_role(9)[0];
    assert!(hello.len() > 100, "ClientHello пуст");
    let key = rdp::cert::HostKey::from_secret(&[7; 32], "fuzz").unwrap();
    let mut tls = rdp::tls13::TlsServer::new(key, [3; 64]);
    tls.feed(hello).expect("ClientHello принят");
    assert!(!tls.take_outgoing().is_empty(), "сервер ответил");
}

#[test]
fn wpa_and_update_seeds_parse() {
    let frames = more::wpa_frames();
    let frame = wpa::parse(&frames[0]).expect("EAPOL-Key");
    assert!(wpa::find_gtk(frame.data).is_some());
    assert!(wpa::find_gtk(&frames[2]).is_some());
    let texts = more::update_texts();
    let index = String::from_utf8(texts[0].clone()).unwrap();
    assert!(osupdate::index::Index::parse(&index).unwrap().image("x86_64").is_ok());
    let drivers = String::from_utf8(texts[1].clone()).unwrap();
    assert!(osupdate::drivers::Catalogue::parse(&drivers).unwrap().find(0x10ec, 0x8168, "x86_64").is_ok());
    assert_eq!(osupdate::Trusted::parse(&String::from_utf8(texts[2].clone()).unwrap()).len(), 2);
    assert!(osupdate::index::parse_signature(&String::from_utf8(texts[3].clone()).unwrap()).is_some());
}

#[test]
fn sftp_seeds_are_not_bad_messages() {
    for seed in more::ssh_inputs().iter().filter(|s| s[0] == 5) {
        // Состояние сеанса то же, что у цели: INIT, открытый файл и каталог.
        let mut server = ssh::sftp::Server::new(more::StubFs::default(), "/home/u");
        let mut reply = vec![0u8; ssh::sftp::REPLY_BUFFER];
        let init = [ssh::sftp::FXP_INIT, 0, 0, 0, 3];
        server.handle(&init, &mut reply);
        let open = [ssh::sftp::FXP_OPEN, 0, 0, 0, 1, 0, 0, 0, 4, b'/', b'f', b'.', b'x', 0, 0, 0, 0x0b, 0, 0, 0, 0];
        server.handle(&open, &mut reply);
        let opendir = [ssh::sftp::FXP_OPENDIR, 0, 0, 0, 2, 0, 0, 0, 1, b'/'];
        server.handle(&opendir, &mut reply);
        let n = server.handle(&seed[1..], &mut reply);
        assert!(n > 5, "ответа нет");
        if reply[4] == ssh::sftp::FXP_STATUS {
            let code = u32::from_be_bytes([reply[9], reply[10], reply[11], reply[12]]);
            assert_ne!(code, ssh::sftp::FX_BAD_MESSAGE, "образец {:?} не разобран", &seed[1..6]);
        }
    }
}

#[test]
fn ntfs_seed_mounts_and_lists() {
    for seed in freeos_fuzz::ntfs::seeds() {
        assert!(freeos_fuzz::ntfs::root_entries(&seed) >= 10, "образец NTFS не разбирается");
    }
}
