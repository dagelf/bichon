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

//! Migration utilities for converting existing storage to Bichon Archives

use crate::modules::{
    error::BichonResult,
};
use super::{ArchiveWriter, new_archive_path, ArchiveFile};

/// Archive migration statistics
#[derive(Debug, Default)]
pub struct MigrationStats {
    pub emails_migrated: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub archives_created: u64,
}

/// Archive migration configuration
pub struct MigrationConfig {
    pub compression_level: i32,
    pub max_archive_size: u64,
}

impl Default for MigrationConfig {
    fn default() -> Self {
        Self {
            compression_level: 3,
            max_archive_size: 1024 * 1024 * 1024, // 1GB default
        }
    }
}

/// Migrate emails from existing storage to archive format
pub struct ArchiveMigrator {
    config: MigrationConfig,
    stats: MigrationStats,
}

impl ArchiveMigrator {
    pub fn new(config: MigrationConfig) -> Self {
        Self {
            config,
            stats: MigrationStats::default(),
        }
    }

    /// Migrate a batch of emails to archive storage
    ///
    /// Returns: Vec of (archive_path, offset, compressed_size) for updating Tantivy
    pub async fn migrate_emails(
        &mut self,
        account_id: u64,
        emails: Vec<(String, Vec<u8>)>, // (envelope_id, email_body)
    ) -> BichonResult<Vec<(String, String, u64, u64)>> {
        let mut results = Vec::new();
        let archive_path = new_archive_path(account_id)?;
        let mut writer = ArchiveWriter::create(&archive_path, self.config.compression_level)
            .map_err(|e| crate::raise_error!(format!("Failed to create archive: {}", e), crate::modules::error::code::ErrorCode::InternalError))?;

        // Register archive in database
        let archive_path_str = archive_path.to_string_lossy().to_string();
        let mut archive_file = ArchiveFile::register(archive_path_str.clone(), account_id).await?;

        for (envelope_id, email_body) in emails {
            let body_size = email_body.len() as u64;
            let (offset, compressed_size) = writer.append_email(&email_body)
                .map_err(|e| crate::raise_error!(format!("Failed to write email: {}", e), crate::modules::error::code::ErrorCode::InternalError))?;

            results.push((envelope_id, archive_path_str.clone(), offset, compressed_size));

            self.stats.emails_migrated += 1;
            self.stats.bytes_read += body_size;
            self.stats.bytes_written += compressed_size;

            archive_file.increment_email_count().await?;
        }

        writer.flush()
            .map_err(|e| crate::raise_error!(format!("Failed to flush archive: {}", e), crate::modules::error::code::ErrorCode::InternalError))?;

        self.stats.archives_created += 1;

        Ok(results)
    }

    /// Get migration statistics
    pub fn stats(&self) -> &MigrationStats {
        &self.stats
    }

    /// Calculate compression ratio
    pub fn compression_ratio(&self) -> f64 {
        if self.stats.bytes_written == 0 {
            0.0
        } else {
            self.stats.bytes_read as f64 / self.stats.bytes_written as f64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_migrate_emails() {
        let temp_dir = TempDir::new().unwrap();
        std::env::set_var("BICHON_DATA_DIR", temp_dir.path());

        let config = MigrationConfig {
            compression_level: 3,
            max_archive_size: 1024 * 1024,
        };

        let mut migrator = ArchiveMigrator::new(config);

        let emails = vec![
            ("env1".to_string(), b"Email 1 body content".to_vec()),
            ("env2".to_string(), b"Email 2 body content".to_vec()),
            ("env3".to_string(), b"Email 3 body content".to_vec()),
        ];

        let results = migrator.migrate_emails(12345, emails).await.unwrap();

        assert_eq!(results.len(), 3);
        assert_eq!(migrator.stats().emails_migrated, 3);
        assert!(migrator.stats().bytes_read > 0);
        assert!(migrator.stats().bytes_written > 0);
        assert!(migrator.compression_ratio() > 1.0);
    }
}
