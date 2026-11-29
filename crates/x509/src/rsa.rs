//! Проверка подписей RSA: PKCS#1 v1.5 и PSS.
//!
//! # Зачем оба
//!
//! Потому что TLS 1.3 развёл их по разным местам, и это ловушка, на которой
//! легко потерять день. **Сертификаты** в сегодняшнем интернете подписаны
//! почти исключительно `sha256WithRSAEncryption` — это PKCS#1 v1.5. А
//! `CertificateVerify` в TLS 1.3 подписывать v1.5 **запрещено** (RFC 8446,
//! §4.4.3): там разрешены только `rsa_pss_rsae_*`. Реализовав одно из двух,
//! получаешь клиента, который либо не разбирает ни одной цепочки, либо
//! разбирает их все и падает на последнем сообщении рукопожатия — и выглядит
//! это как «сервер прислал чужой сертификат».
//!
//! # Что здесь не делается
//!
//! Не делается **подпись**: у нас нет закрытых ключей RSA и не будет. Значит
//! нет и нужды в постоянном времени исполнения (см. `bigint`), и нет случайных
//! чисел: соль при проверке не выбирается, а вычитается из заполнения.
//!
//! # Соль в PSS
//!
//! Её длина принимается равной длине хеша. Так требует TLS 1.3 для
//! `CertificateVerify` и так делает всё, что выписывает сертификаты с PSS.
//! Сказать вслух: подпись с солью другой длины будет отвергнута — не потому,
//! что она неверна, а потому что мы не берёмся угадывать длину из заполнения.

use crate::bigint::Modulus;
use crate::hash::{Hash, MAX_LEN};

/// Наибольшая длина подписи, с которой работает этот модуль.
///
/// Совпадает с пределом [`crate::bigint::MAX_BITS`]: подпись RSA ровно такой же
/// длины, как модуль.
pub const MAX_SIGNATURE: usize = crate::bigint::MAX_BITS / 8;

/// Открытый ключ RSA — срезами поверх сертификата.
#[derive(Debug, Clone, Copy)]
pub struct PublicKey<'a> {
    /// Модуль, старшим байтом вперёд, без знакового нуля.
    pub modulus: &'a [u8],
    /// Открытая экспонента, старшим байтом вперёд.
    pub exponent: &'a [u8],
}

/// Заголовок `DigestInfo` — то, что в PKCS#1 v1.5 стоит перед самим хешем.
///
/// Это DER-запись `SEQUENCE { AlgorithmIdentifier, OCTET STRING }` с уже
/// подставленной длиной. Собирать её на месте было бы можно, но она константа, а
/// константа, выписанная байтами, сверяется с RFC 8017 глазами за минуту.
const fn digest_info(hash: Hash) -> &'static [u8] {
    match hash {
        Hash::Sha256 => &[
            0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x01, 0x05, 0x00, 0x04, 0x20,
        ],
        Hash::Sha384 => &[
            0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x02, 0x05, 0x00, 0x04, 0x30,
        ],
        Hash::Sha512 => &[
            0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x03, 0x05, 0x00, 0x04, 0x40,
        ],
    }
}

/// Проверить подпись `RSASSA-PKCS1-v1_5`.
///
/// `message` — части подписанного сообщения подряд (для сертификата это одна
/// часть: байты `TBSCertificate` как есть).
#[must_use]
pub fn verify_pkcs1(key: PublicKey<'_>, hash: Hash, message: &[&[u8]], signature: &[u8]) -> bool {
    let Some(modulus) = Modulus::new(key.modulus) else {
        return false;
    };
    let k = modulus.bytes();
    // Подпись обязана быть ровно длины модуля. Короче — её дополнили бы нулями
    // и она «сошлась» бы для другого числа; длиннее — это не подпись этим
    // ключом.
    if signature.len() != k || k > MAX_SIGNATURE {
        return false;
    }
    let mut em = [0u8; MAX_SIGNATURE];
    let em = &mut em[..k];
    if !modulus.modexp(signature, key.exponent, em) {
        return false;
    }

    let prefix = digest_info(hash);
    let hash_len = hash.len();
    // 0x00 0x01 | PS (не меньше восьми байт 0xFF) | 0x00 | DigestInfo | хеш
    let Some(padding_len) = k.checked_sub(3 + prefix.len() + hash_len) else {
        return false;
    };
    if padding_len < 8 {
        return false;
    }

    let mut digest = [0u8; MAX_LEN];
    let digest = hash.compute(message, &mut digest);

    let mut expected = [0u8; MAX_SIGNATURE];
    expected[0] = 0x00;
    expected[1] = 0x01;
    for byte in &mut expected[2..2 + padding_len] {
        *byte = 0xFF;
    }
    expected[2 + padding_len] = 0x00;
    let at = 3 + padding_len;
    expected[at..at + prefix.len()].copy_from_slice(prefix);
    expected[at + prefix.len()..k].copy_from_slice(digest);

    equal(em, &expected[..k])
}

