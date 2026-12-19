//! A location's id: 16 random bytes its marker holds.

use std::hash::{BuildHasher, Hasher};

/// A location's id: 16 random bytes given when its marker is first written, written as 32 lowercase hex digits.
///
/// A drive mounted at another path, or on another PC, is still the same location: an app records where a project
/// lies by this id, never by a path.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocationId([u8; 16]);

impl LocationId {
    /// The id of the bytes `bytes`.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Its bytes, as a record holds them.
    pub const fn bytes(&self) -> [u8; 16] {
        self.0
    }

    /// A new id, from the system's random source.
    pub fn new_random() -> Self {
        let mut bytes = [0u8; 16];
        let (lo, hi) = bytes.split_at_mut(8);
        lo.copy_from_slice(&random_u64().to_le_bytes());
        hi.copy_from_slice(&random_u64().to_le_bytes());
        Self(bytes)
    }

    /// The id written as 32 hex digits; none for any other text.
    pub fn parse(hex: &str) -> Option<Self> {
        let hex = hex.as_bytes();
        if hex.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        let (pairs, _) = hex.as_chunks::<2>();
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            let digit = |d: u8| char::from(d).to_digit(16).and_then(|d| u8::try_from(d).ok());
            *byte = (digit(*high)? << 4) | digit(*low)?;
        }
        Some(Self(bytes))
    }
}

impl core::fmt::Display for LocationId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl core::fmt::Debug for LocationId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "LocationId({self})")
    }
}

/// 64 bits from the system's random source: std seeds each `RandomState` from it.
fn random_u64() -> u64 {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    hasher.write_u128(now);
    hasher.write_u32(std::process::id());
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_reads_back_from_its_text_and_nothing_else_reads() {
        let id = LocationId::new_random();
        assert_eq!(LocationId::parse(&id.to_string()), Some(id));
        assert_ne!(LocationId::new_random(), id);
        for bad in [
            "",
            "0f",
            &"g".repeat(32),
            &"0".repeat(31),
            &"0".repeat(33),
            "0f8e00000000000000000000000000é",
        ] {
            assert_eq!(LocationId::parse(bad), None, "{bad:?}");
        }
        assert_eq!(LocationId::parse(&"0F".repeat(16)), Some(LocationId::from_bytes([0x0f; 16])));
    }
}
