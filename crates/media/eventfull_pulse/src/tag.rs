//! The protocol's tagged values: each has a byte for its type, then its bytes, big endian.

use exact_units::{Micros, Secs};

use crate::error::Error;

/// Most channels of a stream, as the protocol has it.
pub const CHANNELS_MAX: u8 = 32;

/// The highest rate of a stream, as the protocol has it, in frames a second.
pub const RATE_MAX: u32 = 768_000;

/// Most properties of one thing.
pub const PROPERTIES_MAX: usize = 1024;

/// Bytes of samples of a 32-bit float, little endian, as the protocol numbers it.
pub const FLOAT32_LE: u8 = 5;

const STRING: u8 = b't';
const STRING_NULL: u8 = b'N';
const U32: u8 = b'L';
const U8: u8 = b'B';
const S64: u8 = b'r';
const SPEC: u8 = b'a';
const ARBITRARY: u8 = b'x';
const TRUE: u8 = b'1';
const FALSE: u8 = b'0';
const TIME: u8 = b'T';
const USEC: u8 = b'U'; // spirit-level: allow(C0033) the protocol's tag byte, not a length of time
const MAP: u8 = b'm';
const VOLUMES: u8 = b'v';
const PROPERTIES: u8 = b'P';
const VOLUME: u8 = b'V';
const FORMAT: u8 = b'f';

/// How a stream's samples are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    /// The sample format's number in the protocol ([FLOAT32_LE]).
    pub format: u8,
    /// Channels, 1 to [CHANNELS_MAX].
    pub channels: u8,
    /// Frames a second, 1 to [RATE_MAX].
    pub rate: u32, // spirit-level: allow(C0033) the protocol's own number, given its unit by the caller
}

/// The properties of something on the server, in the order it sent them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Properties(pub Vec<(String, String)>);

impl Properties {
    /// The value of `key`; `None` when it is not there.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }

    /// The value of `key` as a number.
    pub fn number(&self, key: &str) -> Option<u32> {
        self.get(key)?.parse().ok()
    }
}

/// Reads tagged values from a message, never past its end.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    rest: &'a [u8],
}

fn malformed<T>(what: &'static str) -> Result<T, Error> {
    Err(Error::Malformed { what })
}

impl<'a> Reader<'a> {
    /// Reads from `message`.
    pub const fn new(message: &'a [u8]) -> Self {
        Self { rest: message }
    }

