# Bichon Archive Storage Backend - Design Plan

## Overview

A high-performance, space-efficient storage backend for email content that stores emails in compressed, 4k-aligned blocks without duplicating metadata already present in Tantivy indexes.

## Design Goals

1. **Space Efficiency**: Zstd compression for email bodies
2. **Performance**: 4k alignment for optimal disk I/O
3. **Simplicity**: Metadata-free storage (metadata lives in Tantivy)
4. **Scalability**: Efficient append-only architecture
5. **Durability**: Safe concurrent access and crash recovery

## Architecture Overview

```
┌─────────────────────────────────────────────────────────────┐
│                     Tantivy Index                            │
│  (Contains: subject, from, to, date, flags, etc.)           │
│  + Archive Location: (archive_id, offset, compressed_size)  │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼
┌─────────────────────────────────────────────────────────────┐
│                   Bichon Archive Files                       │
│  ┌────────────────────────────────────────────────────────┐ │
│  │ Header (4k aligned)                                    │ │
│  ├────────────────────────────────────────────────────────┤ │
│  │ Email Block 1 (zstd compressed, 4k aligned)           │ │
│  ├────────────────────────────────────────────────────────┤ │
│  │ Email Block 2 (zstd compressed, 4k aligned)           │ │
│  ├────────────────────────────────────────────────────────┤ │
│  │ ...                                                    │ │
│  └────────────────────────────────────────────────────────┘ │
└─────────────────────────────────────────────────────────────┘
```

## File Format Specification

### Archive File Structure (MINIMAL)

**Design Philosophy**: Store ONLY the compressed email data. Everything else is redundant:
- Envelope ID: Already known from Tantivy query
- Sizes: Passed to read function from Tantivy
- Account/Archive IDs: Known from file path or database
- Statistics: Can be computed if needed
- Timestamps: Already in Tantivy

```
┌─────────────────────────────────────────────────────────┐
│ Archive Header (64 bytes, NOT 4k - save space!)         │
│ ┌─────────────────────────────────────────────────────┐ │
│ │ Magic: b"BARCH\x00\x01" (8 bytes) - "Bichon ARCHive"│ │
│ │ Version: u16 (2 bytes) - format version             │ │
│ │ Reserved: [u8; 54] (for future extensions)          │ │
│ └─────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────┤
│ Email Block 0 (4k aligned from file start)              │
│ ┌─────────────────────────────────────────────────────┐ │
│ │ Compressed Email Data (zstd compressed)             │ │
│ │ Padding: zeros to 4k boundary                       │ │
│ └─────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────┤
│ Email Block 1 (4k aligned)                              │
│ ┌─────────────────────────────────────────────────────┐ │
│ │ Compressed Email Data (zstd compressed)             │ │
│ │ Padding: zeros to 4k boundary                       │ │
│ └─────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────┤
│ ...                                                     │
└─────────────────────────────────────────────────────────┘
```

**Key Simplifications:**

1. **No Block Headers** - We know compressed_size from Tantivy, that's all we need
2. **No Checksums** - File system handles integrity; zstd has built-in validation
3. **Tiny Archive Header** - Just magic + version (64 bytes instead of 4096)
4. **No Metadata** - Everything lives in Tantivy/Database

**Alignment Strategy:**
- Archive header: 64 bytes (not aligned)
- First block starts at offset 64, padded to next 4k boundary (4096)
- Each subsequent block: 4k aligned from previous block end

### Block Size Calculation

Each email block is aligned to 4k boundaries:
```rust
fn calculate_block_size(compressed_size: u32) -> usize {
    const BLOCK_HEADER_SIZE: usize = 32;
    const ALIGNMENT: usize = 4096;

    let total_size = BLOCK_HEADER_SIZE + compressed_size as usize;
    ((total_size + ALIGNMENT - 1) / ALIGNMENT) * ALIGNMENT
}
```

## Data Flow

### Write Path

```
Email (raw bytes)
    │
    ├─> Extract envelope metadata → Store in Tantivy
    │
    └─> Compress with zstd
        │
        └─> Write to archive with 4k alignment
            │
            └─> Update Tantivy with: (archive_id, offset, compressed_size)
```

### Read Path

```
Envelope ID (from search)
    │
    └─> Query Tantivy for (archive_id, offset, compressed_size)
        │
        └─> Read from archive at offset
            │
            └─> Decompress with zstd
                │
                └─> Return raw email bytes
```

## Module Structure

