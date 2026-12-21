mod implementation_memory;

use self::implementation_memory::{ImplementationMemory, RetrievedImplementation};
use crate::{
    config::MemoryConfig, connectors::EmbeddingClient, session::SessionLogger,
    subagents::spec_indicator::IndicatorSpec,
};
use anyhow::{Context, Result, bail};
use futures_util::TryStreamExt;
use lancedb::{
    DistanceType,
    arrow::{
        arrow_array::{
            Array, FixedSizeListArray, RecordBatch, StringArray, UInt32Array, types::Float32Type,
        },
        arrow_schema::{DataType, Field, Schema, SchemaRef},
    },
    connection::Connection,
    query::{ExecutableQuery, QueryBase, Select},
    table::Table,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const TABLE_NAME: &str = "knowledge";
const SOURCE_ROOT: &str = "src/memory/precharged";
const PIPELINE_VERSION: u32 = 1;
const MAX_SOURCE_FILE_BYTES: usize = 1_048_576;
const MAX_CHUNK_BYTES: usize = 12_000;
const MAX_EMBEDDING_BATCH_SIZE: usize = 64;
const MAX_QUERY_BYTES: usize = 12_000;
const MAX_RETRIEVED_FRAGMENTS: usize = 5;
const MAX_RETRIEVED_CONTEXT_CHARS: usize = 18_000;
// `/example` uses a minimum cosine similarity of 0.35.
const MAX_COSINE_DISTANCE: f32 = 0.65;

pub(crate) struct MemoryAdmin {
    table: Option<Table>,
    embeddings: EmbeddingClient,
    memory_config: MemoryConfig,
    source_root: PathBuf,
    retrieval_enabled: AtomicBool,
    implementation_memory: Option<ImplementationMemory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceFile {
    relative_path: String,
    content_hash: String,
    content: String,
}

struct PendingFile {
    source: SourceFile,
    chunks: Vec<String>,
}

#[derive(Debug, Clone)]
struct StoredChunk {
    content_hash: String,
    model_id: String,
    model_revision: String,
    pipeline_version: u32,
    chunk_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct KnowledgeFragment {
    pub(crate) source_path: String,
    pub(crate) content: String,
}

#[derive(Debug, Default)]
struct IndexReport {
    scanned_files: usize,
    indexed_files: usize,
    unchanged_files: usize,
    removed_files: usize,
    chunks: usize,
}

impl MemoryAdmin {
    pub(crate) async fn open(config: &MemoryConfig) -> Result<Self> {
        let embeddings = EmbeddingClient::from_env(config)?;
        let source_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(SOURCE_ROOT);
        let table = match open_knowledge_database(config).await {
            Ok(table) => {
                eprintln!(
                    "[indicator-agent] knowledge opened at {}",
                    config.database_path.display()
                );
                Some(table)
            }
            Err(error) => {
                eprintln!(
                    "[indicator-agent] knowledge unavailable; continuing without curated references: {error:#}"
                );
                None
            }
        };
        let implementation_memory = if config.implementation_memory_enabled {
            match ImplementationMemory::open(config, embeddings.clone()).await {
                Ok(memory) => {
                    eprintln!(
                        "[indicator-agent] implementation_memory opened at {}",
                        config.implementation_memory_database_path.display()
                    );
                    Some(memory)
                }
                Err(error) => {
                    eprintln!(
                        "[indicator-agent] implementation_memory unavailable; continuing without past implementations: {error:#}"
                    );
                    None
                }
            }
        } else {
            eprintln!("[indicator-agent] implementation_memory disabled by configuration");
            None
        };

        Ok(Self {
            table,
            embeddings,
            memory_config: config.clone(),
            source_root,
            retrieval_enabled: AtomicBool::new(true),
            implementation_memory,
        })
    }

    /// Retrieves a previously validated implementation without reading or
    /// writing the separate curated `knowledge` store.
    pub(crate) async fn retrieve_implementation(
        &self,
        spec: &IndicatorSpec,
        session: &SessionLogger,
    ) -> Result<Option<RetrievedImplementation>> {
        let Some(memory) = &self.implementation_memory else {
            session.record(
                "memory_admin/implementation_memory/retrieval",
                "skipped",
                None,
                None,
                Some(if self.memory_config.implementation_memory_enabled {
                    "reason=implementation_memory_unavailable".to_owned()
                } else {
                    "reason=implementation_memory_disabled".to_owned()
                }),
                None,
                None,
            );
            return Ok(None);
        };
        memory.retrieve(spec, session).await
    }

    /// Promotes artifacts to experience memory. Callers invoke this only after
    /// validation and output persistence have both succeeded.
    pub(crate) async fn store_successful_implementation(
        &self,
        spec: &IndicatorSpec,
        source: &str,
        tests: &str,
        session: &SessionLogger,
    ) -> Result<()> {
        let Some(memory) = &self.implementation_memory else {
            if !self.memory_config.implementation_memory_enabled {
                session.record(
                    "memory_admin/implementation_memory/store",
                    "skipped",
                    None,
                    None,
                    Some("reason=implementation_memory_disabled".to_owned()),
                    None,
                    None,
                );
                return Ok(());
            }
            bail!("implementation_memory is unavailable");
        };
        memory.store_success(spec, source, tests, session).await
    }

    /// Incrementally synchronizes the curated TypeScript sources into LanceDB.
    ///
    /// A failed sync disables retrieval for this run, preventing stale source
    /// from being injected into generation prompts. The next process startup
    /// retries the failed work.
    pub(crate) async fn index_precharged(&self, session: &SessionLogger) -> Result<()> {
        if self.table.is_none() {
            self.retrieval_enabled.store(false, Ordering::Release);
            session.record(
                "memory_admin/index",
                "skipped",
                None,
                None,
                Some("reason=knowledge_unavailable".to_owned()),
                None,
                None,
            );
            return Ok(());
        }
        let started = Instant::now();
        session.record(
            "memory_admin/index",
            "started",
            None,
            None,
            Some(format!("source_root={}", self.source_root.display())),
            None,
            None,
        );
        eprintln!(
            "[indicator-agent] memory_admin scanning {}",
            self.source_root.display()
        );

        let result = self.index_precharged_inner(session).await;
        match result {
            Ok(report) => {
                self.retrieval_enabled.store(true, Ordering::Release);
                let details = format!(
                    "scanned={}, indexed={}, unchanged={}, removed={}, chunks={}, model={}",
                    report.scanned_files,
                    report.indexed_files,
                    report.unchanged_files,
                    report.removed_files,
                    report.chunks,
                    self.embeddings.model_id()
                );
                eprintln!("[indicator-agent] memory_admin sync completed ({details})");
                session.record(
                    "memory_admin/index",
                    "completed",
                    None,
                    Some(started.elapsed()),
                    Some(details),
                    None,
                    None,
                );
                Ok(())
            }
            Err(error) => {
                self.retrieval_enabled.store(false, Ordering::Release);
                eprintln!(
                    "[indicator-agent] memory_admin sync failed; retrieval disabled for this run: {error:#}"
                );
                session.record(
                    "memory_admin/index",
                    "failed",
                    None,
                    Some(started.elapsed()),
                    None,
                    None,
                    Some(format!("{error:#}")),
                );
                Err(error)
            }
        }
    }

    async fn index_precharged_inner(&self, session: &SessionLogger) -> Result<IndexReport> {
        let scan_started = Instant::now();
        session.record(
            "memory_admin/index/scan",
            "started",
            None,
            None,
            Some(format!("source_root={}", self.source_root.display())),
            None,
            None,
        );
        let files = match scan_source_files(&self.source_root) {
            Ok(files) => files,
            Err(error) => {
                session.record(
                    "memory_admin/index/scan",
                    "failed",
                    None,
                    Some(scan_started.elapsed()),
                    None,
                    None,
                    Some(format!("{error:#}")),
                );
                return Err(error);
            }
        };
        session.record(
            "memory_admin/index/scan",
            "completed",
            None,
            Some(scan_started.elapsed()),
            Some(format!("files={}", files.len())),
            None,
            None,
        );
        let mut existing = self.load_existing_chunks().await?;
        let mut report = IndexReport {
            scanned_files: files.len(),
            ..IndexReport::default()
        };
        let current_paths: HashSet<_> = files.keys().cloned().collect();
        let mut pending_files = Vec::new();
        let mut pending_chunk_count = 0usize;

        for file in files.values() {
            let chunks = chunk_source(&file.content);
            let stored_chunks = existing.remove(&file.relative_path).unwrap_or_default();
            if source_is_current(
                &stored_chunks,
                &file.content_hash,
                self.embeddings.model_id(),
                self.embeddings.model_revision(),
                chunks.len(),
            ) {
                report.unchanged_files += 1;
                session.record(
                    "memory_admin/index/file",
                    "unchanged",
                    None,
                    None,
                    Some(format!(
                        "path={}, sha256={}, fragments={}",
                        file.relative_path,
                        file.content_hash,
                        chunks.len()
                    )),
                    None,
                    None,
                );
                continue;
            }

            if chunks.is_empty() {
                if !stored_chunks.is_empty() {
                    self.delete_source(&file.relative_path).await?;
                }
                session.record(
                    "memory_admin/index/file",
                    "empty",
                    None,
                    None,
                    Some(format!(
                        "path={}, sha256={}, removed_previous_fragments={}",
                        file.relative_path,
                        file.content_hash,
                        stored_chunks.len()
                    )),
                    None,
                    None,
                );
                continue;
            }

            if pending_chunk_count > 0
                && pending_chunk_count + chunks.len() > MAX_EMBEDDING_BATCH_SIZE
            {
                self.index_file_batch(std::mem::take(&mut pending_files), &mut report, session)
                    .await?;
                pending_chunk_count = 0;
            }
            pending_chunk_count += chunks.len();
            pending_files.push(PendingFile {
                source: file.clone(),
                chunks,
            });
            if pending_chunk_count >= MAX_EMBEDDING_BATCH_SIZE {
                self.index_file_batch(std::mem::take(&mut pending_files), &mut report, session)
                    .await?;
                pending_chunk_count = 0;
            }
        }
        if !pending_files.is_empty() {
            self.index_file_batch(pending_files, &mut report, session)
                .await?;
        }

        // Remove deleted source files and rows from old embedding revisions
        // only after every current file has been indexed successfully.
        let mut stale_paths: HashSet<String> = existing.into_keys().collect();
        stale_paths.extend(
            self.existing_source_paths()
                .await?
                .into_iter()
                .filter(|path| !current_paths.contains(path)),
        );
        for path in stale_paths {
            if !current_paths.contains(&path) {
                self.delete_source(&path).await?;
                report.removed_files += 1;
                session.record(
                    "memory_admin/index/file",
                    "removed",
                    None,
                    None,
                    Some(format!("path={path}, reason=source_deleted")),
                    None,
                    None,
                );
            }
        }

        let stale_model_filter = format!(
            "model_id != {} OR model_revision != {} OR pipeline_version != {}",
            sql_string(self.embeddings.model_id()),
            sql_string(self.embeddings.model_revision()),
            PIPELINE_VERSION
        );
        let cleanup_started = Instant::now();
        session.record(
            "memory_admin/index/cleanup",
            "started",
            None,
            None,
            Some("removing obsolete model and pipeline rows".to_owned()),
            None,
            None,
        );
        self.knowledge_table()?
            .delete(stale_model_filter.as_str())
            .await
            .context("could not remove vectors from obsolete models/revisions")?;
        session.record(
            "memory_admin/index/cleanup",
            "completed",
            None,
            Some(cleanup_started.elapsed()),
            Some("obsolete model and pipeline rows removed".to_owned()),
            None,
            None,
        );

        Ok(report)
    }

    async fn index_file_batch(
        &self,
        files: Vec<PendingFile>,
        report: &mut IndexReport,
        session: &SessionLogger,
    ) -> Result<()> {
        let file_count = files.len();
        let embedding_inputs = files
            .iter()
            .flat_map(|file| {
                file.chunks.iter().enumerate().map(|(index, chunk)| {
                    format!(
                        "Curated TypeScript implementation: {}\nFragment: {}\n\n{}",
                        file.source.relative_path, index, chunk
                    )
                })
            })
            .collect::<Vec<_>>();
        let batch_started = Instant::now();
        session.record(
            "memory_admin/index/batch",
            "started",
            None,
            None,
            Some(format!(
                "files={}, fragments={}",
                file_count,
                embedding_inputs.len()
            )),
            None,
            None,
        );
        let vectors = self
            .embed_in_batches(&embedding_inputs, session, "index")
            .await?;
        if vectors.len() != embedding_inputs.len() {
            bail!(
                "embedding count mismatch: got {}, expected {}",
                vectors.len(),
                embedding_inputs.len()
            );
        }

        let mut vector_offset = 0;
        for file in files {
            let vector_end = vector_offset + file.chunks.len();
            let file_vectors = &vectors[vector_offset..vector_end];

            // Embedding finishes before the prior rows are removed. A provider
            // failure therefore leaves the previous index intact.
            self.delete_source(&file.source.relative_path).await?;
            let batch = build_record_batch(
                &file.source.relative_path,
                &file.source.content_hash,
                self.embeddings.model_id(),
                self.embeddings.model_revision(),
                &file.chunks,
                file_vectors,
                self.memory_config.embedding_dimensions,
            )?;
            self.knowledge_table()?
                .add(batch)
                .execute()
                .await
                .with_context(|| format!("could not index {}", file.source.relative_path))?;
            report.indexed_files += 1;
            report.chunks += file.chunks.len();
            eprintln!(
                "[indicator-agent] memory_admin indexed {} ({} fragment(s))",
                file.source.relative_path,
                file.chunks.len()
            );
            session.record(
                "memory_admin/index/file",
                "indexed",
                None,
                None,
                Some(format!(
                    "path={}, sha256={}, fragments={}",
                    file.source.relative_path,
                    file.source.content_hash,
                    file.chunks.len()
                )),
                None,
                None,
            );
            vector_offset = vector_end;
        }
        session.record(
            "memory_admin/index/batch",
            "completed",
            None,
            Some(batch_started.elapsed()),
            Some(format!(
                "files={}, fragments={}",
                file_count,
                embedding_inputs.len()
            )),
            None,
            None,
        );
        Ok(())
    }

    pub(crate) async fn retrieve_for_spec(
        &self,
        spec: &IndicatorSpec,
        session: &SessionLogger,
    ) -> Result<Vec<KnowledgeFragment>> {
        let started = Instant::now();
        session.record(
            "memory_admin/retrieval",
            "started",
            None,
            None,
            Some(format!("indicator={}", spec.name)),
            None,
            None,
        );
        let result = self.retrieve_for_spec_inner(spec, session).await;
        match result {
            Ok(fragments) => {
                let sources = fragments
                    .iter()
                    .map(|fragment| fragment.source_path.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                session.record(
                    "memory_admin/retrieval",
                    "completed",
                    None,
                    Some(started.elapsed()),
                    Some(format!(
                        "indicator={}, fragments={}, sources={}",
                        spec.name,
                        fragments.len(),
                        sources
                    )),
                    None,
                    None,
                );
                Ok(fragments)
            }
            Err(error) => {
                session.record(
                    "memory_admin/retrieval",
                    "failed",
                    None,
                    Some(started.elapsed()),
                    Some(format!("indicator={}", spec.name)),
                    None,
                    Some(format!("{error:#}")),
                );
                Err(error)
            }
        }
    }

    async fn retrieve_for_spec_inner(
        &self,
        spec: &IndicatorSpec,
        session: &SessionLogger,
    ) -> Result<Vec<KnowledgeFragment>> {
        if !self.retrieval_enabled.load(Ordering::Acquire) {
            session.record(
                "memory_admin/retrieval",
                "skipped",
                None,
                None,
                Some("reason=indexing_failed_this_run".to_owned()),
                None,
                None,
            );
            return Ok(Vec::new());
        }
        if self
            .knowledge_table()?
            .count_rows(None)
            .await
            .context("could not query the number of knowledge rows")?
            == 0
        {
            session.record(
                "memory_admin/retrieval",
                "skipped",
                None,
                None,
                Some("reason=knowledge_index_empty".to_owned()),
                None,
                None,
            );
            return Ok(Vec::new());
        }

        let query_text = bounded_query(spec);
        let mut query_vectors = self
            .embed_in_batches(&[query_text], session, "query")
            .await?;
        let query_vector = query_vectors
            .pop()
            .context("the provider did not return the search embedding")?;
        let filter = format!(
            "model_id = {} AND model_revision = {} AND pipeline_version = {}",
            sql_string(self.embeddings.model_id()),
            sql_string(self.embeddings.model_revision()),
            PIPELINE_VERSION
        );
        let query = self
            .knowledge_table()?
            .query()
            .nearest_to(query_vector.as_slice())?
            .distance_type(DistanceType::Cosine)
            .distance_range(None, Some(MAX_COSINE_DISTANCE))
            .only_if(filter)
            .limit(MAX_RETRIEVED_FRAGMENTS * 2)
            .select(Select::columns(&["source_path", "chunk_index", "content"]));
        let search_started = Instant::now();
        session.record(
            "memory_admin/retrieval/search",
            "started",
            None,
            None,
            Some(format!("indicator={}", spec.name)),
            None,
            None,
        );
        let batches = query
            .execute()
            .await
            .context("LanceDB vector search failed")?
            .try_collect::<Vec<_>>()
            .await
            .context("could not read LanceDB results")?;

        let mut results = Vec::new();
        let mut seen = HashSet::new();
        let mut total_chars = 0usize;
        for batch in batches {
            let paths = string_column(&batch, "source_path")?;
            let indices = batch
                .column_by_name("chunk_index")
                .and_then(|column| column.as_any().downcast_ref::<UInt32Array>())
                .context("LanceDB returned an invalid chunk_index column")?;
            let contents = string_column(&batch, "content")?;
            for row in 0..batch.num_rows() {
                let source_path = paths.value(row).to_owned();
                let chunk_index = indices.value(row);
                if !seen.insert((source_path.clone(), chunk_index)) {
                    continue;
                }
                let content = contents.value(row);
                let available_chars = MAX_RETRIEVED_CONTEXT_CHARS.saturating_sub(total_chars);
                if available_chars == 0 {
                    break;
                }
                let bounded_content = content.chars().take(available_chars).collect::<String>();
                total_chars += bounded_content.chars().count();
                results.push(KnowledgeFragment {
                    source_path,
                    content: bounded_content,
                });
                if results.len() >= MAX_RETRIEVED_FRAGMENTS
                    || total_chars >= MAX_RETRIEVED_CONTEXT_CHARS
                {
                    break;
                }
            }
            if results.len() >= MAX_RETRIEVED_FRAGMENTS
                || total_chars >= MAX_RETRIEVED_CONTEXT_CHARS
            {
                break;
            }
        }
        session.record(
            "memory_admin/retrieval/search",
            "completed",
            None,
            Some(search_started.elapsed()),
            Some(format!("fragments={}", results.len())),
            None,
            None,
        );
        Ok(results)
    }

    async fn load_existing_chunks(&self) -> Result<HashMap<String, Vec<StoredChunk>>> {
        let batches = self
            .knowledge_table()?
            .query()
            .select(Select::columns(&[
                "source_path",
                "source_sha256",
                "model_id",
                "model_revision",
                "pipeline_version",
                "chunk_index",
            ]))
            .execute()
            .await
            .context("could not read stored hashes from LanceDB")?
            .try_collect::<Vec<_>>()
            .await
            .context("no se pudieron decodificar los hashes de LanceDB")?;

        let mut records: HashMap<String, Vec<StoredChunk>> = HashMap::new();
        for batch in batches {
            let paths = string_column(&batch, "source_path")?;
            let hashes = string_column(&batch, "source_sha256")?;
            let model_ids = string_column(&batch, "model_id")?;
            let revisions = string_column(&batch, "model_revision")?;
            let versions = batch
                .column_by_name("pipeline_version")
                .and_then(|column| column.as_any().downcast_ref::<UInt32Array>())
                .context("LanceDB returned an invalid pipeline_version column")?;
            let indices = batch
                .column_by_name("chunk_index")
                .and_then(|column| column.as_any().downcast_ref::<UInt32Array>())
                .context("LanceDB returned an invalid chunk_index column")?;

            for row in 0..batch.num_rows() {
                records
                    .entry(paths.value(row).to_owned())
                    .or_default()
                    .push(StoredChunk {
                        content_hash: hashes.value(row).to_owned(),
                        model_id: model_ids.value(row).to_owned(),
                        model_revision: revisions.value(row).to_owned(),
                        pipeline_version: versions.value(row),
                        chunk_index: indices.value(row),
                    });
            }
        }
        Ok(records)
    }

    async fn existing_source_paths(&self) -> Result<HashSet<String>> {
        let batches = self
            .knowledge_table()?
            .query()
            .select(Select::columns(&["source_path"]))
            .execute()
            .await
            .context("could not read knowledge paths")?
            .try_collect::<Vec<_>>()
            .await
            .context("could not decode knowledge paths")?;
        let mut paths = HashSet::new();
        for batch in batches {
            for path in string_column(&batch, "source_path")?.iter().flatten() {
                paths.insert(path.to_owned());
            }
        }
        Ok(paths)
    }

    async fn delete_source(&self, source_path: &str) -> Result<()> {
        let predicate = format!("source_path = {}", sql_string(source_path));
        self.knowledge_table()?
            .delete(predicate.as_str())
            .await
            .with_context(|| format!("could not remove {source_path} from the index"))?;
        Ok(())
    }

    fn knowledge_table(&self) -> Result<&Table> {
        self.table
            .as_ref()
            .context("the knowledge database is unavailable")
    }
}

impl MemoryAdmin {
    async fn embed_in_batches(
        &self,
        inputs: &[String],
        session: &SessionLogger,
        purpose: &str,
    ) -> Result<Vec<Vec<f32>>> {
        let mut output = Vec::with_capacity(inputs.len());
        let batches = inputs.len().div_ceil(MAX_EMBEDDING_BATCH_SIZE);
        for (index, batch) in inputs.chunks(MAX_EMBEDDING_BATCH_SIZE).enumerate() {
            output.extend(
                self.embed(batch, session, purpose, index + 1, batches)
                    .await?,
            );
        }
        Ok(output)
    }

    async fn embed(
        &self,
        inputs: &[String],
        session: &SessionLogger,
        purpose: &str,
        batch_index: usize,
        batch_count: usize,
    ) -> Result<Vec<Vec<f32>>> {
        let started = Instant::now();
        let details = format!(
            "purpose={purpose}, batch={batch_index}/{batch_count}, inputs={}, model={}",
            inputs.len(),
            self.embeddings.model_id()
        );
        session.record(
            "memory_admin/embedding",
            "started",
            None,
            None,
            Some(details.clone()),
            None,
            None,
        );
        let result = self.embed_inner(inputs).await;
        match result {
            Ok(vectors) => {
                session.record(
                    "memory_admin/embedding",
                    "completed",
                    None,
                    Some(started.elapsed()),
                    Some(format!("{details}, vectors={}", vectors.len())),
                    None,
                    None,
                );
                Ok(vectors)
            }
            Err(error) => {
                session.record(
                    "memory_admin/embedding",
                    "failed",
                    None,
                    Some(started.elapsed()),
                    Some(details),
                    None,
                    Some(format!("{error:#}")),
                );
                Err(error)
            }
        }
    }

    async fn embed_inner(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        eprintln!(
            "[indicator-agent] memory_admin requesting {} embedding(s) (model={})",
            inputs.len(),
            self.embeddings.model_id()
        );
        self.embeddings.embed(inputs).await
    }
}

async fn open_knowledge_database(config: &MemoryConfig) -> Result<Table> {
    if let Some(parent) = config.database_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("could not create directory {}", parent.display()))?;
    }
    let connection = lancedb::connect(&config.database_path.to_string_lossy())
        .execute()
        .await
        .with_context(|| {
            format!(
                "could not open LanceDB at {}",
                config.database_path.display()
            )
        })?;
    open_or_create_table(&connection, config.embedding_dimensions).await
}

async fn open_or_create_table(connection: &Connection, dimensions: usize) -> Result<Table> {
    let names = connection
        .table_names()
        .execute()
        .await
        .context("could not list LanceDB tables")?;
    if names.iter().any(|name| name == TABLE_NAME) {
        let table = connection
            .open_table(TABLE_NAME)
            .execute()
            .await
            .context("could not open the LanceDB knowledge table")?;
        let schema = table
            .schema()
            .await
            .context("could not read the knowledge schema")?;
        if vector_dimensions(&schema) != Some(dimensions as i32) {
            connection
                .drop_table(TABLE_NAME, &[])
                .await
                .context("could not recreate knowledge for the new dimensions")?;
            return create_knowledge_table(connection, dimensions).await;
        }
        Ok(table)
    } else {
        create_knowledge_table(connection, dimensions).await
    }
}

async fn create_knowledge_table(connection: &Connection, dimensions: usize) -> Result<Table> {
    connection
        .create_empty_table(TABLE_NAME, knowledge_schema(dimensions))
        .execute()
        .await
        .context("could not create the LanceDB knowledge table")
}

fn knowledge_schema(dimensions: usize) -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new("id", DataType::Utf8, false),
        Field::new("source_path", DataType::Utf8, false),
        Field::new("source_sha256", DataType::Utf8, false),
        Field::new("model_id", DataType::Utf8, false),
        Field::new("model_revision", DataType::Utf8, false),
        Field::new("pipeline_version", DataType::UInt32, false),
        Field::new("chunk_index", DataType::UInt32, false),
        Field::new("content", DataType::Utf8, false),
        Field::new(
            "vector",
            DataType::FixedSizeList(
                Arc::new(Field::new("item", DataType::Float32, true)),
                dimensions as i32,
            ),
            false,
        ),
    ]))
}

