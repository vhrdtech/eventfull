//! The blocks of the file, ASAM MDF 4.1, the chapter on the block structure. All numbers are little-endian, and every
//! block starts at a multiple of 8.
//!
//! A block is written behind what it links to, so only the header, which stands first, is filled in at the end.

use std::borrow::Cow;
use std::io::{Seek as _, SeekFrom, Write as _};

use eventfull_export_module::{OutFile, Result, failed, too_large};
use exact_units::origins::UnixNanos;

/// Bytes of the head of every block: its id, its length and the number of its links.
const HEAD: usize = 24;
/// Links of one data list. Longer lists are chained.
const LIST_LINKS_MAX: usize = 4096;
/// The most blocks of data in a file. Their addresses are held in memory until the end.
pub(crate) const DATA_BLOCKS_MAX: usize = 1 << 21;
/// What stands for a NUL, which would end a text.
const NUL_SHOWN: &str = "\u{2400}";

/// `text` without a NUL, which ends every text of the format.
pub(crate) fn shown(text: &str) -> Cow<'_, str> {
    if text.contains('\0') {
        Cow::Owned(text.replace('\0', NUL_SHOWN))
    } else {
        Cow::Borrowed(text)
    }
}

/// Where the parts of a stretch of data stand, which readers join.
#[derive(Debug, Default)]
pub(crate) struct DataList {
    /// The address of each block, and where its data starts in the whole.
    blocks: Vec<(u64, u64)>,
    /// Bytes of data in all of them.
    len: u64,
}

/// The header's own part.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Header {
    pub(crate) first_group: u64,
    pub(crate) history: u64,
    pub(crate) comment: u64,
    /// When the measurement starts.
    pub(crate) start: UnixNanos<u64>,
}

/// The file, written block after block.
#[derive(Debug)]
pub(crate) struct Blocks {
    file: OutFile,
    /// Its length.
    at: u64,
    data_blocks: usize,
}

impl Blocks {
    /// Starts the file with a header that names nothing yet.
    pub(crate) fn begin(mut file: OutFile) -> Result<Self> {
        let top = top(Header::default());
        file.write_all(&top).map_err(failed)?;
        Ok(Self { file, at: top.len() as u64, data_blocks: 0 })
    }

    /// Bytes written.
    pub(crate) fn len(&self) -> u64 {
        self.at
    }

    /// Writes the block `id` and gives its address.
    pub(crate) fn block(&mut self, id: [u8; 4], links: &[u64], data: &[u8]) -> Result<u64> {
        let at = self.at;
        let head = head(id, links, data.len());
        self.put(&head)?;
        self.put(data)?;
        let over = (head.len() + data.len()) % 8;
        if over != 0 {
            self.put([0; 8].get(over..).unwrap_or_default())?;
        }
        Ok(at)
    }

    /// Writes `text` as a text block; none for an empty one.
    pub(crate) fn text(&mut self, text: &str) -> Result<u64> {
        self.ended(*b"##TX", text)
    }

    /// Writes a comment in XML; none for an empty one.
    pub(crate) fn comment(&mut self, xml: &str) -> Result<u64> {
        self.ended(*b"##MD", xml)
    }

    fn ended(&mut self, id: [u8; 4], text: &str) -> Result<u64> {
        if text.is_empty() {
            return Ok(0);
        }
        let mut bytes = shown(text).into_owned().into_bytes();
        // at least the zero that ends it
        bytes.resize((bytes.len() + 1).next_multiple_of(8), 0);
        self.block(id, &[], &bytes)
    }

    /// Writes the next part of `list` as the block `id`.
    pub(crate) fn data(&mut self, id: [u8; 4], list: &mut DataList, data: &[u8]) -> Result<()> {
        if self.data_blocks == DATA_BLOCKS_MAX {
            return Err(too_large(
                "The file would have more blocks of data than this format can list. Export a shorter span.",
            ));
        }
        self.data_blocks += 1;
        let at = self.block(id, &[], data)?;
        list.blocks.push((at, list.len));
        list.len += data.len() as u64;
        Ok(())
    }

    /// Writes how the blocks of `list` follow each other. The link to them: none, the only block, or the first list.
    pub(crate) fn list(&mut self, list: &DataList) -> Result<u64> {
        if let [(only, _)] = list.blocks.as_slice() {
            return Ok(*only);
        }
        let mut next = 0;
        for part in list.blocks.chunks(LIST_LINKS_MAX).rev() {
            let links: Vec<u64> = core::iter::once(next).chain(part.iter().map(|(at, _)| *at)).collect();
            // no flags: the start of each block is given
            let mut data = vec![0; 4];
            data.extend((part.len() as u32).to_le_bytes());
            data.extend(part.iter().flat_map(|(_, start)| start.to_le_bytes()));
            next = self.block(*b"##DL", &links, &data)?;
        }
        Ok(next)
    }

    /// Fills in the header, which makes the file whole.
    pub(crate) fn finish(&mut self, header: Header) -> Result<()> {
        self.file.seek(SeekFrom::Start(0)).map_err(failed)?;
        self.file.write_all(&top(header)).map_err(failed)
    }

    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.file.write_all(bytes).map_err(failed)?;
        self.at += bytes.len() as u64;
        Ok(())
    }
}

/// The head of a block and its links.
fn head(id: [u8; 4], links: &[u64], data: usize) -> Vec<u8> {
    let len = HEAD + links.len() * 8 + data;
    let mut out = Vec::with_capacity(HEAD + links.len() * 8);
    out.extend(id);
    out.extend([0; 4]);
    out.extend((len as u64).to_le_bytes());
    out.extend((links.len() as u64).to_le_bytes());
    out.extend(links.iter().flat_map(|link| link.to_le_bytes()));
    out
}

/// What the file starts with: the identification block of 64 bytes and the header block of 104.
fn top(header: Header) -> Vec<u8> {
    let mut out = b"MDF     4.10    eventful".to_vec();
    out.extend([0; 4]);
    out.extend(410_u16.to_le_bytes());
    // reserved, and the flags of a file that was not finished
    out.extend([0; 34]);
    let Header { first_group, history, comment, start } = header;
    let links = [first_group, history, 0, 0, 0, comment];
    let mut data = start.raw().to_le_bytes().to_vec();
    // UTC without an offset, no quality of the clock, no start angle or distance
    data.extend([0; 24]);
    out.extend(head(*b"##HD", &links, data.len()));
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::{Header, UnixNanos, shown, top};

    #[test]
    fn the_top_has_the_sizes_of_the_format() {
        let top = top(Header { start: UnixNanos::from_raw(7), ..Header::default() });
        assert_eq!(top.len(), 64 + 104);
        assert_eq!(top.get(64..68), Some(b"##HD".as_slice()));
        assert_eq!(top.get(64 + 72..64 + 80), Some(7_u64.to_le_bytes().as_slice()));
    }

    #[test]
    fn a_nul_is_shown() {
        assert_eq!(shown("a\0b"), "a\u{2400}b");
    }
}
