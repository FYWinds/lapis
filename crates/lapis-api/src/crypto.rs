//! Encryption of requests and answers with the service's fixed keys.

use std::{io::Read, sync::LazyLock};

use aes::{
    Aes128,
    cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit, array::sizes::U16},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE},
};
use flate2::read::GzDecoder;
use md5::{Digest, Md5};
use serde::de::IgnoredAny;

use crate::params::{Extras, Params, escape};

/// Constants of the service, the same for every user. Stored as base64 so that
/// they cannot be found with a plain text search.
static BODY_KEY: LazyLock<[u8; BLOCK]> = LazyLock::new(|| key("ZTgyY2tlbmg4ZGljaGVuOA=="));
static CACHE_KEY: LazyLock<[u8; BLOCK]> = LazyLock::new(|| key("KSgxM2RhcVBAc3N3MHJkfg=="));
static MASK: LazyLock<Vec<u8>> = LazyLock::new(|| fixed("M2dvOCYkOCozKjNoMGsoMiky"));
/// Text around the path and the parameters in the input of a digest.
static DIGESTED: LazyLock<[Vec<u8>; 3]> =
    LazyLock::new(|| ["bm9ib2R5", "dXNl", "bWQ1Zm9yZW5jcnlwdA=="].map(fixed));
static BETWEEN: LazyLock<String> = LazyLock::new(|| {
    let between = fixed("LTM2Y2Q0NzliNmI1LQ==");
    String::from_utf8(between).expect("the constant is text")
});
const BLOCK: usize = 16;

fn fixed(text: &str) -> Vec<u8> {
    STANDARD.decode(text).expect("the constant is valid base64")
}

fn key(text: &str) -> [u8; BLOCK] {
    fixed(text).try_into().expect("the key is one block long")
}

/// The form body of an unsigned request.
pub fn unsigned_body(path: &str, json: &str) -> String {
    let [before, between, after] = &*DIGESTED;
    let digest = Md5::new()
        .chain_update(before)
        .chain_update(path)
        .chain_update(between)
        .chain_update(json)
        .chain_update(after)
        .finalize();

    let mut plain = String::with_capacity(path.len() + json.len() + 26 + 32 + BLOCK);
    plain.push_str(path);
    plain.push_str(&BETWEEN);
    plain.push_str(json);
    plain.push_str(&BETWEEN);
    push_hex(&mut plain, &digest, b"0123456789abcdef");
    let sealed = encrypt(&BODY_KEY, plain.into_bytes());

    let mut body = String::with_capacity("params=".len() + sealed.len() * 2);
    body.push_str("params=");
    push_hex(&mut body, &sealed, b"0123456789ABCDEF");
    body
}

/// Decrypts and unpacks an answer. The error describes what was wrong but never
/// contains any of the data.
pub fn open_answer(sealed: Vec<u8>) -> Result<String, &'static str> {
    // Servers in front of the service may return unencrypted errors. The JSON
    // is checked because an encrypted answer can start with a brace too.
    if sealed.starts_with(b"{") && serde_json::from_slice::<IgnoredAny>(&sealed).is_ok() {
        return String::from_utf8(sealed).map_err(|_| "not text");
    }
    let plain = decrypt(&BODY_KEY, sealed)?;
    if !plain.starts_with(&[0x1F, 0x8B]) {
        return String::from_utf8(plain).map_err(|_| "not text");
    }
    // The last four bytes are the unpacked size. It is limited because it has
    // not been verified yet.
    let size = plain
        .last_chunk()
        .map_or(0, |size| u32::from_le_bytes(*size) as usize);
    let mut text = String::with_capacity(size.min(plain.len() * 16));
    match GzDecoder::new(plain.as_slice()).read_to_string(&mut text) {
        Ok(_) => Ok(text),
        Err(_) => Err("damaged compression"),
    }
}

/// Encrypts the parameters into the cache key that some endpoints require.
pub fn cache_key(params: &Params, check_token: Option<&str>) -> String {
    let extras = Extras {
        check_token,
        cache_key: None,
    };
    let sorted = params.sorted_query(extras);
    STANDARD.encode(encrypt(&CACHE_KEY, sorted.into_bytes()))
}

/// Returns `?cache_key=…`, to be appended to the URL.
pub fn cache_key_query(key: &str) -> String {
    let mut query = String::from("?cache_key=");
    query.extend(escape(key));
    query
}

/// The name a device registers under without an account.
pub fn visitor_name(device_id: &str) -> String {
    STANDARD.encode(format!("{device_id} {}", masked_digest(device_id)))
}

fn masked_digest(text: &str) -> String {
    let masked: Vec<u8> = text
        .bytes()
        .zip(MASK.iter().cycle())
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    URL_SAFE.encode(Md5::digest(masked))
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("ProcessPrng, the source on Windows, never fails");
    bytes
}

/// Lowercase hex, as the storage services expect file digests.
pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    push_hex(&mut text, bytes, b"0123456789abcdef");
    text
}