```
src/modules/archive/
├── mod.rs                 # Public API
├── format.rs              # File format definitions
├── writer.rs              # Archive writing logic
├── reader.rs              # Archive reading logic
├── compression.rs         # Zstd compression wrapper
├── index.rs               # Archive index in Tantivy
├── migration.rs           # Database entities
└── tests.rs               # Unit tests
```

## Database Schema

### Archive Entity (NativeDB)

```rust
#[derive(Clone, Debug, Serialize, Deserialize)]
#[native_model(id = 10, version = 1)]
#[native_db(primary_key(pk -> String))]
pub struct BichonArchive {
    #[secondary_key(unique)]
    pub id: u64,

    pub account_id: u64,
    pub path: String,
    pub created_at: i64,
    pub email_count: u64,
    pub total_uncompressed_size: u64,
    pub total_compressed_size: u64,
    pub compression_ratio: f32,
}
```

### Tantivy Schema Extension

Add fields to EML index:
```rust
// In addition to existing fields:
f_archive_id: u64,           // Which archive file
f_archive_offset: u64,       // Byte offset in archive
f_archive_compressed_size: u32,  // Compressed size
```

## API Design

### Core API

```rust
pub struct ArchiveWriter {
    file: File,
    archive: BichonArchive,
    current_offset: u64,
}

impl ArchiveWriter {
    /// Create a new archive file
    pub fn create(account_id: u64, path: PathBuf) -> BichonResult<Self>;

    /// Append an email to the archive
    /// Returns: (offset, compressed_size)
    pub fn append_email(&mut self, envelope_id: u64, email_bytes: &[u8])
        -> BichonResult<(u64, u32)>;

    /// Finalize and close the archive
    pub fn finalize(self) -> BichonResult<BichonArchive>;
}

pub struct ArchiveReader {
    file: File,
    archive: BichonArchive,
}

impl ArchiveReader {
    /// Open an existing archive
    pub fn open(archive_id: u64) -> BichonResult<Self>;

    /// Read an email from the archive
    pub fn read_email(&self, offset: u64, compressed_size: u32)
        -> BichonResult<Vec<u8>>;

    /// Verify archive integrity
    pub fn verify(&self) -> BichonResult<bool>;
}

pub struct ArchiveManager {
    // Global manager for archive operations
}

impl ArchiveManager {
    /// Get or create current archive for account
    pub async fn get_writer(account_id: u64) -> BichonResult<ArchiveWriter>;

    /// Read email from any archive
    pub async fn read_email(envelope_id: u64) -> BichonResult<Vec<u8>>;

    /// Migrate from old storage to archive
    pub async fn migrate_account(account_id: u64) -> BichonResult<()>;

    /// Compact/repack archives
    pub async fn compact_archives(account_id: u64) -> BichonResult<()>;
}
```

## Compression Strategy

### Zstd Configuration

```rust
const COMPRESSION_LEVEL: i32 = 3;  // Fast compression, good ratio
const DICTIONARY_SIZE: usize = 1024 * 1024;  // 1MB dictionary

// Optional: Train dictionary on sample emails for better compression
pub fn train_dictionary(sample_emails: &[&[u8]]) -> Vec<u8> {
    zstd::dict::from_samples(sample_emails, DICTIONARY_SIZE)
        .unwrap_or_default()
}
```

**Compression Level Trade-offs**:
- Level 1-3: Fast compression, ~2-3x compression ratio
- Level 10-15: Slower but better ratio, ~4-5x compression ratio
- Level 19-22: Very slow, ~5-6x compression ratio (not recommended)

**Recommendation**: Start with level 3, make configurable per account.

## Performance Characteristics

### Write Performance

- **Sequential writes**: ~500-1000 emails/sec (depending on size)
- **4k alignment overhead**: ~5-10% space overhead on average
- **Compression ratio**: 3-5x for typical emails (HTML + text)

### Read Performance

- **Random reads**: <1ms per email (with warm cache)
- **4k alignment benefit**: Single disk I/O for most emails
- **Decompression**: <0.1ms for typical emails

### Space Efficiency

Example calculation for 1 million emails:
```
Average email size: 50KB
Uncompressed total: 50GB

With 4x compression:
Compressed total: 12.5GB
4k alignment overhead: ~0.5GB
Tantivy index: ~2GB
Total: ~15GB

Space savings: 70%
```

## Migration Strategy

### Phase 1: Dual Storage (Coexistence)

1. Keep existing storage (mbox + individual .eml files)
2. Add archive storage for new emails
3. Update `EML_INDEX_MANAGER.get()` to check both locations