    /// Whether every value was read.
    pub const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// What was not read yet.
    pub const fn rest(&self) -> &'a [u8] {
        self.rest
    }

    fn take(&mut self, bytes: usize) -> Result<&'a [u8], Error> {
        match self.rest.split_at_checked(bytes) {
            Some((taken, rest)) => {
                self.rest = rest;
                Ok(taken)
            }
            None => malformed("a message that ends within a value"),
        }
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut bytes = [0; N];
        bytes.copy_from_slice(self.take(N)?);
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        self.array().map(|[byte]| byte)
    }

    fn word(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_be_bytes)
    }

    fn tag(&mut self, wanted: u8) -> Result<(), Error> {
        if self.byte()? == wanted {
            Ok(())
        } else {
            malformed("a value of another type than the protocol has there")
        }
    }

    /// A number.
    ///
    /// # Errors
    ///
    /// [Error::Malformed], as every reading here.
    pub fn u32(&mut self) -> Result<u32, Error> {
        self.tag(U32)?;
        self.word()
    }

    /// The number of a thing, or none.
    pub fn index(&mut self) -> Result<Option<u32>, Error> {
        self.u32().map(|index| Some(index).filter(|index| *index != u32::MAX))
    }

    /// A small number.
    pub fn u8(&mut self) -> Result<u8, Error> {
        self.tag(U8)?;
        self.byte()
    }

    /// A signed number.
    pub fn s64(&mut self) -> Result<i64, Error> {
        self.tag(S64)?;
        self.array().map(i64::from_be_bytes)
    }

    /// A length of time.
    pub fn usec(&mut self) -> Result<Micros<u64>, Error> {
        self.tag(USEC)?;
        self.array().map(|bytes| Micros::new(u64::from_be_bytes(bytes)))
    }

    /// A time of day in seconds and microseconds, as its sender wrote it.
    pub fn time(&mut self) -> Result<(Secs<u32>, Micros<u32>), Error> {
        self.tag(TIME)?;
        Ok((Secs::new(self.word()?), Micros::new(self.word()?)))
    }

    /// Yes or no.
    pub fn bool(&mut self) -> Result<bool, Error> {
        match self.byte()? {
            TRUE => Ok(true),
            FALSE => Ok(false),
            _ => malformed("neither yes nor no"),
        }
    }

    /// A text, or none; bytes that are no text are replaced.
    pub fn string(&mut self) -> Result<Option<String>, Error> {
        match self.byte()? {
            STRING_NULL => Ok(None),
            STRING => {
                let Some(end) = self.rest.iter().position(|byte| *byte == 0) else {
                    return malformed("a text without its end");
                };
                let text = String::from_utf8_lossy(self.take(end)?).into_owned();
                self.take(1)?;
                Ok(Some(text))
            }
            _ => malformed("a value that is no text"),
        }
    }

    /// Bytes.
    pub fn arbitrary(&mut self) -> Result<&'a [u8], Error> {
        self.tag(ARBITRARY)?;
        let length = self.word()?;
        self.take(usize::try_from(length).unwrap_or(usize::MAX))
    }

    /// How samples are laid out.
    pub fn spec(&mut self) -> Result<Spec, Error> {
        self.tag(SPEC)?;
        let (format, channels, rate) = (self.byte()?, self.byte()?, self.word()?);
        if !(1..=CHANNELS_MAX).contains(&channels) || !(1..=RATE_MAX).contains(&rate) {
            return malformed("a stream of no or too many channels, or at no rate there is");
        }
        Ok(Spec { format, channels, rate })
    }

    /// Where each channel plays or records.
    pub fn map(&mut self) -> Result<Vec<u8>, Error> {
        self.tag(MAP)?;
        let channels = self.channels()?;
        self.take(usize::from(channels)).map(<[u8]>::to_vec)
    }

    fn channels(&mut self) -> Result<u8, Error> {
        match self.byte()? {
            channels if channels <= CHANNELS_MAX => Ok(channels),
            _ => malformed("more channels than any stream has"),
        }
    }

    /// Each channel's volume.
    pub fn volumes(&mut self) -> Result<Vec<u32>, Error> {
        self.tag(VOLUMES)?;
        let channels = self.channels()?;
        (0..channels).map(|_| self.word()).collect()
    }

    /// One volume.
    pub fn volume(&mut self) -> Result<u32, Error> {
        self.tag(VOLUME)?;
        self.word()
    }

    /// Properties, at most [PROPERTIES_MAX]; a value that is no text is left out.
    pub fn properties(&mut self) -> Result<Properties, Error> {
        self.tag(PROPERTIES)?;
        let mut found = Vec::new();
        while let Some(key) = self.string()? {
            if found.len() >= PROPERTIES_MAX {
                return malformed("more properties than anything has");
            }
            let length = self.u32()?;
            let value = self.arbitrary()?;
            if usize::try_from(length) != Ok(value.len()) {
                return malformed("a property whose two lengths differ");
            }
            if let Ok(value) = core::str::from_utf8(value.strip_suffix(&[0]).unwrap_or(value)) {
                found.push((key, value.to_owned()));
            }
        }
        Ok(Properties(found))
    }

    /// A stream format with its properties; only that it is there matters here.
    pub fn format(&mut self) -> Result<(), Error> {
        self.tag(FORMAT)?;
        self.u8()?;
        self.properties().map(drop)
    }
}

