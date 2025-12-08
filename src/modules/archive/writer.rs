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

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use zstd::Encoder;

use super::format::{align_to_block, ArchiveHeader, HEADER_SIZE};

/// Writer for Bichon Archive files
///
/// Handles compression and 4k-aligned writes of email bodies.
/// All metadata (offset, size, envelope_id) is stored in Tantivy.
pub struct ArchiveWriter {
    file: File,
    current_offset: u64,
    compression_level: i32,
}

impl ArchiveWriter {
    /// Create a new archive file
    pub fn create<P: AsRef<Path>>(path: P, compression_level: i32) -> io::Result<Self> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;

        // Write header
        let header = ArchiveHeader::new();
        file.write_all(&header.to_bytes())?;
        file.sync_all()?;

        Ok(Self {
            file,
            current_offset: HEADER_SIZE as u64,
            compression_level,
        })
    }

    /// Append an email to the archive (open for append)
    pub fn open_append<P: AsRef<Path>>(path: P, compression_level: i32) -> io::Result<Self> {
        let file = OpenOptions::new()
            .write(true)
            .append(true)
            .open(&path)?;

        // Get current file size to determine offset
        let metadata = std::fs::metadata(&path)?;
        let current_offset = metadata.len();

        Ok(Self {
            file,
            current_offset,
            compression_level,
        })
    }

    /// Append a compressed email body to the archive
    ///
    /// Returns: (offset, compressed_size) for storing in Tantivy
    pub fn append_email(&mut self, email_body: &[u8]) -> io::Result<(u64, u64)> {
        let block_offset = self.current_offset;

        // Compress the email body
        let mut compressed = Vec::new();
        {
            let mut encoder = Encoder::new(&mut compressed, self.compression_level)?;
            encoder.write_all(email_body)?;
            encoder.finish()?;
        }

        let compressed_size = compressed.len();

        // Calculate 4k-aligned size
        let aligned_size = align_to_block(compressed_size);
        let padding_size = aligned_size - compressed_size;

        // Write compressed data
        self.file.write_all(&compressed)?;

        // Write padding zeros to reach 4k boundary
        if padding_size > 0 {
            let padding = vec![0u8; padding_size];
            self.file.write_all(&padding)?;
        }

        // Update current offset
        self.current_offset += aligned_size as u64;

        Ok((block_offset, compressed_size as u64))
    }

    /// Flush all writes to disk
    pub fn flush(&mut self) -> io::Result<()> {
        self.file.sync_all()
    }

    /// Get the current write offset
    pub fn current_offset(&self) -> u64 {
        self.current_offset
    }
}

impl Drop for ArchiveWriter {
    fn drop(&mut self) {
        let _ = self.file.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use tempfile::NamedTempFile;

    #[test]
    fn test_create_archive() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        let writer = ArchiveWriter::create(path, 3).unwrap();
        assert_eq!(writer.current_offset(), HEADER_SIZE as u64);

        // Verify header was written
        let mut file = File::open(path).unwrap();
        let mut header_bytes = [0u8; HEADER_SIZE];
        file.read_exact(&mut header_bytes).unwrap();

        let header = ArchiveHeader::from_bytes(&header_bytes).unwrap();
        assert!(header.validate().is_ok());
    }

    #[test]
    fn test_append_email() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        let mut writer = ArchiveWriter::create(path, 3).unwrap();

        let email_body = b"Subject: Test\r\n\r\nThis is a test email body.";
        let (offset, compressed_size) = writer.append_email(email_body).unwrap();

        assert_eq!(offset, HEADER_SIZE as u64);
        assert!(compressed_size > 0);
        assert!(compressed_size < email_body.len() as u64); // Should be compressed

        // Verify 4k alignment
        let file_size = std::fs::metadata(path).unwrap().len();
        assert_eq!(file_size % BLOCK_SIZE as u64, 0);
    }

    #[test]
    fn test_multiple_appends() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        let mut writer = ArchiveWriter::create(path, 3).unwrap();

        let email1 = b"Email 1 body";
        let email2 = b"Email 2 body with more content";
        let email3 = b"Email 3 short";

        let (offset1, size1) = writer.append_email(email1).unwrap();
        let (offset2, size2) = writer.append_email(email2).unwrap();
        let (offset3, size3) = writer.append_email(email3).unwrap();

        // Offsets should be increasing and 4k-aligned
        assert_eq!(offset1, HEADER_SIZE as u64);
        assert!(offset2 > offset1);
        assert!(offset3 > offset2);

        // All sizes should be reasonable
        assert!(size1 > 0 && size1 < email1.len() as u64 * 2);
        assert!(size2 > 0 && size2 < email2.len() as u64 * 2);
        assert!(size3 > 0 && size3 < email3.len() as u64 * 2);

        // File should be 4k-aligned
        let file_size = std::fs::metadata(path).unwrap().len();
        assert_eq!(file_size % BLOCK_SIZE as u64, 0);
    }

    #[test]
    fn test_open_append() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        // Create and write first email
        {
            let mut writer = ArchiveWriter::create(path, 3).unwrap();
            let email1 = b"First email";
            writer.append_email(email1).unwrap();
        }

        // Open for append and write second email
        {
            let mut writer = ArchiveWriter::open_append(path, 3).unwrap();
            let email2 = b"Second email";
            let (offset2, _) = writer.append_email(email2).unwrap();
            assert!(offset2 > HEADER_SIZE as u64);
        }

        // Verify file integrity
        let file_size = std::fs::metadata(path).unwrap().len();
        assert_eq!(file_size % BLOCK_SIZE as u64, 0);
        assert!(file_size > HEADER_SIZE as u64);
    }
}
