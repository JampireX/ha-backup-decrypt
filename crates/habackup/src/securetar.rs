//! SecureTar: the encryption layer of inner archives in Home Assistant backups.
//!
//! Layouts (all multi-byte integers are big-endian):
//! - v1: 16 bytes salt, then AES-128-CBC ciphertext with PKCS#7 padding. No magic.
//! - v2: 16 bytes file id (`SecureTar`, version 2, 6 zero bytes), 16 bytes metadata
//!   (u64 plaintext size + 8 reserved), 16 bytes salt, then AES-128-CBC ciphertext.
//! - v3: file id (version 3), metadata, 104 bytes cipher init (root salt, validation salt,
//!   validation key, stream key salt, secretstream header), then XChaCha20-Poly1305
//!   secretstream ciphertext in chunks of 1 MiB plaintext + 17 bytes.
//!
//! v1/v2 key: 100 rounds of SHA-256 over the password, first 16 bytes; IV: 100 rounds of
//! SHA-256 over key + salt, first 16 bytes. v3 root key: Argon2id (8 passes, 16 MiB) of the
//! password with the root salt; validation key and per-file key: keyed BLAKE2b-256 of an
//! empty message with the respective salt and the personalisation `SecureTarv3`.

use std::collections::HashMap;
use std::io::{self, Cursor, Read};

use aes::cipher::{BlockModeDecrypt, KeyIvInit};
use blake2::Blake2bMac;
use blake2::digest::Mac;
use blake2::digest::consts::U32;
use dryoc::classic::crypto_pwhash::{PasswordHashAlgorithm, crypto_pwhash};
use dryoc::dryocstream::{DryocStream, Header as StreamHeader, Key as StreamKey, Pull, Tag};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::Error;
use crate::keys;

pub const MAGIC: &[u8; 9] = b"SecureTar";
const FILE_ID_SIZE: usize = 16;
const METADATA_SIZE: usize = 16;
const AES_BLOCK: usize = 16;
const V2_HEADER_SIZE: usize = FILE_ID_SIZE + METADATA_SIZE + AES_BLOCK;
const V3_INIT_SIZE: usize = 16 + 16 + 32 + 16 + 24;
const V3_HEADER_SIZE: usize = FILE_ID_SIZE + METADATA_SIZE + V3_INIT_SIZE;
const V3_CHUNK: usize = 1024 * 1024;
const V3_ABYTES: usize = 17;
const V3_OPSLIMIT: u64 = 8;
const V3_MEMLIMIT: usize = 16 * 1024 * 1024;
const V3_PERSONAL: &[u8] = b"SecureTarv3";
const GZIP_MAGIC: &[u8; 3] = b"\x1f\x8b\x08";
const TAR_MAGIC: &[u8; 5] = b"ustar";
const TAR_MAGIC_OFFSET: usize = 257;
/// How much plaintext is checked to decide whether a v1/v2 key is right.
const PROBE_SIZE: usize = 512;
const READ_CHUNK: usize = 64 * 1024;
/// Smallest possible v1 file: the salt and one cipher block.
const V1_MIN_SIZE: usize = 2 * AES_BLOCK;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

/// Encryption of one member, as found in its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Encryption {
    None,
    V1,
    V2,
    V3,
}

impl Encryption {
    pub fn is_encrypted(self) -> bool {
        self != Encryption::None
    }
}

/// True when `data` starts like a gzip stream or a tar archive.
pub fn looks_like_archive(data: &[u8]) -> bool {
    is_gzip(data) || is_tar(data)
}

pub fn is_gzip(data: &[u8]) -> bool {
    data.starts_with(GZIP_MAGIC)
}

pub fn is_tar(data: &[u8]) -> bool {
    data.len() >= TAR_MAGIC_OFFSET + TAR_MAGIC.len()
        && &data[TAR_MAGIC_OFFSET..TAR_MAGIC_OFFSET + TAR_MAGIC.len()] == TAR_MAGIC
}

