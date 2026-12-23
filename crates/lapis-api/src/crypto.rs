//! The fixed-key transformations of requests and answers.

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

/// What the service has fixed, the same for everybody. In base64, so that nobody
/// comes upon it by searching for it.
static BODY_KEY: LazyLock<[u8; BLOCK]> = LazyLock::new(|| key("ZTgyY2tlbmg4ZGljaGVuOA=="));
static CACHE_KEY: LazyLock<[u8; BLOCK]> = LazyLock::new(|| key("KSgxM2RhcVBAc3N3MHJkfg=="));
static MASK: LazyLock<Vec<u8>> = LazyLock::new(|| fixed("M2dvOCYkOCozKjNoMGsoMiky"));
/// Goes around the path and the parameters in what a digest is made of.
static DIGESTED: LazyLock<[Vec<u8>; 3]> =
    LazyLock::new(|| ["bm9ib2R5", "dXNl", "bWQ1Zm9yZW5jcnlwdA=="].map(fixed));
static BETWEEN: LazyLock<String> = LazyLock::new(|| {
    let between = fixed("LTM2Y2Q0NzliNmI1LQ==");
    String::from_utf8(between).expect("it is text")
});
const BLOCK: usize = 16;

fn fixed(text: &str) -> Vec<u8> {
    STANDARD.decode(text).expect("it is written above")
}

fn key(text: &str) -> [u8; BLOCK] {
    fixed(text).try_into().expect("a block")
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

/// The text of an answer. The error says what was wrong with the bytes, never
/// what was in them.
pub fn open_answer(sealed: Vec<u8>) -> Result<String, &'static str> {
    // Refusals from in front of the service need not be encrypted. Told by
    // looking for JSON, because an encrypted answer can start with a brace too.
    if sealed.starts_with(b"{") && serde_json::from_slice::<IgnoredAny>(&sealed).is_ok() {
        return String::from_utf8(sealed).map_err(|_| "not text");
    }
    let plain = decrypt(&BODY_KEY, sealed)?;
    if !plain.starts_with(&[0x1F, 0x8B]) {
        return String::from_utf8(plain).map_err(|_| "not text");
    }
    // The last four bytes are the unpacked size; bounded because nothing has
    // checked them yet.
    let size = plain
        .last_chunk()
        .map_or(0, |size| u32::from_le_bytes(*size) as usize);
    let mut text = String::with_capacity(size.min(plain.len() * 16));
    match GzDecoder::new(plain.as_slice()).read_to_string(&mut text) {
        Ok(_) => Ok(text),
        Err(_) => Err("damaged compression"),
    }
}

/// Some endpoints want their own parameters again in this form.
pub fn cache_key(params: &Params, check_token: Option<&str>) -> String {
    let extras = Extras {
        check_token,
        cache_key: None,
    };
    let sorted = params.sorted_query(extras);
    STANDARD.encode(encrypt(&CACHE_KEY, sorted.into_bytes()))
}

/// `?cache_key=…`, to go behind the address.
pub fn cache_key_query(key: &str) -> String {
    let mut query = String::from("?cache_key=");
    query.extend(escape(key));
    query
}

/// The name a device registers under when nobody is signed in.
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

/// The way storages want a digest of a file.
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

/// The other side of the wire, for the pretend server.
#[cfg(test)]
pub mod server {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    /// The path and the parameters a body was made from.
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
    fn answers_open_with_and_without_compression() {
        // Whole blocks of text still carry a block of padding.
        for text in ["{\"code\":200}", "0123456789abcdef", ""] {
            for compress in [false, true] {
                assert_eq!(
                    open_answer(server::seal_answer(text, compress)).as_deref(),
                    Ok(text)
                );
            }
        }
    }

    #[test]
    fn plain_answers_are_taken_as_they_are() {
        let text = r#"{"code":-460}"#;
        assert_eq!(open_answer(text.into()).as_deref(), Ok(text));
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
        let params = Params::default();
        assert_eq!(cache_key(&params, None), "5gZ8T+o0DL20we5MbriC5g==");

        let params = Params::default().with("id", "3000003").with("top", 50);
        assert_eq!(
            cache_key(&params, None),
            "dilULnYDyMbUPwkw11jkOv3dOaPUFyd+B3Q17svSssY="
        );

        let params = Params::default().with("id", 3).with("n", 0).with("s", 0);
        assert_eq!(
            cache_key(&params, None),
            "3vnZOAu9FZ6CUsiJqD32yVCKEOo6BuF0tdWYKYoA+lY="
        );
    }

    #[test]
    fn masked_digests_match_the_reference() {
        for (text, digest) in [
            ("100000000000001", "GTbtCrMnvRX1BCwtMTYxHA=="),
            ("100000000000000001", "cckkpbqOK-buKWFCmHPlpg=="),
            ("100000000000000005", "b4S0_8J0AmD7Mue8d2PBPA=="),
            ("<DEVICE_ID>", "cRFPgmFf6784R0Dvgj38Ow=="),
        ] {
            assert_eq!(masked_digest(text), digest);
        }
    }

    #[test]
    fn visitor_names_match_the_reference() {
        assert_eq!(
            visitor_name("<DEVICE_ID>"),
            "PERFVklDRV9JRD4gY1JGUGdtRmY2Nzg0UjBEdmdqMzhPdz09"
        );
        // This one tells the two base64 alphabets apart.
        assert_eq!(
            visitor_name("0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0014"),
            "MDEyMzQ1Njc4OUFCQ0RFRjAxMjM0NTY3ODlBQkNERUYwMTIzNDU2Nzg5QUJDREVGMDAxNCBzSGtTRE4tdy1qYlZxbVFfTFJna2h3PT0="
        );
    }
}