/// Проверить подпись `RSASSA-PSS` (MGF1 с тем же хешем, соль длиной с хеш).
#[must_use]
pub fn verify_pss(key: PublicKey<'_>, hash: Hash, message: &[&[u8]], signature: &[u8]) -> bool {
    let Some(modulus) = Modulus::new(key.modulus) else {
        return false;
    };
    let k = modulus.bytes();
    if signature.len() != k || k > MAX_SIGNATURE {
        return false;
    }
    let mut raw = [0u8; MAX_SIGNATURE];
    if !modulus.modexp(signature, key.exponent, &mut raw[..k]) {
        return false;
    }

    // `emBits = modBits - 1`, и когда модуль занимает ровно целое число байт,
    // заполнение оказывается **на байт короче** результата возведения в
    // степень. Забытый здесь ведущий ноль — самая частая ошибка в PSS: всё
    // сходится на одних ключах и не сходится на других, в зависимости от
    // старшего бита модуля.
    let em_bits = modulus.bits() - 1;
    let em_len = em_bits.div_ceil(8);
    let em: &[u8] = match k - em_len {
        0 => &raw[..k],
        1 => {
            if raw[0] != 0 {
                return false;
            }
            &raw[1..k]
        }
        _ => return false,
    };

    let hash_len = hash.len();
    let salt_len = hash_len;
    if em_len < hash_len + salt_len + 2 {
        return false;
    }
    if em[em_len - 1] != 0xBC {
        return false;
    }

    let db_len = em_len - hash_len - 1;
    let (masked_db, h) = em.split_at(db_len);
    let h = &h[..hash_len];

    // The bits above `emBits` (RFC 8017 §9.1.2, step 6): zero in maskedDB,
    // checked BEFORE the mask comes off - EM < 2^emBits. After the mask they
    // are whatever MGF1 put there, and step 9 just clears them. (Until 30.11
    // they were checked after unmasking: every signature whose mask began
    // with a one was refused - half of the RSA-PSS handshakes, Let's Encrypt
    // RSA on game.blueboxproduction.ru.)
    let spare = 8 * em_len - em_bits;
    if spare > 0 && masked_db[0] >> (8 - spare) != 0 {
        return false;
    }
    let mut db = [0u8; MAX_SIGNATURE];
    let db = &mut db[..db_len];
    mgf1(hash, h, db);
    for (byte, masked) in db.iter_mut().zip(masked_db) {
        *byte ^= masked;
    }
    if spare > 0 {
        db[0] &= 0xFF >> spare;
    }

    let separator = db_len - salt_len - 1;
    if db[..separator].iter().any(|byte| *byte != 0) || db[separator] != 0x01 {
        return false;
    }
    let salt = &db[separator + 1..];

    let mut digest = [0u8; MAX_LEN];
    let digest = hash.compute(message, &mut digest);
    let mut expected = [0u8; MAX_LEN];
    // `M' = (0x00) * 8 || mHash || salt` — восемь нулей впереди не украшение:
    // они отделяют это сообщение от любого, которое кто-то мог подписать тем же
    // ключом без PSS.
    let expected = hash.compute(&[&[0u8; 8], digest, salt], &mut expected);
    equal(h, expected)
}

/// MGF1: поток нужной длины из хеша и счётчика.
fn mgf1(hash: Hash, seed: &[u8], out: &mut [u8]) {
    let mut counter: u32 = 0;
    let mut at = 0usize;
    while at < out.len() {
        let mut block = [0u8; MAX_LEN];
        let block = hash.compute(&[seed, &counter.to_be_bytes()], &mut block);
        let take = block.len().min(out.len() - at);
        out[at..at + take].copy_from_slice(&block[..take]);
        at += take;
        counter += 1;
    }
}

