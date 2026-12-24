use crate::{
    config::{MemoryConfig, same_path},
    connectors::EmbeddingClient,
    session::SessionLogger,
    subagents::spec_indicator::{self, IndicatorSpec},
};
use anyhow::{Context, Result, bail};
use futures_util::TryStreamExt;
use lancedb::{
    DistanceType,
    arrow::{
        arrow_array::{
            Array, FixedSizeListArray, RecordBatch, StringArray, UInt32Array, UInt64Array,
            types::Float32Type,
        },
        arrow_schema::{DataType, Field, Schema, SchemaRef},
    },
    connection::Connection,
    query::{ExecutableQuery, QueryBase, Select},
    table::Table,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs, sync::Arc, time::SystemTime};

const TABLE_PREFIX: &str = "successful_indicators_v1_";
const PIPELINE_VERSION: u32 = 2;
const MAX_QUERY_BYTES: usize = 12_000;
const MAX_RECORD_BYTES: usize = 2_000_000;
const MAX_COSINE_DISTANCE: f32 = 0.65;

#[derive(Clone, Debug)]
pub(crate) struct RetrievedImplementation {
    pub(crate) spec: IndicatorSpec,
    pub(crate) source: String,
    pub(crate) tests: String,
    pub(crate) exact_contract_match: bool,
}

pub(super) struct ImplementationMemory {
    table: Table,
    embeddings: EmbeddingClient,
    dimensions: usize,
}

