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

//! Bichon Archive Storage Backend
//!
//! Ultra-minimal compressed email storage with 4k alignment.
//! All metadata lives in Tantivy; archives contain only compressed email bodies.

pub mod format;
pub mod reader;
pub mod writer;
pub mod migration;

pub use format::{ArchiveHeader, BLOCK_SIZE, FORMAT_VERSION, HEADER_SIZE, MAGIC_BYTES};
pub use reader::ArchiveReader;
pub use writer::ArchiveWriter;

use crate::modules::error::{BichonResult, code::ErrorCode};
use crate::raise_error;
use native_db::*;
use native_model::{native_model, Model};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::{
    id,
    modules::database::{
        insert_impl, secondary_find_impl,
        manager::DB_MANAGER,
    },
};

pub type ArchiveFileModel = ArchiveFile;

/// Archive file registry - tracks archive files for each account
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[native_model(id = 10, version = 1)]
#[native_db(primary_key(pk -> String))]
pub struct ArchiveFile {
    #[secondary_key(unique)]
    pub id: u64,
    #[secondary_key(unique)]
    pub path: String,
    pub account_id: u64,
    pub created_at: i64,
    pub email_count: u64,
}

impl ArchiveFile {
    fn pk(&self) -> String {
        self.id.to_string()
    }

    pub fn new(path: String, account_id: u64) -> Self {
        Self {
            id: id!(64),
            path,
            account_id,
            created_at: chrono::Utc::now().timestamp(),
            email_count: 0,
        }
    }

    pub async fn save(&self) -> BichonResult<()> {
        insert_impl(DB_MANAGER.meta_db(), self.to_owned()).await
    }

    pub async fn find_by_path(path: &str) -> BichonResult<Option<ArchiveFileModel>> {
        secondary_find_impl(DB_MANAGER.meta_db(), ArchiveFileKey::path, path.to_string()).await
    }

    pub async fn find_by_id(id: u64) -> BichonResult<Option<ArchiveFileModel>> {
        secondary_find_impl(DB_MANAGER.meta_db(), ArchiveFileKey::id, id).await
    }

    pub async fn register(path: String, account_id: u64) -> BichonResult<ArchiveFileModel> {
        if let Some(existing) = Self::find_by_path(&path).await? {
            Ok(existing)
        } else {
            let new_archive = Self::new(path, account_id);
            new_archive.save().await?;
            Ok(new_archive)
        }
    }

    pub async fn list_by_account(account_id: u64) -> BichonResult<Vec<ArchiveFileModel>> {
        let db = DB_MANAGER.meta_db().clone();
        tokio::task::spawn_blocking(move || {
            let r = db.r_transaction()
                .map_err(|e| raise_error!(format!("{:#?}", e), ErrorCode::InternalError))?;

            let all_archives: Vec<ArchiveFileModel> = r
                .scan()
                .primary()
                .map_err(|e| raise_error!(format!("{:#?}", e), ErrorCode::InternalError))?
                .all()
                .map_err(|e| raise_error!(format!("{:#?}", e), ErrorCode::InternalError))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| raise_error!(format!("{:#?}", e), ErrorCode::InternalError))?;

            let archives: Vec<ArchiveFileModel> = all_archives
                .into_iter()
                .filter(|f| f.account_id == account_id)
                .collect();

            Ok(archives)
        })
        .await
        .map_err(|e| raise_error!(format!("{:#?}", e), ErrorCode::InternalError))?
    }

    pub async fn delete_by_id(id: u64) -> BichonResult<()> {
        use crate::modules::database::delete_impl;

        delete_impl(DB_MANAGER.meta_db(), move |rw| {
            rw.get()
                .secondary::<ArchiveFile>(ArchiveFileKey::id, id)
                .map_err(|e| raise_error!(format!("{:#?}", e), ErrorCode::InternalError))?
                .ok_or_else(|| {
                    raise_error!(
                        format!("Archive file with id {} not found", id),
                        ErrorCode::ResourceNotFound
                    )
                })
        })
        .await
        .map(|_| ())
    }

    pub async fn increment_email_count(&mut self) -> BichonResult<()> {
        self.email_count += 1;
        self.save().await
    }
}

/// Get the archive directory path for an account
pub fn get_archive_dir(account_id: u64) -> BichonResult<PathBuf> {
    use crate::modules::settings::cli::SETTINGS;
    let root = PathBuf::from(&SETTINGS.bichon_root_dir);
    let archive_dir = root.join("archives").join(account_id.to_string());

    std::fs::create_dir_all(&archive_dir)
        .map_err(|e| raise_error!(format!("Failed to create archive directory: {}", e), ErrorCode::InternalError))?;

    Ok(archive_dir)
}

/// Generate a new archive file path for an account
pub fn new_archive_path(account_id: u64) -> BichonResult<PathBuf> {
    let dir = get_archive_dir(account_id)?;
    let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let filename = format!("archive_{}.barch", timestamp);
    Ok(dir.join(filename))
}