pub fn has_magic(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

/// The SecureTar header of an encrypted member.
#[derive(Debug, Clone)]
pub struct Header {
    pub version: u8,
    pub plaintext_size: Option<u64>,
    init: Vec<u8>,
}

impl Header {
    fn salt(&self) -> &[u8] {
        &self.init[..16]
    }

    fn v3_root_salt(&self) -> [u8; 16] {
        self.init[0..16].try_into().unwrap()
    }

    fn v3_validation_salt(&self) -> &[u8] {
        &self.init[16..32]
    }

    fn v3_validation_key(&self) -> &[u8] {
        &self.init[32..64]
    }

    fn v3_stream_salt(&self) -> &[u8] {
        &self.init[64..80]
    }

    fn v3_stream_header(&self) -> [u8; 24] {
        self.init[80..104].try_into().unwrap()
    }
}

/// Reads up to `limit` bytes, stopping early only at end of stream.
fn read_up_to<R: Read>(reader: &mut R, limit: usize) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(limit);
    reader.take(limit as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

fn read_error(error: io::Error) -> Error {
    Error::from_read(error)
}

/// The first bytes of a member, split into what they turned out to be.
pub enum Sniffed {
    /// Not encrypted. `head` holds the bytes already consumed from the stream.
    Plain { head: Vec<u8> },
    /// v2 or v3: the header was consumed, the ciphertext follows.
    Framed(Header),
    /// No magic and not an archive: a v1 file. `head` is salt + start of ciphertext.
    Legacy { head: Vec<u8> },
}

/// Looks at the beginning of a member. Consumes the header (v2/v3) or the first bytes.
pub fn sniff<R: Read>(reader: &mut R) -> Result<Sniffed, Error> {
    let mut head = read_up_to(reader, FILE_ID_SIZE).map_err(read_error)?;
    if head.len() == FILE_ID_SIZE && has_magic(&head) {
        let version = head[9];
        if !matches!(version, 2 | 3) {
            return Err(Error::Unsupported(version));
        }
        if head[10..16].iter().any(|byte| *byte != 0) {
            return Err(Error::Corrupted("invalid SecureTar header".into()));
        }
        let rest = if version == 2 {
            V2_HEADER_SIZE - FILE_ID_SIZE
        } else {
            V3_HEADER_SIZE - FILE_ID_SIZE
        };
        let more = read_up_to(reader, rest).map_err(read_error)?;
        if more.len() != rest {
            return Err(Error::Corrupted("truncated SecureTar header".into()));
        }
        let size = u64::from_be_bytes(more[0..8].try_into().unwrap());
        return Ok(Sniffed::Framed(Header {
            version,
            plaintext_size: Some(size),
            init: more[METADATA_SIZE..].to_vec(),
        }));
    }
    if is_gzip(&head) {
        return Ok(Sniffed::Plain { head });
    }
    let more = read_up_to(reader, PROBE_SIZE + AES_BLOCK - head.len()).map_err(read_error)?;
    head.extend_from_slice(&more);
    if is_tar(&head) {
        return Ok(Sniffed::Plain { head });
    }
    Ok(Sniffed::Legacy { head })
}

/// Encryption detected from a buffer with the first bytes of a member.
pub fn classify(head: &[u8]) -> Encryption {
    if has_magic(head) && head.len() > 9 {
        match head[9] {
            2 => Encryption::V2,
            3 => Encryption::V3,
            _ => Encryption::V1,
        }
    } else if looks_like_archive(head) || head.len() < V1_MIN_SIZE {
        Encryption::None
    } else {
        Encryption::V1
    }
}

fn sha256_rounds(mut data: Vec<u8>) -> [u8; 32] {
    for _ in 0..100 {
        data = Sha256::digest(&data).to_vec();
    }
    data.try_into().unwrap()
}

pub fn aes_key(password: &str) -> [u8; 16] {
    sha256_rounds(password.as_bytes().to_vec())[..16].try_into().unwrap()
}

pub fn aes_iv(key: &[u8; 16], salt: &[u8]) -> [u8; 16] {
    let mut data = key.to_vec();
    data.extend_from_slice(salt);
    sha256_rounds(data)[..16].try_into().unwrap()
}

pub fn v3_root_key(password: &str, salt: &[u8; 16]) -> Result<[u8; 32], Error> {
    let mut key = [0u8; 32];
    crypto_pwhash(
        &mut key,
        password.as_bytes(),
        salt,
        V3_OPSLIMIT,
        V3_MEMLIMIT,
        PasswordHashAlgorithm::Argon2id13,
    )
    .map_err(|error| Error::Internal(format!("argon2id: {error}")))?;
    Ok(key)
}

pub fn v3_subkey(root: &[u8; 32], salt: &[u8]) -> [u8; 32] {
    let mac = Blake2bMac::<U32>::new_with_salt_and_personal(Some(root), salt, V3_PERSONAL)
        .expect("valid BLAKE2b parameters");
    mac.finalize().into_bytes().into()
}

fn decrypt_probe(key: &[u8; 16], salt: &[u8], ciphertext: &[u8]) -> Vec<u8> {
    let blocks = ciphertext.len() / AES_BLOCK * AES_BLOCK;
    let mut buf = ciphertext[..blocks].to_vec();
    let mut cipher = Aes128CbcDec::new(key.into(), (&aes_iv(key, salt)).into());
    let (chunks, _) = aes::Block::slice_as_chunks_mut(&mut buf);
    cipher.decrypt_blocks(chunks);
    buf
}

/// Passwords to try and the keys that already proved right.
pub struct Keyring {
    candidates: Vec<String>,
    chosen: Option<usize>,
    v3_roots: HashMap<[u8; 16], [u8; 32]>,
}

impl Keyring {
    pub fn new(input: Option<&str>) -> Self {
        let candidates = input.map(keys::candidates).unwrap_or_default();
        Keyring { candidates, chosen: None, v3_roots: HashMap::new() }
    }

    pub fn has_key(&self) -> bool {
        !self.candidates.is_empty()
    }

    /// Whether the password that worked differs from what the user typed.
    pub fn normalized(&self) -> bool {
        self.chosen.is_some_and(|index| index > 0)
    }

    /// Candidate indexes, the one that already worked first.
    fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.candidates.len()).collect();
        if let Some(chosen) = self.chosen {
            order.retain(|index| *index != chosen);
            order.insert(0, chosen);
        }
        order
    }

    fn require_key(&self) -> Result<(), Error> {
        if self.has_key() { Ok(()) } else { Err(Error::KeyRequired) }
    }

    fn aes_key_for(&mut self, salt: &[u8], ciphertext: &[u8]) -> Result<[u8; 16], Error> {
        self.require_key()?;
        for index in self.order() {
            let key = aes_key(&self.candidates[index]);
            if looks_like_archive(&decrypt_probe(&key, salt, ciphertext)) {
                self.chosen = Some(index);
                return Ok(key);
            }
        }
        Err(Error::WrongKey)
    }

    fn v3_key_for(&mut self, header: &Header) -> Result<[u8; 32], Error> {
        self.require_key()?;
        let root_salt = header.v3_root_salt();
        let matches = |root: &[u8; 32]| v3_subkey(root, header.v3_validation_salt()) == header.v3_validation_key();
        if let Some(root) = self.v3_roots.get(&root_salt) {
            if matches(root) {
                return Ok(v3_subkey(root, header.v3_stream_salt()));
            }
            return Err(Error::WrongKey);
        }
        for index in self.order() {
            let root = v3_root_key(&self.candidates[index], &root_salt)?;
            if matches(&root) {
                self.chosen = Some(index);
                self.v3_roots.insert(root_salt, root);
                return Ok(v3_subkey(&root, header.v3_stream_salt()));
            }
        }
        Err(Error::WrongKey)
    }
}

