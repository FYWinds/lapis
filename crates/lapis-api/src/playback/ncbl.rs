//! The files in which the service takes in what was played.
//!
//! A header, then one block for each record. All blocks are one stream of
//! zstd, cut where a record ends, and each is encrypted by itself.

use std::io::{self, Write};

use chacha20::{
    ChaCha20,
    cipher::{KeyIvInit, StreamCipher, StreamCipherSeek},
};
use num_bigint::BigUint;

/// Belongs to the release of the service's own client.
const MODULUS: [u8; 32] = [
    0xFD, 0x90, 0xBD, 0x46, 0x6F, 0xF9, 0xBC, 0x8A, 0x3F, 0xEC, 0x2F, 0xBC, 0xF2, 0x63, 0xB9, 0x0D,
    0x5C, 0x56, 0x48, 0x79, 0xFA, 0x5D, 0x7A, 0xAB, 0x89, 0xB3, 0x1C, 0x1D, 0x5C, 0xB4, 0x13, 0x9D,
];
const EXPONENT: u32 = 65537;

/// Keeps a key below the modulus, as a number.
const FIRST_BYTE: u8 = 0xA2;

/// Everything about a file that is made up anew each time.
pub struct Secrets {
    key: [u8; 32],
    nonce: [u8; 12],
    /// Four times the number of the key stream's first block.
    counter: u32,
}

impl Secrets {
    pub fn random() -> io::Result<Self> {
        let mut secrets = Self {
            key: [0; 32],
            nonce: [0; 12],
            counter: 0,
        };
        let mut counter = [0; 4];
        for bytes in [&mut secrets.key[..], &mut secrets.nonce, &mut counter] {
            getrandom::fill(bytes).map_err(io::Error::other)?;
        }
        secrets.counter = u32::from_le_bytes(counter);
        #[cfg(test)]
        {
            secrets.key = server::KEY;
        }
        secrets.key[0] = secrets.key[0].min(FIRST_BYTE);
        Ok(secrets)
    }

    /// Always with the same part of the key stream: that is the format.
    fn encrypt(&self, key: &[u8; 32], bytes: &mut [u8]) {
        let mut cipher = ChaCha20::new(&(*key).into(), &self.nonce.into());
        cipher.seek(u64::from(self.counter >> 2) * 64);
        cipher.apply_keystream(bytes);
    }

    fn wrapped_key(&self) -> [u8; 32] {
        let number = BigUint::from_bytes_be(&self.key)
            .modpow(&EXPONENT.into(), &BigUint::from_bytes_be(&MODULUS))
            .to_bytes_be();
        let mut wrapped = [0; 32];
        wrapped[32 - number.len()..].copy_from_slice(&number);
        wrapped
    }
}

/// `cookies` is the JSON of those the file is sent with, `first` the number of
/// the first block. There has to be one.
pub fn file(
    secrets: &Secrets,
    cookies: &str,
    first: u32,
    blocks: Vec<Vec<u8>>,
) -> io::Result<Vec<u8>> {
    let too_long = |_| io::Error::other("too long for a report");
    let wrapped = secrets.wrapped_key();
    let mut cookies = cookies.as_bytes().to_vec();
    secrets.encrypt(&wrapped, &mut cookies);

    let mut body = Vec::new();
    let mut number = first;
    for mut block in blocks {
        secrets.encrypt(&secrets.key, &mut block);
        body.extend(u16::try_from(block.len()).map_err(too_long)?.to_le_bytes());
        body.extend(number.to_le_bytes());
        body.extend(block);
        number = number.wrapping_add(1);
    }

    let head = u16::try_from(74 + cookies.len()).map_err(too_long)?;
    let mut file = Vec::with_capacity(usize::from(head) + body.len());
    file.extend(b"NCBL");
    file.extend(3_u32.to_le_bytes());
    file.extend(head.to_le_bytes());
    file.extend(secrets.nonce);
    file.extend(secrets.counter.to_le_bytes());
    file.extend(wrapped);
    file.extend(first.to_le_bytes());
    file.extend(number.wrapping_sub(1).to_le_bytes());
    file.extend(u32::try_from(body.len()).map_err(too_long)?.to_le_bytes());
    file.extend(b"CC");
    file.extend((head - 74).to_le_bytes());
    file.extend(cookies);
    file.extend(body);
    Ok(file)
}

/// One block for each record. The stream they make up has no end mark.
pub fn compress<'a>(records: impl IntoIterator<Item = &'a str>) -> io::Result<Vec<Vec<u8>>> {
    let mut encoder =
        zstd::stream::write::Encoder::new(Vec::new(), zstd::DEFAULT_COMPRESSION_LEVEL)?;
    records
        .into_iter()
        .map(|record| {
            encoder.write_all(record.as_bytes())?;
            encoder.flush()?;
            Ok(std::mem::take(encoder.get_mut()))
        })
        .collect()
}

/// What the other side does, for tests.
#[cfg(test)]
pub mod server {
    use std::io::Read;

    use super::*;