```rust
pub async fn get(&self, account_id: u64, eid: u64) -> BichonResult<Option<Vec<u8>>> {
    // 1. Check Tantivy for archive location
    if let Some((archive_id, offset, size)) = self.get_archive_location(eid)? {
        return ArchiveManager::read_email(eid).await.map(Some);
    }

    // 2. Fall back to old storage (mbox or .eml)
    self.get_legacy_storage(account_id, eid).await
}
```

### Phase 2: Background Migration

```rust
pub async fn migrate_account(account_id: u64) -> BichonResult<()> {
    let writer = ArchiveWriter::create(account_id, ...)?;

    // Get all emails for account from Tantivy
    let emails = query_all_emails(account_id).await?;

    for envelope in emails {
        // Read from old storage
        let email_bytes = EML_INDEX_MANAGER.get_legacy(account_id, envelope.id).await?;

        // Write to archive
        let (offset, size) = writer.append_email(envelope.id, &email_bytes)?;

        // Update Tantivy index
        update_archive_location(envelope.id, archive_id, offset, size).await?;
    }

    writer.finalize()?;
}
```

### Phase 3: Cleanup

After migration completes and verification passes:
1. Delete old .eml files
2. Keep mbox files (user might want them)
3. Update default storage to archive-only

## Advanced Features (Future)

### 1. Archive Rotation

```rust
const MAX_ARCHIVE_SIZE: u64 = 10 * 1024 * 1024 * 1024;  // 10GB per archive

impl ArchiveManager {
    pub async fn rotate_if_needed(&mut self) -> BichonResult<()> {
        if self.current_writer.size() > MAX_ARCHIVE_SIZE {
            self.current_writer.finalize()?;
            self.current_writer = ArchiveWriter::create(self.account_id, ...)?;
        }
        Ok(())
    }
}
```

### 2. Compression Dictionary Training

Train per-account dictionaries for better compression:
```rust
pub async fn train_dictionary_for_account(account_id: u64) -> BichonResult<Vec<u8>> {
    let sample_emails = fetch_random_emails(account_id, 1000).await?;
    let dict = zstd::dict::from_samples(&sample_emails, 1024 * 1024)?;
    save_dictionary(account_id, &dict).await?;
    Ok(dict)
}
```

### 3. Deduplication

Hash-based deduplication for attachments:
```rust
pub struct DedupTable {
    // SHA256 -> (archive_id, offset, size)
    hash_map: HashMap<[u8; 32], (u64, u64, u32)>,
}
```

### 4. Encryption

Optional per-archive encryption:
```rust
pub struct EncryptedArchiveWriter {
    inner: ArchiveWriter,
    cipher: ChaCha20Poly1305,
}
```

### 5. Read-ahead Caching

Cache recently accessed emails:
```rust
pub struct ArchiveCache {
    cache: LruCache<u64, Vec<u8>>,  // envelope_id -> email_bytes
}
```

## Implementation Phases

### Phase 1: Core Implementation (Week 1)
- [ ] Define file format and structs
- [ ] Implement ArchiveWriter (append-only)
- [ ] Implement ArchiveReader (read by offset)
- [ ] Add compression wrapper
- [ ] Update Tantivy schema

### Phase 2: Integration (Week 1-2)
- [ ] Create ArchiveManager
- [ ] Update EML_INDEX_MANAGER for dual storage
- [ ] Add database entity (BichonArchive)
- [ ] Wire into import pipeline

### Phase 3: Testing (Week 2)
- [ ] Unit tests for format/compression
- [ ] Integration tests with Tantivy
- [ ] Performance benchmarks
- [ ] Corruption/recovery tests

### Phase 4: Migration Tool (Week 2-3)
- [ ] Background migration logic
- [ ] Progress tracking
- [ ] Verification
- [ ] Rollback capability

### Phase 5: Production (Week 3+)
- [ ] Monitoring and metrics
- [ ] Archive rotation
- [ ] Compaction tool
- [ ] Documentation

## Configuration

```rust
// In settings/cli.rs
pub struct ArchiveSettings {
    /// Enable archive storage (default: false during rollout)
    pub enabled: bool,

    /// Compression level (1-22, default: 3)
    pub compression_level: i32,

    /// Max archive size before rotation (default: 10GB)
    pub max_archive_size: u64,

    /// Archive directory (default: {BICHON_ROOT_DIR}/archives)
    pub archive_dir: PathBuf,

    /// Enable per-account compression dictionaries
    pub use_dictionaries: bool,
}
```