/// Bytes already taken from a member while sniffing, followed by the rest of it.
pub type Source<R> = io::Chain<Cursor<Vec<u8>>, R>;

/// The plaintext of a member (still gzip or tar). Sendable to another thread whenever the
/// underlying reader is, so decryption can run on its own pipeline stage.
pub enum Plaintext<R> {
    Plain(Source<R>),
    Aes(Box<AesCbcReader<Source<R>>>),
    Stream(Box<SecretStreamReader<Source<R>>>),
}

impl<R: Read> Read for Plaintext<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Plaintext::Plain(reader) => reader.read(buf),
            Plaintext::Aes(reader) => reader.read(buf),
            Plaintext::Stream(reader) => reader.read(buf),
        }
    }
}

/// Opens a member for reading: returns its plaintext (still gzip/tar) and its encryption.
/// `size` is the member size when known; it bounds v1/v2 ciphertext and checks v3 framing.
pub fn open<R: Read>(mut reader: R, size: Option<u64>, keyring: &mut Keyring) -> Result<(Plaintext<R>, Encryption), Error> {
    match sniff(&mut reader)? {
        Sniffed::Plain { head } => Ok((Plaintext::Plain(Cursor::new(head).chain(reader)), Encryption::None)),
        // Too short to be encrypted at all: hand it on as is (the caller sees it is no archive).
        Sniffed::Legacy { head } if head.len() < V1_MIN_SIZE => {
            Ok((Plaintext::Plain(Cursor::new(head).chain(reader)), Encryption::None))
        }
        Sniffed::Legacy { head } => {
            let (salt, start) = head.split_at(AES_BLOCK);
            let key = keyring.aes_key_for(salt, start)?;
            let source = Cursor::new(start.to_vec()).chain(reader);
            Ok((Plaintext::Aes(Box::new(AesCbcReader::new(source, &key, salt, None))), Encryption::V1))
        }
        Sniffed::Framed(header) if header.version == 2 => {
            let probe = read_up_to(&mut reader, PROBE_SIZE).map_err(read_error)?;
            let key = keyring.aes_key_for(header.salt(), &probe)?;
            let plaintext_size = header.plaintext_size.filter(|size| *size > 0);
            let source = Cursor::new(probe).chain(reader);
            let aes = AesCbcReader::new(source, &key, header.salt(), plaintext_size);
            Ok((Plaintext::Aes(Box::new(aes)), Encryption::V2))
        }
        Sniffed::Framed(header) => {
            let key = keyring.v3_key_for(&header)?;
            let plaintext_size = header.plaintext_size.unwrap_or(0);
            let ciphertext_size = plaintext_size + v3_overhead(plaintext_size);
            if let Some(size) = size
                && size < V3_HEADER_SIZE as u64 + ciphertext_size
            {
                return Err(Error::Corrupted("encrypted archive is truncated".into()));
            }
            let source = Cursor::new(Vec::new()).chain(reader);
            let stream = SecretStreamReader::new(source, &key, &header.v3_stream_header(), ciphertext_size);
            Ok((Plaintext::Stream(Box::new(stream)), Encryption::V3))
        }
    }
}