impl ImplementationMemory {
    pub(super) async fn open(config: &MemoryConfig, embeddings: EmbeddingClient) -> Result<Self> {
        if same_path(
            &config.database_path,
            &config.implementation_memory_database_path,
        ) {
            bail!("the implementation_memory database must be separate from knowledge");
        }
        if let Some(parent) = config.implementation_memory_database_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("could not create directory {}", parent.display()))?;
        }
        let connection =
            lancedb::connect(&config.implementation_memory_database_path.to_string_lossy())
                .execute()
                .await
                .with_context(|| {
                    format!(
                        "could not open implementation memory at {}",
                        config.implementation_memory_database_path.display()
                    )
                })?;
        let table = open_or_create_table(&connection, config.embedding_dimensions).await?;
        Ok(Self {
            table,
            embeddings,
            dimensions: config.embedding_dimensions,
        })
    }

    pub(super) async fn retrieve(
        &self,
        spec: &IndicatorSpec,
        session: &SessionLogger,
    ) -> Result<Option<RetrievedImplementation>> {
        if self
            .table
            .count_rows(None)
            .await
            .context("could not query implementation_memory")?
            == 0
        {
            session.record(
                "memory_admin/implementation_memory/retrieval",
                "miss",
                None,
                None,
                Some("reason=memory_empty".to_owned()),
                None,
                None,
            );
            return Ok(None);
        }
        let query_text = bounded_query(spec);
        let vectors = self.embeddings.embed(&[query_text]).await?;
        let query_vector = vectors
            .first()
            .context("the provider did not return the implementation_memory embedding")?;

        let current_filter = format!(
            "model_id = {} AND model_revision = {} AND pipeline_version = {}",
            sql_string(self.embeddings.model_id()),
            sql_string(self.embeddings.model_revision()),
            PIPELINE_VERSION
        );
        let requested_contract = contract_fingerprint(spec)?;

        // Prefer a previously successful implementation with the same
        // computation contract. Similar cases are returned only as references.
        if let Some(candidate) = self
            .nearest_candidate(
                query_vector,
                &format!(
                    "{current_filter} AND contract_hash = {}",
                    sql_string(&requested_contract)
                ),
            )
            .await?
        {
            session.record(
                "memory_admin/implementation_memory/retrieval",
                "exact_match",
                None,
                None,
                Some(format!(
                    "indicator={}, contract_hash={requested_contract}",
                    spec.name
                )),
                None,
                None,
            );
            return Ok(Some(RetrievedImplementation {
                exact_contract_match: true,
                ..candidate
            }));
        }

        if let Some(candidate) = self
            .nearest_candidate(query_vector, &current_filter)
            .await?
        {
            let exact_contract_match = contract_fingerprint(&candidate.spec)? == requested_contract;
            session.record(
                "memory_admin/implementation_memory/retrieval",
                if exact_contract_match {
                    "exact_match"
                } else {
                    "similar_match"
                },
                None,
                None,
                Some(format!(
                    "requested={}, retrieved={}",
                    spec.name, candidate.spec.name
                )),
                None,
                None,
            );
            Ok(Some(RetrievedImplementation {
                exact_contract_match,
                ..candidate
            }))
        } else {
            session.record(
                "memory_admin/implementation_memory/retrieval",
                "miss",
                None,
                None,
                Some(format!("indicator={}", spec.name)),
                None,
                None,
            );
            Ok(None)
        }
    }

    pub(super) async fn store_success(
        &self,
        spec: &IndicatorSpec,
        source: &str,
        tests: &str,
        session: &SessionLogger,
    ) -> Result<()> {
        spec_indicator::validate(spec)
            .context("cannot store an invalid specification in memory")?;
        if source.trim().is_empty()
            || tests.trim().is_empty()
            || source.len() > MAX_RECORD_BYTES
            || tests.len() > MAX_RECORD_BYTES
        {
            bail!("implementation_memory artifacts are empty or exceed the size limit");
        }

        let spec_json = serde_json::to_string(spec)
            .context("could not serialize the successful specification")?;
        let contract_hash = contract_fingerprint(spec)?;
        let source_hash = format!("{:x}", Sha256::digest(source.as_bytes()));
        let tests_hash = format!("{:x}", Sha256::digest(tests.as_bytes()));
        let id = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{contract_hash}:{source_hash}:{tests_hash}:{}:{}:{PIPELINE_VERSION}",
                    self.embeddings.model_id(),
                    self.embeddings.model_revision()
                )
                .as_bytes()
            )
        );
        let id_filter = format!("id = {}", sql_string(&id));
        if self
            .table
            .count_rows(Some(id_filter))
            .await
            .context("could not check whether the implementation was already stored")?
            > 0
        {
            session.record(
                "memory_admin/implementation_memory/store",
                "already_present",
                None,
                None,
                Some(format!("indicator={}", spec.name)),
                None,
                None,
            );
            return Ok(());
        }
        let embedding_input = bounded_query(spec);
        let vectors = self.embeddings.embed(&[embedding_input]).await?;
        let vector = vectors
            .first()
            .context("the provider did not return the embedding for storage")?;
        if vector.len() != self.dimensions {
            bail!(
                "dimensiones de embedding incompatibles: got {}, expected {}",
                vector.len(),
                self.dimensions
            );
        }
        let record = build_record_batch(
            &id,
            &contract_hash,
            &source_hash,
            &tests_hash,
            &spec_json,
            source,
            tests,
            self.embeddings.model_id(),
            self.embeddings.model_revision(),
            unix_time_ms(),
            vector,
            self.dimensions,
        )?;

        // Successful versions are append-only; an identical record is skipped
        // above rather than deleting the prior copy before an insert.
        self.table
            .add(record)
            .execute()
            .await
            .context("could not store the successful implementation")?;

        session.record(
            "memory_admin/implementation_memory/store",
            "completed",
            None,
            None,
            Some(format!(
                "indicator={}, contract_hash={}, source_sha256={}",
                spec.name, contract_hash, source_hash
            )),
            None,
            None,
        );
        Ok(())
    }

    async fn nearest_candidate(
        &self,
        query_vector: &[f32],
        filter: &str,
    ) -> Result<Option<RetrievedImplementation>> {
        let batches = self
            .table
            .query()
            .nearest_to(query_vector)?
            .distance_type(DistanceType::Cosine)
            .distance_range(None, Some(MAX_COSINE_DISTANCE))
            .only_if(filter)
            .limit(1)
            .select(Select::columns(&[
                "contract_hash",
                "source_sha256",
                "tests_sha256",
                "spec_json",
                "source",
                "tests",
            ]))
            .execute()
            .await
            .context("implementation_memory search failed")?
            .try_collect::<Vec<_>>()
            .await
            .context("could not read implementation_memory results")?;

        let Some(batch) = batches.first() else {
            return Ok(None);
        };
        if batch.num_rows() == 0 {
            return Ok(None);
        }
        let stored_hash = string_column(batch, "contract_hash")?.value(0);
        let source_hash = string_column(batch, "source_sha256")?.value(0);
        let tests_hash = string_column(batch, "tests_sha256")?.value(0);
        let spec_json = string_column(batch, "spec_json")?.value(0);
        let source = string_column(batch, "source")?.value(0).to_owned();
        let tests = string_column(batch, "tests")?.value(0).to_owned();
        if source.len() > MAX_RECORD_BYTES
            || tests.len() > MAX_RECORD_BYTES
            || format!("{:x}", Sha256::digest(source.as_bytes())) != source_hash
            || format!("{:x}", Sha256::digest(tests.as_bytes())) != tests_hash
        {
            bail!("the retrieved implementation_memory record failed its integrity check");
        }
        let spec: IndicatorSpec = serde_json::from_str(spec_json)
            .context("the specification stored in implementation_memory is invalid")?;
        spec_indicator::validate(&spec)
            .context("the retrieved specification did not pass validation")?;
        let actual_contract_hash = contract_fingerprint(&spec)?;
        if actual_contract_hash != stored_hash {
            bail!("the contract stored in implementation_memory failed its integrity check");
        }
        Ok(Some(RetrievedImplementation {
            spec,
            source,
            tests,
            exact_contract_match: false,
        }))
    }
}