    /// Of every file made while testing. Outside of that only the service can
    /// work the key out.
    pub const KEY: [u8; 32] = [0xB5; 32];

    pub struct Opened {
        pub cookies: String,
        pub first: u32,
        pub records: Vec<String>,
    }

    pub fn open(file: &[u8]) -> Opened {
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().expect("four"));
        let half = |at: usize| usize::from(u16::from_le_bytes([file[at], file[at + 1]]));
        assert_eq!((&file[..4], word(4)), (&b"NCBL"[..], 3));
        let mut key = KEY;
        key[0] = FIRST_BYTE;
        let secrets = Secrets {
            key,
            nonce: file[10..22].try_into().expect("a nonce"),
            counter: word(22),
        };
        let wrapped = secrets.wrapped_key();
        assert_eq!(file[26..58], wrapped);
        assert_eq!(&file[70..72], b"CC");
        let (head, length) = (half(8), half(72));
        assert_eq!(head, 74 + length);
        let mut cookies = file[74..head].to_vec();
        secrets.encrypt(&wrapped, &mut cookies);

        let mut stream = Vec::new();
        let mut ends = Vec::new();
        let (mut at, mut number) = (head, word(58));
        assert_eq!(file.len() - head, word(66) as usize);
        while at < file.len() {
            let length = half(at);
            assert_eq!(word(at + 2), number);
            let mut block = file[at + 6..at + 6 + length].to_vec();
            secrets.encrypt(&key, &mut block);
            stream.extend(block);
            ends.push(plain(&stream).len());
            at += 6 + length;
            number += 1;
        }
        assert_eq!(number - 1, word(62));
        let all = plain(&stream);
        let mut start = 0;
        let records = ends.into_iter().map(|end| {
            let record = all[start..end].to_vec();
            start = end;
            String::from_utf8(record).expect("text")
        });
        Opened {
            cookies: String::from_utf8(cookies).expect("text"),
            first: word(58),
            records: records.collect(),
        }
    }

    /// As much as can be had of a stream without an end.
    fn plain(stream: &[u8]) -> Vec<u8> {
        let mut decoder = zstd::stream::read::Decoder::new(stream).expect("a stream");
        let mut plain = Vec::new();
        let mut piece = [0; 1024];
        while let Ok(length @ 1..) = decoder.read(&mut piece) {
            plain.extend(&piece[..length]);
        }
        plain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
            .collect()
    }

    fn secrets() -> Secrets {
        let mut key = [0x22; 32];
        key[..16].fill(0x11);
        key[0] = FIRST_BYTE;
        Secrets {
            key,
            nonce: bytes("a1a2a3a4a5a6a7a8a9aaabac").try_into().expect("12"),
            counter: 0x1234_567B,
        }
    }

    #[test]
    fn files_match_the_reference() {
        let wrapped = "d1e3a9fbee7aea5c2f597b4402182d4b64a2f417cbc4eb3ec59f71a70bca321e";
        assert_eq!(secrets().wrapped_key()[..], bytes(wrapped));

        // The second block of the reference, on its own.
        let block = bytes(
            "44030022840e15b0a5397084986d2cfebe25d960dda0b8c6a3298f0aa86a7a0023fba770ca757cc1126fc04c7bb0ec28f13a9aae8cf0d534b0de416ea41c29010e006f220eb75308d15a21289b4bcc729e70cc81bca5f69590bd0558b161fb5e84730b8b057861e1f8bb82",
        );
        let sealed = bytes(
            "6b006500000086b7b9e4b47b5f0a66334cf84562709f5f378df1053e7ab65797db96b4673de7c04d0145c1a1b2fb9d09f2539bf9e53325117e60b0f42a3ad1be7a1af9b42b799a338f8de91816b90555da81f4d092c4c4d8ce474fbd30d59f4683474a1dae07ecf6936c92c5e27816103a",
        );
        let file = file(&secrets(), r#"{"MUSIC_U":""#, 101, vec![block]).expect("a file");
        let head = "4e43424c030000005600a1a2a3a4a5a6a7a8a9aaabac7b563412";
        assert_eq!(file[..26], bytes(head));
        assert_eq!(file[26..58], bytes(wrapped));
        assert_eq!(file[58..70], bytes("650000006500000071000000"));
        assert_eq!(file[70..86], bytes("43430c00d5b7cfa3bf76ec34ff7ae939"));
        assert_eq!(file[86..], sealed);
    }

    #[test]
    fn records_come_out_one_by_one() {
        let records = ["1\u{1}_plv\u{1}{}", "2\u{1}_pld\u{1}{\"a\":\"é\"}", "3"];
        let blocks = compress(records).expect("blocks");
        assert_eq!(blocks[0][..6], [0x28, 0xB5, 0x2F, 0xFD, 0, 0x58]);
        let secrets = Secrets::random().expect("random numbers");
        let file = file(&secrets, "{}", 7, blocks).expect("a file");
        let opened = server::open(&file);
        assert_eq!(opened.records, records);
        assert_eq!((opened.first, &*opened.cookies), (7, "{}"));
    }
}