/// Secretstream overhead for a plaintext size, as written by SecureTar v3.
pub fn v3_overhead(plaintext_size: u64) -> u64 {
    let chunks = plaintext_size.div_ceil(V3_CHUNK as u64).max(1);
    chunks * V3_ABYTES as u64
}

/// Streaming AES-128-CBC decryption with PKCS#7 removal at the end.
pub struct AesCbcReader<R> {
    source: R,
    cipher: Aes128CbcDec,
    /// Ciphertext not yet decrypted (less than one block, or read ahead).
    pending: Vec<u8>,
    chunk: Vec<u8>,
    /// Decrypted bytes ready to hand out.
    out: Vec<u8>,
    out_pos: usize,
    /// Last decrypted block, held back until it is known whether it carries padding.
    held: Option<[u8; AES_BLOCK]>,
    plaintext_size: Option<u64>,
    produced: u64,
    finished: bool,
}

impl<R: Read> AesCbcReader<R> {
    pub fn new(source: R, key: &[u8; 16], salt: &[u8], plaintext_size: Option<u64>) -> Self {
        let iv = aes_iv(key, salt);
        AesCbcReader {
            source,
            cipher: Aes128CbcDec::new(key.into(), (&iv).into()),
            pending: Vec::new(),
            chunk: vec![0u8; READ_CHUNK],
            out: Vec::new(),
            out_pos: 0,
            held: None,
            plaintext_size,
            produced: 0,
            finished: false,
        }
    }

    fn emit(&mut self, data: &[u8]) {
        let data = match self.plaintext_size {
            Some(limit) => {
                let room = limit.saturating_sub(self.produced) as usize;
                &data[..data.len().min(room)]
            }
            None => data,
        };
        self.produced += data.len() as u64;
        self.out.extend_from_slice(data);
    }

    fn fill(&mut self) -> io::Result<()> {
        self.out.clear();
        self.out_pos = 0;
        while self.out.is_empty() && !self.finished {
            let read = self.source.read(&mut self.chunk)?;
            if read == 0 {
                self.finish();
                break;
            }
            self.pending.extend_from_slice(&self.chunk[..read]);
            let whole = self.pending.len() / AES_BLOCK * AES_BLOCK;
            if whole == 0 {
                continue;
            }
            let mut blocks: Vec<u8> = self.pending.drain(..whole).collect();
            let (chunks, _) = aes::Block::slice_as_chunks_mut(&mut blocks);
            self.cipher.decrypt_blocks(chunks);
            let (body, last) = blocks.split_at(blocks.len() - AES_BLOCK);
            if let Some(held) = self.held.take() {
                self.emit(&held);
            }
            self.emit(body);
            self.held = Some(last.try_into().unwrap());
        }
        Ok(())
    }