async fn open_or_create_table(connection: &Connection, dimensions: usize) -> Result<Table> {
    let table_name = format!("{TABLE_PREFIX}{dimensions}");
    let names = connection
        .table_names()
        .execute()
        .await
        .context("could not list implementation_memory tables")?;
    if names.iter().any(|name| name == &table_name) {
        return connection
            .open_table(&table_name)
            .execute()
            .await
            .context("could not open the implementation_memory table");
    }
    connection
        .create_empty_table(&table_name, implementation_schema(dimensions))
        .execute()
        .await
        .context("could not create the implementation_memory table")
}

fn implementation_schema(dimensions: usize) -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new("id", DataType::Utf8, false),
        Field::new("contract_hash", DataType::Utf8, false),
        Field::new("source_sha256", DataType::Utf8, false),
        Field::new("tests_sha256", DataType::Utf8, false),
        Field::new("spec_json", DataType::Utf8, false),
        Field::new("source", DataType::Utf8, false),
        Field::new("tests", DataType::Utf8, false),
        Field::new("model_id", DataType::Utf8, false),
        Field::new("model_revision", DataType::Utf8, false),
        Field::new("pipeline_version", DataType::UInt32, false),
        Field::new("created_at_unix_ms", DataType::UInt64, false),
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

#[allow(clippy::too_many_arguments)]
fn build_record_batch(
    id: &str,
    contract_hash: &str,
    source_hash: &str,
    tests_hash: &str,
    spec_json: &str,
    source: &str,
    tests: &str,
    model_id: &str,
    model_revision: &str,
    created_at: u64,
    vector: &[f32],
    dimensions: usize,
) -> Result<RecordBatch> {
    if vector.len() != dimensions {
        bail!("the vector does not match the configured dimensions");
    }
    let vector_values = vec![Some(vector.iter().copied().map(Some).collect::<Vec<_>>())];
    let vector_array = FixedSizeListArray::from_iter_primitive::<Float32Type, _, _>(
        vector_values,
        dimensions as i32,
    );
    RecordBatch::try_new(
        implementation_schema(dimensions),
        vec![
            Arc::new(StringArray::from(vec![id])),
            Arc::new(StringArray::from(vec![contract_hash])),
            Arc::new(StringArray::from(vec![source_hash])),
            Arc::new(StringArray::from(vec![tests_hash])),
            Arc::new(StringArray::from(vec![spec_json])),
            Arc::new(StringArray::from(vec![source])),
            Arc::new(StringArray::from(vec![tests])),
            Arc::new(StringArray::from(vec![model_id])),
            Arc::new(StringArray::from(vec![model_revision])),
            Arc::new(UInt32Array::from(vec![PIPELINE_VERSION])),
            Arc::new(UInt64Array::from(vec![created_at])),
            Arc::new(vector_array),
        ],
    )
    .context("could not build the implementation_memory record")
}

#[derive(Serialize)]
struct ContractFingerprint<'a> {
    name: &'a str,
    inputs: &'a [crate::subagents::spec_indicator::InputSpec],
    parameters: &'a [crate::subagents::spec_indicator::ParameterSpec],
    zod_schemas: &'a crate::subagents::spec_indicator::ZodSchemas,
    typescript_types: &'a crate::subagents::spec_indicator::TypeScriptTypes,
    visualization: &'a [crate::subagents::spec_indicator::VisualPrimitiveSpec],
    algorithm: &'a [String],
    output: &'a crate::subagents::spec_indicator::OutputSpec,
    edge_cases: &'a [String],
}