/// Writes tagged values.
#[derive(Debug, Clone, Default)]
pub struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    /// The message written.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn tagged(&mut self, tag: u8, bytes: &[u8]) -> &mut Self {
        self.bytes.push(tag);
        self.bytes.extend_from_slice(bytes);
        self
    }

    /// A number.
    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.tagged(U32, &value.to_be_bytes())
    }

    /// The number of a thing, or none.
    pub fn index(&mut self, index: Option<u32>) -> &mut Self {
        self.u32(index.unwrap_or(u32::MAX))
    }

    /// A small number.
    pub fn u8(&mut self, value: u8) -> &mut Self {
        self.tagged(U8, &[value])
    }

    /// A signed number.
    pub fn s64(&mut self, value: i64) -> &mut Self {
        self.tagged(S64, &value.to_be_bytes())
    }

    /// A length of time.
    pub fn usec(&mut self, value: Micros<u64>) -> &mut Self {
        self.tagged(USEC, &value.get().to_be_bytes())
    }

    /// A time of day: its whole seconds and the rest.
    pub fn time(&mut self, whole: Secs<u32>, rest: Micros<u32>) -> &mut Self {
        self.tagged(TIME, &whole.get().to_be_bytes());
        self.bytes.extend_from_slice(&rest.get().to_be_bytes());
        self
    }

    /// Yes or no.
    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.tagged(if value { TRUE } else { FALSE }, &[])
    }

    /// A text, or none. It ends at its first zero byte, which the protocol has as a text's end.
    pub fn string(&mut self, text: Option<&str>) -> &mut Self {
        let Some(text) = text else { return self.tagged(STRING_NULL, &[]) };
        let text = text.split('\0').next().unwrap_or_default();
        self.tagged(STRING, text.as_bytes());
        self.bytes.push(0);
        self
    }

    /// Bytes.
    ///
    /// # Panics
    ///
    /// For more than 4 GiB.
    pub fn arbitrary(&mut self, bytes: &[u8]) -> &mut Self {
        let length = u32::try_from(bytes.len()).expect("bytes sent from here are few");
        self.tagged(ARBITRARY, &length.to_be_bytes());
        self.bytes.extend_from_slice(bytes);
        self
    }

    /// How samples are laid out.
    pub fn spec(&mut self, spec: Spec) -> &mut Self {
        self.tagged(SPEC, &[spec.format, spec.channels]);
        self.bytes.extend_from_slice(&spec.rate.to_be_bytes());
        self
    }

    /// Where each channel plays or records.
    ///
    /// # Panics
    ///
    /// For more than 255 channels.
    pub fn map(&mut self, map: &[u8]) -> &mut Self {
        let channels = u8::try_from(map.len()).expect("a map read or made here has at most 32 channels");
        self.tagged(MAP, &[channels]);
        self.bytes.extend_from_slice(map);
        self
    }

    /// Each channel's volume.
    ///
    /// # Panics
    ///
    /// For more than 255 channels.
    pub fn volumes(&mut self, volumes: &[u32]) -> &mut Self {
        let channels = u8::try_from(volumes.len()).expect("a stream has at most 32 channels");
        self.tagged(VOLUMES, &[channels]);
        for volume in volumes {
            self.bytes.extend_from_slice(&volume.to_be_bytes());
        }
        self
    }

    /// One volume.
    pub fn volume(&mut self, volume: u32) -> &mut Self {
        self.tagged(VOLUME, &volume.to_be_bytes())
    }

    /// Properties, each value a text.
    ///
    /// # Panics
    ///
    /// For a value of more than 4 GiB.
    pub fn properties<'p>(&mut self, properties: impl IntoIterator<Item = (&'p str, &'p str)>) -> &mut Self {
        self.tagged(PROPERTIES, &[]);
        for (key, value) in properties {
            let mut value = value.as_bytes().to_vec();
            value.push(0);
            self.string(Some(key));
            self.u32(u32::try_from(value.len()).expect("a property sent from here is short"));
            self.arbitrary(&value);
        }
        self.string(None)
    }

    /// Plain samples as a stream format.
    pub fn plain_format(&mut self) -> &mut Self {
        const PLAIN: u8 = 1;
        self.tagged(FORMAT, &[]);
        self.u8(PLAIN).properties([])
    }
}