fn encrypt(key: &[u8; 16], mut data: Vec<u8>) -> Vec<u8> {
    let padding = BLOCK - data.len() % BLOCK;
    // At most one block, so it fits a byte.
    data.resize(data.len() + padding, padding as u8);
    let (blocks, _) = Array::<u8, U16>::slice_as_chunks_mut(&mut data);
    Aes128::new(key.into()).encrypt_blocks(blocks);
    data
}

fn decrypt(key: &[u8; 16], mut data: Vec<u8>) -> Result<Vec<u8>, &'static str> {
    let (blocks, rest) = Array::<u8, U16>::slice_as_chunks_mut(&mut data);
    if blocks.is_empty() || !rest.is_empty() {
        return Err("not a whole number of blocks");
    }
    Aes128::new(key.into()).decrypt_blocks(blocks);

    let padding = usize::from(data[data.len() - 1]);
    if !(1..=BLOCK).contains(&padding) {
        return Err("not encrypted as expected");
    }
    let (text, tail) = data.split_at(data.len() - padding);
    if tail.iter().any(|&byte| usize::from(byte) != padding) {
        return Err("not encrypted as expected");
    }
    let length = text.len();
    data.truncate(length);
    Ok(data)
}

fn push_hex(out: &mut String, bytes: &[u8], digits: &[u8; 16]) {
    for byte in bytes {
        out.push(char::from(digits[usize::from(byte >> 4)]));
        out.push(char::from(digits[usize::from(byte & 0xF)]));
    }
}

/// The server side of the encryption, for the mock server.
#[cfg(test)]
pub mod server {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    /// Returns the path and the parameters contained in a request body.
    pub fn open_body(body: &str) -> (String, serde_json::Value) {
        let digits = body.strip_prefix("params=").expect("an unsigned body");
        let sealed = (0..digits.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).expect("hex"))
            .collect();
        let plain = String::from_utf8(decrypt(&BODY_KEY, sealed).expect("padding")).expect("text");
        let parts: Vec<&str> = plain.split(&*BETWEEN).collect();
        (
            parts[0].to_owned(),
            serde_json::from_str(parts[1]).expect("JSON"),
        )
    }

    pub fn seal_answer(text: &str, compress: bool) -> Vec<u8> {
        if !compress {
            return encrypt(&BODY_KEY, text.as_bytes().to_vec());
        }
        let mut packer = GzEncoder::new(Vec::new(), Compression::fast());
        packer.write_all(text.as_bytes()).expect("memory");
        encrypt(&BODY_KEY, packer.finish().expect("memory"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsigned_body_matches_the_reference() {
        assert_eq!(
            unsigned_body(
                "/api/test/vector",
                r#"{"a":1,"e_r":true,"header":"{\"h\":\"v\"}"}"#
            ),
            "params=CEAC45D40CD30F394D686FAA45DDC201C901A350CC91B2C34DCFBFD4739BC5AB4FA68459A9B9DAFD5CB82DA9278FF84AAC62F32F2D63AFB14E89B2A23B06E200DDD52DC883698BBE5ACC0E04479A8E2566D1CDBFAF0DBD490CD8EFC958F29A12096BAA1E3992C6DF30C022D71EED869BC78F4C72087951C6319999BAAB5CE253"
        );
    }

    #[test]
    fn answers_open_in_every_form() {
        // Text that ends on a block boundary still gets a block of padding.
        let text = "0123456789abcdef";
        for compress in [false, true] {
            let sealed = server::seal_answer(text, compress);
            assert_eq!(open_answer(sealed).as_deref(), Ok(text));
        }
        let plain = r#"{"code":-460}"#;
        assert_eq!(open_answer(plain.into()).as_deref(), Ok(plain));
    }

    #[test]
    fn damaged_answers_are_refused() {
        assert!(open_answer(Vec::new()).is_err());
        assert!(open_answer(b"{\"code\":200".to_vec()).is_err());
        assert!(open_answer(vec![0; 16]).is_err());
        let mut cut = server::seal_answer(&"x".repeat(1000), true);
        cut.truncate(cut.len() - 16);
        assert!(open_answer(cut).is_err());
    }

    #[test]
    fn cache_keys_match_the_reference() {
        // Already sorted by name.
        let params = Params::default().with("id", "3000003").with("top", 50);
        assert_eq!(
            cache_key(&params, None),
            "dilULnYDyMbUPwkw11jkOv3dOaPUFyd+B3Q17svSssY="
        );
    }

    #[test]
    fn visitor_names_match_the_reference() {
        // This value differs between the two base64 alphabets.
        assert_eq!(
            visitor_name("0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0014"),
            "MDEyMzQ1Njc4OUFCQ0RFRjAxMjM0NTY3ODlBQkNERUYwMTIzNDU2Nzg5QUJDREVGMDAxNCBzSGtTRE4tdy1qYlZxbVFfTFJna2h3PT0="
        );
    }
}