pub(super) fn contract_fingerprint(spec: &IndicatorSpec) -> Result<String> {
    let contract = ContractFingerprint {
        name: &spec.name,
        inputs: &spec.inputs,
        parameters: &spec.parameters,
        zod_schemas: &spec.zod_schemas,
        typescript_types: &spec.typescript_types,
        visualization: &spec.visualization,
        algorithm: &spec.algorithm,
        output: &spec.output,
        edge_cases: &spec.edge_cases,
    };
    let serialized =
        serde_json::to_vec(&contract).context("could not serialize the indicator contract")?;
    Ok(format!("{:x}", Sha256::digest(serialized)))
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
    let visualization = spec
        .visualization
        .iter()
        .map(|visual| {
            format!(
                "{}:{} -> {} ({})",
                visual.chart_id, visual.series_id, visual.primitive, visual.output
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let text = format!(
        "Indicator: {}\nSummary: {}\nInputs: {}\nParameters: {}\nVisual primitives: {}\nAlgorithm: {}\nEdge cases: {}",
        spec.name,
        spec.summary,
        inputs,
        parameters,
        visualization,
        spec.algorithm.join("; "),
        spec.edge_cases.join("; ")
    );
    truncate_to_bytes(&text, MAX_QUERY_BYTES)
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

fn string_column<'a>(batch: &'a RecordBatch, name: &str) -> Result<&'a StringArray> {
    batch
        .column_by_name(name)
        .and_then(|column| column.as_any().downcast_ref::<StringArray>())
        .with_context(|| format!("LanceDB returned an invalid {name} column"))
}

fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagents::spec_indicator::{InputSpec, OutputSpec, TypeScriptTypes, ZodSchemas};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn contract_fingerprint_ignores_test_properties_but_tracks_behavior() {
        let mut original = test_spec();
        let first = contract_fingerprint(&original).unwrap();
        original.properties_to_test[0].description = "different property label".to_owned();
        let same_contract = contract_fingerprint(&original).unwrap();
        assert_eq!(first, same_contract);

        let mut changed_visual = original.clone();
        changed_visual.visualization[0].primitive = "histogram".to_owned();
        assert_ne!(first, contract_fingerprint(&changed_visual).unwrap());

        original.algorithm[0] = "calculate a different formula".to_owned();
        let changed_contract = contract_fingerprint(&original).unwrap();
        assert_ne!(first, changed_contract);
    }

    #[test]
    fn implementation_database_is_not_knowledge_database() {
        let root = tempfile::tempdir().unwrap();
        let config = MemoryConfig {
            embedding_endpoint: "http://localhost".to_owned(),
            embedding_model_id: "test-model".to_owned(),
            embedding_model_revision: "test-revision".to_owned(),
            embedding_dimensions: 3,
            embedding_timeout_seconds: 1,
            database_path: root.path().join("knowledge.lancedb"),
            implementation_memory_database_path: root.path().join("implementation_memory.lancedb"),
            implementation_memory_enabled: true,
        };
        assert_ne!(
            config.database_path,
            config.implementation_memory_database_path
        );
    }

    #[tokio::test]
    async fn stores_and_retrieves_successes_separately_and_marks_similar_contracts() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (endpoint, server) = start_embedding_server(3);
        let config = MemoryConfig {
            embedding_endpoint: endpoint,
            embedding_model_id: "test-model".to_owned(),
            embedding_model_revision: "test-revision".to_owned(),
            embedding_dimensions: 3,
            embedding_timeout_seconds: 5,
            database_path: root.path().join("knowledge.lancedb"),
            implementation_memory_database_path: root.path().join("implementation_memory.lancedb"),
            implementation_memory_enabled: true,
        };
        let embeddings = EmbeddingClient::new(config.clone(), "test-api-key".to_owned())?;
        let memory = ImplementationMemory::open(&config, embeddings).await?;
        assert!(config.implementation_memory_database_path.exists());
        assert!(!config.database_path.exists());
        let session = SessionLogger::new();
        let spec = test_spec();
        let source = "export function calculate() { return []; }";
        let tests = "import test from 'node:test';";

        memory.store_success(&spec, source, tests, &session).await?;
        let exact = memory
            .retrieve(&spec, &session)
            .await?
            .context("the stored implementation was not retrieved")?;
        assert!(exact.exact_contract_match);
        assert_eq!(exact.source, source);
        assert_eq!(exact.tests, tests);

        let mut similar_spec = spec;
        similar_spec.algorithm[0] = "calculate a different formula".to_owned();
        let similar = memory
            .retrieve(&similar_spec, &session)
            .await?
            .context("the semantically similar reference was not retrieved")?;
        assert!(!similar.exact_contract_match);

        server.join().expect("embedding mock server panicked");
        Ok(())
    }

    fn test_spec() -> IndicatorSpec {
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
            visualization: crate::subagents::spec_indicator::default_visualization(),
            algorithm: vec!["calculate gains and losses".to_owned()],
            output: OutputSpec {
                name: "rsi".to_owned(),
                output_type: "(number | null)[]".to_owned(),
                alignment: "same_length_as_first_input".to_owned(),
                warmup: "null until ready".to_owned(),
            },
            edge_cases: vec!["empty input".to_owned()],
            properties_to_test: (0..3)
                .map(|index| crate::subagents::spec_indicator::TestProperty {
                    description: format!("property {index}"),
                    code: "fc.property(fc.constant(true), (value) => value)".to_owned(),
                })
                .collect(),
        }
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
                let data = (0..input_count)
                    .map(|index| {
                        serde_json::json!({
                            "index": index,
                            "embedding": [1.0_f32, 0.0, 0.0],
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
}
