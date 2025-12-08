//
// Copyright (c) 2025 rustmailer.com (https://rustmailer.com)
//
// This file is part of the Bichon Email Archiving Project
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

/// Bichon Archive Format Specification
///
/// Ultra-minimal format that stores only compressed email bodies.
/// All metadata lives in Tantivy (offset, size, envelope_id, timestamps).
///
/// File Structure:
/// - 4096-byte header (4k-aligned: magic + version + reserved)
/// - Compressed email blocks (4k-aligned)

pub const MAGIC_BYTES: &[u8; 8] = b"BARCH\x00\x01\x00";
pub const FORMAT_VERSION: u16 = 1;
pub const BLOCK_SIZE: usize = 4096;
pub const HEADER_SIZE: usize = 4096;

/// Archive file header (4096 bytes total, 4k-aligned)
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ArchiveHeader {
    /// Magic bytes: b"BARCH\x00\x01"
    pub magic: [u8; 8],
    /// Format version
    pub version: u16,
    /// Reserved for future use (4086 bytes)
    pub reserved: [u8; 4086],
}

impl ArchiveHeader {
    /// Create a new archive header with current format version
    pub fn new() -> Self {
        Self {
            magic: *MAGIC_BYTES,
            version: FORMAT_VERSION,
            reserved: [0u8; 4086],
        }
    }

    /// Validate the header magic and version
    pub fn validate(&self) -> Result<(), String> {
        if &self.magic != MAGIC_BYTES {
            return Err(format!(
                "Invalid magic bytes: expected {:?}, got {:?}",
                MAGIC_BYTES, &self.magic
            ));
        }
        if self.version > FORMAT_VERSION {
            return Err(format!(
                "Unsupported format version: {} (current: {})",
                self.version, FORMAT_VERSION
            ));
        }
        Ok(())
    }

    /// Convert header to bytes for writing
    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        let mut bytes = [0u8; HEADER_SIZE];
        bytes[0..8].copy_from_slice(&self.magic);
        bytes[8..10].copy_from_slice(&self.version.to_le_bytes());
        bytes[10..4096].copy_from_slice(&self.reserved);
        bytes
    }

    /// Parse header from bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER_SIZE {
            return Err(format!(
                "Invalid header size: expected {}, got {}",
                HEADER_SIZE,
                bytes.len()
            ));
        }

        let mut magic = [0u8; 8];
        magic.copy_from_slice(&bytes[0..8]);

        let version = u16::from_le_bytes([bytes[8], bytes[9]]);

        let mut reserved = [0u8; 4086];
        reserved.copy_from_slice(&bytes[10..4096]);

        let header = Self {
            magic,
            version,
            reserved,
        };

        header.validate()?;
        Ok(header)
    }
}

impl Default for ArchiveHeader {
    fn default() -> Self {
        Self::new()
    }
}

/// Calculate 4k-aligned size for a given data size
pub fn align_to_block(size: usize) -> usize {
    ((size + BLOCK_SIZE - 1) / BLOCK_SIZE) * BLOCK_SIZE
}

/// Calculate padding needed to reach next 4k boundary
pub fn padding_needed(size: usize) -> usize {
    let aligned = align_to_block(size);
    aligned - size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_header_creation() {
        let header = ArchiveHeader::new();
        assert_eq!(&header.magic, MAGIC_BYTES);
        assert_eq!(header.version, FORMAT_VERSION);
        assert!(header.validate().is_ok());
    }

    #[test]
    fn test_header_serialization() {
        let header = ArchiveHeader::new();
        let bytes = header.to_bytes();
        assert_eq!(bytes.len(), HEADER_SIZE);

        let parsed = ArchiveHeader::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.magic, header.magic);
        assert_eq!(parsed.version, header.version);
    }

    #[test]
    fn test_invalid_magic() {
        let mut bytes = [0u8; HEADER_SIZE];
        bytes[0..8].copy_from_slice(b"INVALID!");
        let result = ArchiveHeader::from_bytes(&bytes);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid magic bytes"));
    }

    #[test]
    fn test_block_alignment() {
        assert_eq!(align_to_block(0), 0);
        assert_eq!(align_to_block(1), BLOCK_SIZE);
        assert_eq!(align_to_block(4096), BLOCK_SIZE);
        assert_eq!(align_to_block(4097), BLOCK_SIZE * 2);
        assert_eq!(align_to_block(8192), BLOCK_SIZE * 2);
    }

    #[test]
    fn test_padding_calculation() {
        assert_eq!(padding_needed(0), 0);
        assert_eq!(padding_needed(1), BLOCK_SIZE - 1);
        assert_eq!(padding_needed(4096), 0);
        assert_eq!(padding_needed(4097), BLOCK_SIZE - 1);
        assert_eq!(padding_needed(5000), BLOCK_SIZE * 2 - 5000);
    }
}