/// Сравнение без раннего выхода.
///
/// Секрета здесь нет, и утечка по времени никому ничего не сообщает. Написано
/// так по другой причине: подпись — единственное место, где «почти совпало» не
/// должно превращаться в решение, и цикл без `break` не даёт написать это
/// случайно.
fn equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::{PublicKey, verify_pkcs1, verify_pss};
    use crate::hash::Hash;

    /// Произвольное нечётное число длиной в 2048 бит.
    ///
    /// Это **не** ключ и не вектор: проверки ниже спрашивают, отвергается ли
    /// заведомо негодная подпись, и настоящий модуль для этого не нужен. Всё,
    /// что требует настоящего ключа, проверяется в `tests/chains.rs` — на
    /// сертификатах, выписанных чужими руками.
    const N: &str ="c47abacc2a84d56f3614d92fd62ed36ddde459664b9301dcd1d61781cfcc026b\
                     cb2399bee7e75681a80b7bf500e2d08ceae1c42ec0b707927f2b2fe92ae85208\
                     71c1c74f1b8f8dbdb5d40d3b1dcadf3f1c4f5e2b3c1a9d1b1f5e0e9b0d7f2a63\
                     8f0f27a7e51e0d8cbdfbdc9f4b2d9d1c0e1c0a8d1e9c0a1e2b3c4d5e6f70819a";

    /// Проверка «подпись не той длины отвергается» не требует настоящего ключа
    /// и ловит целый класс ошибок: дополнение нулями до длины модуля.
    #[test]
    fn a_signature_of_the_wrong_length_is_refused() {
        let modulus = hex::decode(N).expect("вектор записан шестнадцатеричным");
        let key = PublicKey { modulus: &modulus, exponent: &[0x01, 0x00, 0x01] };
        assert!(!verify_pkcs1(key, Hash::Sha256, &[b"message"], &[0u8; 128]));
        assert!(!verify_pss(key, Hash::Sha256, &[b"message"], &[0u8; 128]));
    }

    /// Подпись из одних нулей — это `0^e = 0`, и заполнение по нулям не сходится.
    #[test]
    fn an_all_zero_signature_is_refused() {
        let modulus = hex::decode(N).expect("вектор записан шестнадцатеричным");
        let key = PublicKey { modulus: &modulus, exponent: &[0x01, 0x00, 0x01] };
        assert!(!verify_pkcs1(key, Hash::Sha256, &[b"message"], &[0u8; 256]));
    }

    /// A real RSASSA-PSS signature (30.11): OpenSSL, a fresh 2048-bit key,
    /// SHA-256, MGF1-SHA-256, salt as long as the hash - what a TLS 1.3 server
    /// with an RSA certificate sends in CertificateVerify (Let's Encrypt RSA,
    /// game.blueboxproduction.ru). Before this no PSS signature from another
    /// implementation was ever checked here.
    #[test]
    fn a_pss_signature_from_openssl_is_accepted() {
        const MODULUS: &str = "D2B0927D5DF47DC86BF80B0661D9985459ECF1FD5707F94A10849FC85265ECDF07A5FD1453BACBE59453976DF350453F0765C32E62F325F371108191CE2A7FE0EE503877585B5C10CA6013B607A1AF8A76F80A31C9BAAC4F90573EE2894DE8FC4131FD2FDD185EA4522E54DB8F97BF19F55F090C5A5E5C0C78274048737651002FDF1966A1B6B2BCB52FACF5A7EA33F2C6B2581E6860270DF29DC83FC485725D0AD7E39B8F16E50F6E1CEC1950BD89B42401A96E8CBEF6F2B0A6FE2F5560E0A9E80B161F29104450F1B300275398FB0915FA00E65AB012002CA54390B2CFFCCBC9A9743481D153237CC5D21BEFDE62F63808C6D17B270BD587CA480DF4E5E71D";
        const SIGNATURE: &str = "64cef3942bf6edb6701eb38ef7411bac9d22f796974257729111c172dc0f1096efefd0b99fb51c47c219746b3a230185559c6d0d60520f4172bcebbba1c670b8bf623695be18e80f7f963d0064ff6453580b63e1fa9223c5dccd44d1d6b9621271d578115eb6af2334d35a6a5ce08d0c5cbaff34f561be9ee8a4510f6ee0785199ebe26af53459c5e87bec9e4d1f3f86a42c02cc1531c78622e0bf78057887f92f16e3a4c2b181acd78261ba0fb61fe417111a4e5c2f8b2220c6cf3f3586af8dbd21734a7098daa283edc45eb9e56cf2775016ecd3b38c7b451c60cd61771762d6762c04f649bef0665ff81be4c9c02f7a8092d79344f3220a868919788a9df3";
        let modulus = hex::decode(MODULUS).expect("hex");
        let signature = hex::decode(SIGNATURE).expect("hex");
        let key = PublicKey { modulus: &modulus, exponent: &[0x01, 0x00, 0x01] };
        assert!(verify_pss(key, Hash::Sha256, &[b"FossAi PSS vector"], &signature));
        // The message in two parts, as TLS passes it.
        assert!(verify_pss(key, Hash::Sha256, &[b"FossAi ", b"PSS vector"], &signature));
        assert!(!verify_pss(key, Hash::Sha256, &[b"FossAi PSS vectoR"], &signature));
    }

    /// Two OpenSSL PSS signatures of one message by one key (random salts).
    /// The first was refused before 30.11: its MGF1 mask starts with a one,
    /// and the spare bit was checked after unmasking (9 of 20 such signatures
    /// were refused, half of the TLS handshakes with an RSA certificate).
    #[test]
    fn pss_signatures_whose_mask_starts_with_a_one_are_accepted() {
        const MODULUS: &str = "D2085DB6FCDA0D0AC3E20CC9C85BA2FE24188579C0438845FB7FBB3736A0FAB2DB07A2E85054E3E6D6B24D69B02AEBB46151F2892B5874B87CCFC5D014B2A5475887678738D2797A22F91BD5EE8A54E1D5F3208B83C71F5A5E99A43DE2D13E6BA64169525AEFFEDA268F0E901773EA52DBB6F942971FAE593A445F11C466AAEE11200FCF9F376A9B23CC31E1638209BC85B0AB7B1C4E807EFDA8F01365EBD5B24D71D4DAD4519C87535889C3792D494549A671BE78E9ECC4D22436BD009FA0C265B69EC0B6F4DF108D738B811C95B015EBEFEC7F4D9BCE32F8677034FC47C5DD40FCF64E064BC8F0D08DE525FE140C7D1C8E4EC19934528CF42265D417FF3237";
        const SIGNATURES: [&str; 2] = [
            "41cb83dc0f6543f414f77aa36b2a5a2bcbfba3b10d4d044d22a03c72e938b6f9d2e1535c317450ff8c19057b02304d75054564d69949581387202acbddc71c294190c0ba2c35e643127816f24893688b4c05acded80fcb5943c9fc3331a1e2cc3b943d9c2d11fb79061a6b0673ab4648c13e6ba8e4a39e62bbe5e069913bf76c8851469dc769e15e90d3a22ef6bf7a50832e92ff364fe99a04d4d392b2891e7fac440def6058d793b1e4664d8e1e2570021dd2f2876eebc8383dcdaa9e436a487a9434ca07d257d4ae3d13dc6c9525acb54253b7d5788975a8efb0740d2200d14a3a77325c5a323a3311abd1e4b7673a2990044cd52c3e69cff2f087c48599d3",
            "7f3e9bfbb65f5330586f0f0173997f54cb3fab3242505ad1c4cd97ebe554200e914f80678713d7d8a98ea05754bb4e8ed0683ecf5b2ff94fc3d7cabd0f56bc74b688328c0d212537a1fb5f161e2f8376644bc7dccc8f1e2282e23c918995a1c3dfe653eb963210c4b45ca2f67c18e7f1cbf1189057838634bf49c3da626b96d07369a8dfac502acaf87d89361dabff9144bb92fdd1a19515dd714b406d5ed3d861aa0f3d68e0b7e77d4d91ab933b96cd82495f7c40b7437125720ab36d99c4a593d610cdd3069ee4bfc9051650de6ca765da453f83a148d86eddd8381c5887ae832fd365e0bab1767b78919d52dc6bbab51fdf42906b67e153f6558d3a6f7650",
        ];
        let modulus = hex::decode(MODULUS).expect("hex");
        let key = PublicKey { modulus: &modulus, exponent: &[0x01, 0x00, 0x01] };
        for signature in SIGNATURES {
            let signature = hex::decode(signature).expect("hex");
            assert!(verify_pss(key, Hash::Sha256, &[b"FossAi PSS vector"], &signature));
        }
    }

    /// Настоящие подписи проверяются в `tests/chains.rs` — там, где лежат
    /// настоящие сертификаты. Здесь остаётся то, что проверяется без файлов.
    #[test]
    fn an_even_modulus_is_refused() {
        let key = PublicKey { modulus: &[0x01, 0x00], exponent: &[0x01, 0x00, 0x01] };
        assert!(!verify_pkcs1(key, Hash::Sha256, &[b"message"], &[0u8; 2]));
    }
}