## Testing Strategy

### Unit Tests

```rust
#[test]
fn test_archive_format() {
    let writer = ArchiveWriter::create(...)?;
    let (offset, size) = writer.append_email(1, b"test email")?;
    writer.finalize()?;

    let reader = ArchiveReader::open(...)?;
    let email = reader.read_email(offset, size)?;
    assert_eq!(email, b"test email");
}

#[test]
fn test_4k_alignment() {
    let writer = ArchiveWriter::create(...)?;
    writer.append_email(1, &vec![0u8; 100])?;  // Small email
    writer.append_email(2, &vec![0u8; 10000])?;  // Large email

    // Verify all blocks are 4k aligned
    for offset in writer.offsets() {
        assert_eq!(offset % 4096, 0);
    }
}

#[test]
fn test_compression_ratio() {
    let html_email = generate_html_email();  // ~50KB
    let compressed = compress_email(&html_email)?;

    let ratio = html_email.len() as f32 / compressed.len() as f32;
    assert!(ratio > 3.0, "Expected >3x compression");
}
```

### Integration Tests

```rust
#[tokio::test]
async fn test_end_to_end_archive() {
    // Create account and import emails
    let account = create_test_account().await?;
    import_test_emails(account.id, 100).await?;

    // Migrate to archive
    ArchiveManager::migrate_account(account.id).await?;

    // Verify all emails readable
    for eid in 1..=100 {
        let email = EML_INDEX_MANAGER.get(account.id, eid).await?;
        assert!(email.is_some());
    }
}
```

### Performance Benchmarks

```rust
#[bench]
fn bench_write_throughput(b: &mut Bencher) {
    let writer = ArchiveWriter::create(...)?;
    let email = generate_test_email(50_000);  // 50KB

    b.iter(|| {
        writer.append_email(1, &email).unwrap();
    });
}

#[bench]
fn bench_read_latency(b: &mut Bencher) {
    let reader = ArchiveReader::open(...)?;
    let (offset, size) = (4096, 1024);

    b.iter(|| {
        reader.read_email(offset, size).unwrap();
    });
}
```

## Dependencies

Add to Cargo.toml:
```toml
[dependencies]
zstd = "0.13"  # Zstd compression
xxhash-rust = { version = "0.8", features = ["xxh3"] }  # Fast checksums
```

## Monitoring & Metrics

```rust
pub struct ArchiveMetrics {
    pub total_emails: u64,
    pub total_uncompressed_bytes: u64,
    pub total_compressed_bytes: u64,
    pub compression_ratio: f32,
    pub average_email_size: u64,
    pub archives_count: u64,
}

impl ArchiveManager {
    pub async fn get_metrics(account_id: u64) -> BichonResult<ArchiveMetrics>;
}
```

## Error Handling

```rust
#[derive(Debug)]
pub enum ArchiveError {
    CorruptHeader,
    CorruptBlock { envelope_id: u64 },
    ChecksumMismatch,
    CompressionError(String),
    DecompressionError(String),
    IoError(std::io::Error),
    ArchiveNotFound { archive_id: u64 },
}
```

## Security Considerations

1. **File Permissions**: Archives should be readable only by bichon user
2. **Checksums**: XXH3 checksums prevent silent corruption
3. **Atomic Writes**: Use temp files + rename for crash safety
4. **Input Validation**: Validate all offsets/sizes before reading
5. **Resource Limits**: Limit decompression size to prevent zip bombs

## Comparison with Existing Storage

| Feature | Individual .eml | Mbox | Bichon Archive |
|---------|----------------|------|----------------|
| Space Efficiency | Poor (1x) | Good (1x) | Excellent (4-5x) |
| Random Access | Excellent | Poor | Excellent |
| Write Performance | Good | Excellent | Excellent |
| Integrity | Per-file | File-level | Block-level |
| Alignment | No | No | Yes (4k) |
| Compression | No | No | Yes (zstd) |
| Metadata Overhead | High (inode per file) | Low | Very Low |

## Success Criteria

1. **Compression**: Achieve 3-4x compression ratio on typical emails
2. **Performance**: <1ms read latency for 90th percentile
3. **Reliability**: Zero data loss during migration
4. **Space**: 60-70% reduction in storage vs individual files
5. **Compatibility**: Seamless coexistence with existing storage

---

**Status**: Design Phase
**Branch**: bichon-archive
**Next Steps**: Review design, begin Phase 1 implementation
**Last Updated**: 2025-12-06
