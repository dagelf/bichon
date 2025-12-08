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

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use zstd::stream::read::Decoder;

use super::format::{ArchiveHeader, HEADER_SIZE};

/// Reader for Bichon Archive files
///
/// Handles decompression of individual emails from specific offsets.
/// Metadata (offset, compressed_size) comes from Tantivy queries.
pub struct ArchiveReader {
    file: File,
}

impl ArchiveReader {
    /// Open an existing archive file for reading
    pub fn open<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let mut file = File::open(path)?;

        // Read and validate header
        let mut header_bytes = [0u8; HEADER_SIZE];
        file.read_exact(&mut header_bytes)?;

        let _header = ArchiveHeader::from_bytes(&header_bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        // Reset to start for subsequent reads
        file.seek(SeekFrom::Start(0))?;

        Ok(Self { file })
    }

    /// Read and decompress an email from the archive
    ///
    /// Parameters:
    /// - offset: File offset from Tantivy (where compressed data starts)
    /// - compressed_size: Size of compressed data from Tantivy
    ///
    /// Returns: Decompressed email body
    pub fn read_email(&mut self, offset: u64, compressed_size: u64) -> io::Result<Vec<u8>> {
        // Seek to the offset
        self.file.seek(SeekFrom::Start(offset))?;

        // Read the compressed data
        let mut compressed = vec![0u8; compressed_size as usize];
        self.file.read_exact(&mut compressed)?;

        // Decompress
        let mut decoder = Decoder::new(&compressed[..])?;
        let mut decompressed = Vec::new();
        decoder.read_to_end(&mut decompressed)?;

        Ok(decompressed)
    }

    /// Read multiple emails in a batch (more efficient for sequential reads)
    pub fn read_emails_batch(
        &mut self,
        emails: &[(u64, u64)],
    ) -> io::Result<Vec<Vec<u8>>> {
        let mut results = Vec::with_capacity(emails.len());

        for &(offset, compressed_size) in emails {
            let email = self.read_email(offset, compressed_size)?;
            results.push(email);
        }

        Ok(results)
    }

    /// Validate archive integrity by checking header
    pub fn validate(&mut self) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        let mut header_bytes = [0u8; HEADER_SIZE];
        self.file.read_exact(&mut header_bytes)?;

        ArchiveHeader::from_bytes(&header_bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::archive::writer::ArchiveWriter;
    use tempfile::NamedTempFile;

    #[test]
    fn test_open_and_validate() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        // Create archive
        {
            let _writer = ArchiveWriter::create(path, 3).unwrap();
        }

        // Open and validate
        let mut reader = ArchiveReader::open(path).unwrap();
        assert!(reader.validate().is_ok());
    }

    #[test]
    fn test_read_single_email() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        let original_email = b"Subject: Test\r\n\r\nThis is a test email body with some content.";

        // Write email
        let (offset, compressed_size) = {
            let mut writer = ArchiveWriter::create(path, 3).unwrap();
            writer.append_email(original_email).unwrap()
        };

        // Read email back
        let mut reader = ArchiveReader::open(path).unwrap();
        let decompressed = reader.read_email(offset, compressed_size).unwrap();

        assert_eq!(decompressed, original_email);
    }

    #[test]
    fn test_read_multiple_emails() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        let emails = vec![
            b"Email 1: Short".to_vec(),
            b"Email 2: This is a longer email with more content to compress.".to_vec(),
            b"Email 3: Another email".to_vec(),
        ];

        // Write all emails and collect metadata
        let metadata: Vec<(u64, u64)> = {
            let mut writer = ArchiveWriter::create(path, 3).unwrap();
            emails
                .iter()
                .map(|email| writer.append_email(email).unwrap())
                .collect()
        };

        // Read all emails back
        let mut reader = ArchiveReader::open(path).unwrap();
        for (i, &(offset, compressed_size)) in metadata.iter().enumerate() {
            let decompressed = reader.read_email(offset, compressed_size).unwrap();
            assert_eq!(decompressed, emails[i]);
        }
    }

    #[test]
    fn test_read_emails_batch() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        let emails = vec![
            b"Batch email 1".to_vec(),
            b"Batch email 2 with more data".to_vec(),
            b"Batch email 3".to_vec(),
        ];

        // Write emails
        let metadata: Vec<(u64, u64)> = {
            let mut writer = ArchiveWriter::create(path, 3).unwrap();
            emails
                .iter()
                .map(|email| writer.append_email(email).unwrap())
                .collect()
        };

        // Read batch
        let mut reader = ArchiveReader::open(path).unwrap();
        let decompressed_batch = reader.read_emails_batch(&metadata).unwrap();

        assert_eq!(decompressed_batch.len(), emails.len());
        for (i, decompressed) in decompressed_batch.iter().enumerate() {
            assert_eq!(decompressed, &emails[i]);
        }
    }

    #[test]
    fn test_compression_effectiveness() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        // Create a large, compressible email
        let mut large_email = b"Subject: Large Test\r\n\r\n".to_vec();
        large_email.extend(b"This is repeated content. ".repeat(1000));

        let original_size = large_email.len();

        // Write and get compressed size
        let (_offset, compressed_size) = {
            let mut writer = ArchiveWriter::create(path, 3).unwrap();
            writer.append_email(&large_email).unwrap()
        };

        // Verify compression happened
        assert!(compressed_size < original_size as u64);
        println!(
            "Compression ratio: {:.2}x ({}B -> {}B)",
            original_size as f64 / compressed_size as f64,
            original_size,
            compressed_size
        );
    }

    #[test]
    fn test_invalid_offset() {
        let temp_file = NamedTempFile::new().unwrap();
        let path = temp_file.path();

        // Create archive with one email
        {
            let mut writer = ArchiveWriter::create(path, 3).unwrap();
            writer.append_email(b"Test email").unwrap();
        }

        // Try to read from invalid offset
        let mut reader = ArchiveReader::open(path).unwrap();
        let file_size = std::fs::metadata(path).unwrap().len();
        let result = reader.read_email(file_size + 1000, 100);

        assert!(result.is_err());
    }
}