fn vector_dimensions(schema: &Schema) -> Option<i32> {
    match schema.field_with_name("vector").ok()?.data_type() {
        DataType::FixedSizeList(_, dimensions) => Some(*dimensions),
        _ => None,
    }
}

fn scan_source_files(root: &Path) -> Result<BTreeMap<String, SourceFile>> {
    if !root.is_dir() {
        bail!("curated directory does not exist: {}", root.display());
    }
    let mut paths = Vec::new();
    collect_typescript_paths(root, &mut paths)?;
    paths.sort();

    let mut files = BTreeMap::new();
    for path in paths {
        let metadata = fs::metadata(&path)
            .with_context(|| format!("could not read metadata for {}", path.display()))?;
        if metadata.len() > MAX_SOURCE_FILE_BYTES as u64 {
            bail!(
                "curated file {} exceeds {} bytes",
                path.display(),
                MAX_SOURCE_FILE_BYTES
            );
        }
        let bytes = fs::read(&path)
            .with_context(|| format!("could not read curated file {}", path.display()))?;
        let content = String::from_utf8(bytes.clone())
            .with_context(|| format!("curated file {} is not UTF-8", path.display()))?;
        let relative_path = path
            .strip_prefix(root)
            .with_context(|| format!("path is outside the curated directory: {}", path.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        let content_hash = format!("{:x}", Sha256::digest(&bytes));
        files.insert(
            relative_path.clone(),
            SourceFile {
                relative_path,
                content_hash,
                content,
            },
        );
    }
    Ok(files)
}

fn collect_typescript_paths(directory: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries = fs::read_dir(directory)
        .with_context(|| format!("could not traverse {}", directory.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("could not list {}", directory.display()))?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let file_type = entry
            .file_type()
            .with_context(|| format!("could not inspect {}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_typescript_paths(&entry.path(), paths)?;
        } else if file_type.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "ts")
        {
            paths.push(entry.path());
        }
    }
    Ok(())
}

fn chunk_source(content: &str) -> Vec<String> {
    if content.trim().is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < content.len() {
        let mut end = (start + MAX_CHUNK_BYTES).min(content.len());
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        if end < content.len()
            && let Some(newline) = content[start..end].rfind('\n')
        {
            let line_end = start + newline + 1;
            if line_end > start + MAX_CHUNK_BYTES / 2 {
                end = line_end;
            }
        }
        if end == start {
            // A UTF-8 scalar may be up to four bytes; the limit is much larger.
            end = content[start..]
                .char_indices()
                .nth(MAX_CHUNK_BYTES / 4)
                .map_or(content.len(), |(offset, _)| start + offset);
        }
        chunks.push(content[start..end].to_owned());
        start = end;
    }
    chunks
}

fn source_is_current(
    stored: &[StoredChunk],
    content_hash: &str,
    model_id: &str,
    model_revision: &str,
    expected_chunk_count: usize,
) -> bool {
    if expected_chunk_count == 0 {
        return stored.is_empty();
    }
    if stored.len() != expected_chunk_count {
        return false;
    }
    let mut indexes = stored
        .iter()
        .map(|record| {
            record.content_hash == content_hash
                && record.model_id == model_id
                && record.model_revision == model_revision
                && record.pipeline_version == PIPELINE_VERSION
        })
        .zip(stored.iter().map(|record| record.chunk_index))
        .collect::<Vec<_>>();
    if indexes
        .iter()
        .any(|(metadata_matches, _)| !metadata_matches)
    {
        return false;
    }
    indexes.sort_by_key(|(_, index)| *index);
    indexes
        .iter()
        .enumerate()
        .all(|(expected, (_, actual))| *actual == expected as u32)
}

fn build_record_batch(
    source_path: &str,
    content_hash: &str,
    model_id: &str,
    model_revision: &str,
    chunks: &[String],
    vectors: &[Vec<f32>],
    dimensions: usize,
) -> Result<RecordBatch> {
    if chunks.len() != vectors.len() || vectors.iter().any(|vector| vector.len() != dimensions) {
        bail!("content and vectors do not match");
    }

    let count = chunks.len();
    let ids = (0..count)
        .map(|index| format!("{source_path}#{content_hash}#{index}"))
        .collect::<Vec<_>>();
    let paths = vec![source_path.to_owned(); count];
    let hashes = vec![content_hash.to_owned(); count];
    let models = vec![model_id.to_owned(); count];
    let revisions = vec![model_revision.to_owned(); count];
    let versions = vec![PIPELINE_VERSION; count];
    let indices = (0..count).map(|index| index as u32).collect::<Vec<_>>();
    let vector_values = vectors
        .iter()
        .map(|vector| Some(vector.iter().copied().map(Some).collect::<Vec<_>>()))
        .collect::<Vec<_>>();
    let vector_array = FixedSizeListArray::from_iter_primitive::<Float32Type, _, _>(
        vector_values,
        dimensions as i32,
    );
    RecordBatch::try_new(
        knowledge_schema(dimensions),
        vec![
            Arc::new(string_array(&ids)),
            Arc::new(string_array(&paths)),
            Arc::new(string_array(&hashes)),
            Arc::new(string_array(&models)),
            Arc::new(string_array(&revisions)),
            Arc::new(UInt32Array::from(versions)),
            Arc::new(UInt32Array::from(indices)),
            Arc::new(string_array(chunks)),
            Arc::new(vector_array),
        ],
    )
    .context("could not build the Arrow batch for LanceDB")
}

fn string_array(values: &[String]) -> StringArray {
    StringArray::from_iter_values(values.iter().map(String::as_str))
}

fn string_column<'a>(batch: &'a RecordBatch, name: &str) -> Result<&'a StringArray> {
    batch
        .column_by_name(name)
        .and_then(|column| column.as_any().downcast_ref::<StringArray>())
        .with_context(|| format!("LanceDB returned an invalid {name} column"))
}

