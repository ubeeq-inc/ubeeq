//! Streaming STORE archives in the format of streamCommerceZip.
//! Keep the directory in memory and patch the CRC in each local header
//! before hashing the complete, private spool.
use super::{Error, Failure, Host, Result, Sha256, V};
use sha2::Digest;
use std::io::{self, Read, Seek, SeekFrom, Write};

pub(super) fn name(asset: &V) -> Result<String> {
    let id = super::string(&asset["id"])?;
    // Commerce generates path-free identifiers. The display label is never a path.
    if id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(Error::InvalidAsset);
    }
    let mut value = format!("{id}-");
    for unit in asset["label"]
        .as_str()
        .ok_or(Error::InvalidAsset)?
        .encode_utf16()
        .take(100)
    {
        value.push(match u8::try_from(unit) {
            Ok(b) if b.is_ascii_alphanumeric() || b"._-".contains(&b) => char::from(b),
            _ => '_',
        });
    }
    Ok(value)
}

pub(crate) fn add_size(total: u64, bytes: u64, name: usize) -> Result<u64> {
    let name = u16::try_from(name).map_err(|_| Error::InvalidAsset)?;
    let overhead = 76 + 2 * u64::from(name);
    total
        .checked_add(overhead)
        .and_then(|n| n.checked_add(bytes))
        .filter(|n| *n <= u64::from(u32::MAX))
        .ok_or(Error::InvalidAsset)
}

struct Entry<'a, W> {
    output: &'a mut W,
    remaining: u64,
    sha: Sha256,
    crc: crc32fast::Hasher,
    failed: bool,
}

impl<W: Write> Write for Entry<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            self.failed = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized source",
            ));
        }
        let n = self.output.write(bytes)?;
        self.sha.update(&bytes[..n]);
        self.crc.update(&bytes[..n]);
        self.remaining -= n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

fn io_error(_: io::Error) -> Failure {
    Failure::Delivery
}

fn header(length: u32, filename: u16) -> [u8; 30] {
    let mut local = [0; 30];
    local[..4].copy_from_slice(&0x04034b50_u32.to_le_bytes());
    local[4..6].copy_from_slice(&20_u16.to_le_bytes());
    local[6..8].copy_from_slice(&0x800_u16.to_le_bytes());
    local[12..14].copy_from_slice(&33_u16.to_le_bytes());
    local[18..22].copy_from_slice(&length.to_le_bytes());
    local[22..26].copy_from_slice(&length.to_le_bytes());
    local[26..28].copy_from_slice(&filename.to_le_bytes());
    local
}

pub(super) fn build<H: Host>(
    host: &mut H,
    files: &[V],
    size: u64,
) -> std::result::Result<(H::Spool, String), Failure> {
    let count = u16::try_from(files.len()).map_err(|_| Failure::Format)?;
    let mut ordered = files
        .iter()
        .map(|asset| Ok((name(asset)?, asset)))
        .collect::<Result<Vec<_>>>()
        .map_err(|_| Failure::Format)?;
    ordered.sort_by(|a, b| a.0.cmp(&b.0));
    if ordered.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err(Failure::Content);
    }
    let mut spool = host.spool().map_err(|_| Failure::Delivery)?;
    if spool.seek(SeekFrom::End(0)).map_err(io_error)? != 0 {
        return Err(Failure::Delivery);
    }
    let mut directory = Vec::new();
    for (filename, asset) in ordered {
        let start = offset(&mut spool)?;
        let length = asset["byteLength"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(Failure::Format)?;
        let mut local = header(
            length,
            u16::try_from(filename.len()).map_err(|_| Failure::Format)?,
        );
        spool.write_all(&local).map_err(io_error)?;
        spool.write_all(filename.as_bytes()).map_err(io_error)?;
        let mut entry = Entry {
            output: &mut spool,
            remaining: u64::from(length),
            sha: Sha256::new(),
            crc: crc32fast::Hasher::new(),
            failed: false,
        };
        let copied = host.copy_source(asset, &mut entry);
        if entry.failed {
            return Err(Failure::Read);
        }
        copied.map_err(Failure::source)?;
        if entry.remaining != 0 || asset["checksum"] != crate::hex(&entry.sha.finalize()) {
            return Err(Failure::Read);
        }
        let crc = entry.crc.finalize().to_le_bytes();
        local[14..18].copy_from_slice(&crc);
        spool
            .seek(SeekFrom::Start(u64::from(start) + 14))
            .map_err(io_error)?;
        spool.write_all(&crc).map_err(io_error)?;
        spool.seek(SeekFrom::End(0)).map_err(io_error)?;

        let mut central = [0; 46];
        central[..4].copy_from_slice(&0x02014b50_u32.to_le_bytes());
        central[4..6].copy_from_slice(&20_u16.to_le_bytes());
        central[6..30].copy_from_slice(&local[4..28]);
        central[42..46].copy_from_slice(&start.to_le_bytes());
        directory.extend_from_slice(&central);
        directory.extend_from_slice(filename.as_bytes());
    }
    let start = offset(&mut spool)?;
    let len = u32::try_from(directory.len()).map_err(|_| Failure::Format)?;
    let mut end = [0; 22];
    end[..4].copy_from_slice(&0x06054b50_u32.to_le_bytes());
    end[8..10].copy_from_slice(&count.to_le_bytes());
    end[10..12].copy_from_slice(&count.to_le_bytes());
    end[12..16].copy_from_slice(&len.to_le_bytes());
    end[16..20].copy_from_slice(&start.to_le_bytes());
    spool.write_all(&directory).map_err(io_error)?;
    spool.write_all(&end).map_err(io_error)?;
    spool.flush().map_err(io_error)?;
    if u64::from(offset(&mut spool)?) != size {
        return Err(Failure::Delivery);
    }
    spool.rewind().map_err(io_error)?;
    let mut hash = Sha256::new();
    let mut block = [0_u8; 32 * 1024];
    let mut remaining = size;
    while remaining > 0 {
        let length = remaining.min(block.len() as u64) as usize;
        spool.read_exact(&mut block[..length]).map_err(io_error)?;
        hash.update(&block[..length]);
        remaining -= length as u64;
    }
    spool.rewind().map_err(io_error)?;
    Ok((spool, crate::hex(&hash.finalize())))
}

fn offset(file: &mut impl Seek) -> std::result::Result<u32, Failure> {
    u32::try_from(file.stream_position().map_err(io_error)?).map_err(|_| Failure::Format)
}