    fn finish(&mut self) {
        self.finished = true;
        let Some(last) = self.held.take() else {
            return;
        };
        let pad = last[AES_BLOCK - 1] as usize;
        let padded = (1..=AES_BLOCK).contains(&pad) && last[AES_BLOCK - pad..].iter().all(|byte| *byte as usize == pad);
        if self.plaintext_size.is_some() || !padded {
            self.emit(&last);
        } else {
            self.emit(&last[..AES_BLOCK - pad]);
        }
    }
}

impl<R: Read> Read for AesCbcReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.out_pos >= self.out.len() {
            if self.finished {
                return Ok(0);
            }
            self.fill()?;
        }
        let available = &self.out[self.out_pos..];
        let count = available.len().min(buf.len());
        buf[..count].copy_from_slice(&available[..count]);
        self.out_pos += count;
        Ok(count)
    }
}

/// Streaming XChaCha20-Poly1305 secretstream decryption (libsodium format).
pub struct SecretStreamReader<R> {
    source: R,
    stream: DryocStream<Pull>,
    remaining: u64,
    chunk: Vec<u8>,
    out: Vec<u8>,
    out_pos: usize,
    finished: bool,
}

impl<R: Read> SecretStreamReader<R> {
    pub fn new(source: R, key: &[u8; 32], header: &[u8; 24], ciphertext_size: u64) -> Self {
        let key = StreamKey::from(*key);
        let header = StreamHeader::from(*header);
        SecretStreamReader {
            source,
            stream: DryocStream::init_pull(&key, &header),
            remaining: ciphertext_size,
            chunk: Vec::with_capacity(V3_CHUNK + V3_ABYTES),
            out: Vec::new(),
            out_pos: 0,
            finished: false,
        }
    }

    fn fill(&mut self) -> io::Result<()> {
        self.out.clear();
        self.out_pos = 0;
        while self.out.is_empty() && !self.finished {
            if self.remaining == 0 {
                return Err(corrupted("encrypted archive ends without its final block"));
            }
            let size = (V3_CHUNK + V3_ABYTES).min(self.remaining as usize);
            self.chunk.resize(size, 0);
            self.source.read_exact(&mut self.chunk).map_err(|error| {
                if error.kind() == io::ErrorKind::UnexpectedEof {
                    corrupted("encrypted archive is truncated")
                } else {
                    error
                }
            })?;
            self.remaining -= size as u64;
            let (message, tag) = self
                .stream
                .pull_to_vec(&self.chunk, None)
                .map_err(|_| corrupted("encrypted data failed authentication"))?;
            if matches!(tag, Tag::Final) {
                if self.remaining != 0 {
                    return Err(corrupted("unexpected final block in encrypted archive"));
                }
                self.finished = true;
            }
            self.out = message;
        }
        Ok(())
    }
}

impl<R: Read> Read for SecretStreamReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.out_pos >= self.out.len() {
            if self.finished {
                return Ok(0);
            }
            self.fill()?;
        }
        let available = &self.out[self.out_pos..];
        let count = available.len().min(buf.len());
        buf[..count].copy_from_slice(&available[..count]);
        self.out_pos += count;
        Ok(count)
    }
}

/// An io::Error that marks damaged input rather than a failing device.
#[derive(Debug)]
pub struct CorruptedData(pub String);

impl std::fmt::Display for CorruptedData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CorruptedData {}

fn corrupted(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, CorruptedData(message.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overhead_matches_reference() {
        assert_eq!(v3_overhead(0), 17);
        assert_eq!(v3_overhead(1), 17);
        assert_eq!(v3_overhead(V3_CHUNK as u64), 17);
        assert_eq!(v3_overhead(V3_CHUNK as u64 + 1), 34);
    }

    #[test]
    fn classify_heads() {
        assert_eq!(classify(b"SecureTar\x02\0\0\0\0\0\0"), Encryption::V2);
        assert_eq!(classify(b"SecureTar\x03\0\0\0\0\0\0"), Encryption::V3);
        assert_eq!(classify(b"\x1f\x8b\x08\0"), Encryption::None);
        assert_eq!(classify(&[7u8; 64]), Encryption::V1);
        assert_eq!(classify(&[7u8; 20]), Encryption::None);
    }
}