fn bounded_query(spec: &IndicatorSpec) -> String {
    let inputs = spec
        .inputs
        .iter()
        .map(|input| format!("{}: {}", input.field, input.description))
        .collect::<Vec<_>>()
        .join("; ");
    let parameters = spec
        .parameters
        .iter()
        .map(|parameter| {
            format!(
                "{} ({}, default {})",
                parameter.name, parameter.parameter_type, parameter.default
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let query = format!(
        "Indicator: {}\nSummary: {}\nInputs: {}\nParameters: {}\nAlgorithm: {}\nEdge cases: {}",
        spec.name,
        spec.summary,
        inputs,
        parameters,
        spec.algorithm.join("; "),
        spec.edge_cases.join("; ")
    );
    truncate_to_bytes(&query, MAX_QUERY_BYTES)
}

fn truncate_to_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn chunking_respects_embedding_byte_limit_and_utf8_boundaries() {
        let input = format!("{}\n{}\n", "á".repeat(8_000), "b".repeat(8_000));
        let chunks = chunk_source(&input);

        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|chunk| chunk.len() <= MAX_CHUNK_BYTES));
        assert_eq!(input, chunks.concat());
    }

    #[test]
    fn source_is_current_only_when_each_hash_model_and_chunk_matches() {
        let stored = vec![
            StoredChunk {
                content_hash: "hash".to_owned(),
                model_id: "qwen3-embedding-8b".to_owned(),
                model_revision: "opencode-current".to_owned(),
                pipeline_version: PIPELINE_VERSION,
                chunk_index: 0,
            },
            StoredChunk {
                content_hash: "hash".to_owned(),
                model_id: "qwen3-embedding-8b".to_owned(),
                model_revision: "opencode-current".to_owned(),
                pipeline_version: PIPELINE_VERSION,
                chunk_index: 1,
            },
        ];

        assert!(source_is_current(
            &stored,
            "hash",
            "qwen3-embedding-8b",
            "opencode-current",
            2
        ));
        assert!(!source_is_current(
            &stored,
            "changed",
            "qwen3-embedding-8b",
            "opencode-current",
            2
        ));
        assert!(!source_is_current(
            &stored,
            "hash",
            "other-model",
            "opencode-current",
            2
        ));
    }

    #[test]
    fn query_is_bounded_and_contains_indicator_specification() {
        let mut spec = test_spec();
        assert!(bounded_query(&spec).contains("Indicator: RelativeStrengthIndex"));
        spec.summary = "á".repeat(MAX_QUERY_BYTES);
        assert!(bounded_query(&spec).len() <= MAX_QUERY_BYTES);
    }

    #[test]
    fn sql_literals_escape_single_quotes() {
        assert_eq!(sql_string("ta-lib/rsi's"), "'ta-lib/rsi''s'");
    }

    #[tokio::test]
    async fn disabled_implementation_memory_skips_retrieval_and_storage() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = MemoryConfig {
            embedding_endpoint: "http://localhost".to_owned(),
            embedding_model_id: "test-model".to_owned(),
            embedding_model_revision: "test-revision".to_owned(),
            embedding_dimensions: 3,
            embedding_timeout_seconds: 1,
            database_path: root.path().join("knowledge.lancedb"),
            implementation_memory_database_path: root.path().join("implementation_memory.lancedb"),
            implementation_memory_enabled: false,
        };
        let embeddings = EmbeddingClient::new(config.clone(), "test-api-key".to_owned())?;
        let admin = MemoryAdmin {
            table: None,
            embeddings,
            memory_config: config.clone(),
            source_root: root.path().to_owned(),
            retrieval_enabled: AtomicBool::new(true),
            implementation_memory: None,
        };
        let session = SessionLogger::new();

        assert!(
            admin
                .retrieve_implementation(&test_spec(), &session)
                .await?
                .is_none()
        );
        admin
            .store_successful_implementation(&test_spec(), "source", "tests", &session)
            .await?;
        assert!(!config.implementation_memory_database_path.exists());

        Ok(())
    }

    #[test]
    fn scan_hashes_recursive_typescript_sources_but_ignores_package_metadata() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("talib").join("rsi");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("index.ts"), "export const period = 14;\n").unwrap();
        fs::write(nested.join("package.json"), r#"{"name":"rsi"}"#).unwrap();

        let files = scan_source_files(root.path()).unwrap();

        assert_eq!(files.len(), 1);
        let file = files.get("talib/rsi/index.ts").unwrap();
        assert_eq!(file.content, "export const period = 14;\n");
        assert_eq!(
            file.content_hash,
            format!("{:x}", Sha256::digest(file.content.as_bytes()))
        );
    }

    #[tokio::test]
    async fn lance_persists_and_searches_nearest_cosine_fragments() -> Result<()> {
        let root = tempfile::tempdir()?;
        let connection = lancedb::connect(&root.path().to_string_lossy())
            .execute()
            .await?;
        let table = open_or_create_table(&connection, 3).await?;

        let chunks = vec!["Relative strength implementation".to_owned()];
        let batch = build_record_batch(
            "talib/rsi/index.ts",
            "sha256-rsi",
            "test-model",
            "test-revision",
            &chunks,
            &[vec![1.0, 0.0, 0.0]],
            3,
        )?;
        table.add(batch).execute().await?;
        let other_batch = build_record_batch(
            "talib/ema/index.ts",
            "sha256-ema",
            "test-model",
            "test-revision",
            &["Exponential moving average implementation".to_owned()],
            &[vec![0.0, 1.0, 0.0]],
            3,
        )?;
        table.add(other_batch).execute().await?;

        let batches = table
            .query()
            .nearest_to(&[1.0_f32, 0.0, 0.0][..])?
            .distance_type(DistanceType::Cosine)
            .only_if("model_id = 'test-model'")
            .limit(1)
            .select(Select::columns(&["source_path", "content"]))
            .execute()
            .await?
            .try_collect::<Vec<_>>()
            .await?;
        let result = batches.first().context("LanceDB returned no results")?;
        assert_eq!(
            string_column(result, "source_path")?.value(0),
            "talib/rsi/index.ts"
        );
        assert_eq!(
            string_column(result, "content")?.value(0),
            "Relative strength implementation"
        );
        Ok(())
    }

    #[tokio::test]
    async fn startup_indexing_is_incremental_and_retrieval_uses_lancedb() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source_root = root.path().join("precharged");
        fs::create_dir_all(&source_root)?;
        fs::write(
            source_root.join("rsi.ts"),
            "export const rsi = 'relative strength index';\n",
        )?;
        fs::write(
            source_root.join("ema.ts"),
            "export const ema = 'exponential moving average';\n",
        )?;

        let (endpoint, server) = start_embedding_server(3);
        let config = MemoryConfig {
            embedding_endpoint: endpoint,
            embedding_model_id: "qwen3-embedding-8b".to_owned(),
            embedding_model_revision: "opencode-current".to_owned(),
            embedding_dimensions: 4096,
            embedding_timeout_seconds: 5,
            database_path: root.path().join("knowledge.lancedb"),
            implementation_memory_database_path: root.path().join("implementation_memory.lancedb"),
            implementation_memory_enabled: true,
        };
        let embeddings = EmbeddingClient::new(config.clone(), "test-api-key".to_owned())?;
        let connection = lancedb::connect(&config.database_path.to_string_lossy())
            .execute()
            .await?;
        let table = open_or_create_table(&connection, config.embedding_dimensions).await?;
        let admin = MemoryAdmin {
            table: Some(table),
            embeddings,
            memory_config: config.clone(),
            source_root,
            retrieval_enabled: AtomicBool::new(true),
            implementation_memory: None,
        };
        let session = SessionLogger::new();

        let first_sync = admin.index_precharged(&session).await;
        let second_sync = admin.index_precharged(&session).await;
        fs::write(
            admin.source_root.join("rsi.ts"),
            "export const rsi = 'updated relative strength index';\n",
        )?;
        fs::remove_file(admin.source_root.join("ema.ts"))?;
        let changed_sync = admin.index_precharged(&session).await;
        let retrieval = admin.retrieve_for_spec(&test_spec(), &session).await;
        let row_count = admin.table.as_ref().unwrap().count_rows(None).await?;
        server.join().expect("embedding mock server panicked");

        first_sync?;
        second_sync?;
        changed_sync?;
        let fragments = retrieval?;
        assert_eq!(row_count, 1);
        assert_eq!(fragments.len(), 1);
        assert!(fragments.iter().any(|fragment| {
            fragment.source_path == "rsi.ts"
                && fragment.content.contains("updated relative strength")
        }));
        Ok(())
    }

    fn start_embedding_server(expected_requests: usize) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..expected_requests {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut content_length = 0usize;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        content_length = value.trim().parse().unwrap();
                    }
                }
                let mut request_body = vec![0; content_length];
                reader.read_exact(&mut request_body).unwrap();
                let request: serde_json::Value = serde_json::from_slice(&request_body).unwrap();
                let model = request["model"].as_str().unwrap();
                let input_count = request["input"].as_array().unwrap().len();
                let mut embedding = vec![0.0_f32; 4096];
                embedding[0] = 1.0;
                let data = (0..input_count)
                    .map(|index| {
                        serde_json::json!({
                            "index": index,
                            "embedding": embedding,
                        })
                    })
                    .collect::<Vec<_>>();
                let body = serde_json::to_vec(&serde_json::json!({
                    "model": model,
                    "data": data,
                }))
                .unwrap();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(&body).unwrap();
                stream.flush().unwrap();
            }
        });
        (format!("http://{address}/v1/embeddings"), server)
    }

    fn test_spec() -> IndicatorSpec {
        use crate::subagents::spec_indicator::{
            InputSpec, OutputSpec, TypeScriptTypes, ZodSchemas,
        };
        IndicatorSpec {
            name: "RelativeStrengthIndex".to_owned(),
            summary: "Momentum oscillator".to_owned(),
            inputs: vec![InputSpec {
                field: "C".to_owned(),
                description: "closing prices".to_owned(),
            }],
            parameters: Vec::new(),
            zod_schemas: ZodSchemas {
                input: "z.object({ C: z.array(z.number().finite()).readonly() }).strict()"
                    .to_owned(),
                options: "z.object({}).strict()".to_owned(),
            },
            typescript_types: TypeScriptTypes {
                input: "z.input<typeof IndicatorInputSchema>".to_owned(),
                options: "z.input<typeof IndicatorOptionsSchema>".to_owned(),
                output: "(number | null)[]".to_owned(),
            },
            algorithm: vec!["calculate gains and losses".to_owned()],
            output: OutputSpec {
                name: "rsi".to_owned(),
                output_type: "(number | null)[]".to_owned(),
                alignment: "same_length_as_first_input".to_owned(),
                warmup: "null until ready".to_owned(),
            },
            visual_specification: crate::subagents::spec_indicator::VisualSpecification {
                series_style: "line".to_owned(),
                value_range: "bounded from 0 to 100".to_owned(),
                reference_levels: vec!["30".to_owned(), "70".to_owned()],
                rationale: "A line highlights oscillator movement and thresholds.".to_owned(),
            },
            edge_cases: vec!["empty input".to_owned()],
            properties_to_test: Vec::new(),
        }
    }
}
