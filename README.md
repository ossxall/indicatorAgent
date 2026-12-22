# indicatorAgent

Rust AI agent that turns a natural-language specification into a TypeScript
indicator, validates its inputs and parameters with Zod, checks it with
`fast-check` property tests, and saves the files only if every test passes.

## Requirements

- Rust 1.95 or later (edition 2024)
- Node.js 22.14 or later and npm
- Credentials for the selected chat provider: OpenCode (`OPENCODE_API_KEY`) or
  OpenRouter (`OPENROUTER_API_KEY`). OpenCode is also required for Qwen
  embeddings.

## Configuration

```sh
export OPENCODE_API_KEY="..."
# Chat provider and model can be set in config.yaml:
# chat:
#   provider: opencode # opencode or openrouter
#   model: deepseek-v4.1-flash
# Environment variables override config.yaml:
# export INDICATOR_AGENT_PROVIDER="opencode"
# export INDICATOR_AGENT_MODEL="deepseek-v4.1-flash"
# Optional: generic or provider-specific endpoints:
# export INDICATOR_AGENT_ENDPOINT="https://opencode.ai/inference/openai/v1/chat/completions"
# export INDICATOR_AGENT_OPENROUTER_ENDPOINT="https://openrouter.ai/api/v1/chat/completions"
# export INDICATOR_AGENT_OPENROUTER_MODEL="deepseek/deepseek-v4.1-flash-1214"
# Chat requests have a 300-second timeout by default and retry once on timeout:
# export INDICATOR_AGENT_CHAT_TIMEOUT_SECONDS=300
# To use OpenRouter, also set OPENROUTER_API_KEY and
# INDICATOR_AGENT_PROVIDER=openrouter.
# export INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS=4096
export INDICATOR_AGENT_OUTPUT_DIR="sessions/indicator"
# Optional embeddings; the defaults match /example:
export INDICATOR_AGENT_EMBEDDING_ENDPOINT="https://opencode.ai/inference/openai/v1/embeddings"
export INDICATOR_AGENT_EMBEDDING_MODEL="qwen3-embedding-8b"
export INDICATOR_AGENT_EMBEDDING_REVISION="opencode-current"
export INDICATOR_AGENT_EMBEDDING_DIMENSIONS=4096
# Local LanceDB databases:
export INDICATOR_AGENT_KNOWLEDGE_DB="data/knowledge.lancedb"
export INDICATOR_AGENT_IMPLEMENTATION_MEMORY_DB="data/implementation_memory.lancedb"
# For debugging only; defaults to false:
export INDICATOR_AGENT_DEBUG_SAVE_SPEC=false
```

The root `config.yaml` controls chat model selection and successful
implementation reuse and storage:

```yaml
chat:
  provider: opencode # opencode or openrouter
  model: deepseek-v4.1-flash

implementation_memory:
  enabled: true
```

Set `enabled` to `false` to disable both retrieval and storage of
`implementation_memory`. The optional `INDICATOR_AGENT_IMPLEMENTATION_MEMORY_ENABLED`
environment variable overrides the YAML value. `INDICATOR_AGENT_PROVIDER` and
`INDICATOR_AGENT_MODEL` override the `chat` values; the provider-specific model
variables also override `chat.model`.

`src/connectors/` provides the normalized internal chat and embeddings API.
The default chat provider is OpenCode and the default model is DeepSeek V4.1
Flash; select the provider and model in `config.yaml` or through the environment.
For example, OpenCode supports `deepseek-v4.1-flash` and `gpt-6-luna`.
OpenRouter defaults to `deepseek/deepseek-v4.1-flash-1214`, as in `/example/`.
`INDICATOR_AGENT_ENDPOINT` overrides the active provider's endpoint;
`INDICATOR_AGENT_OPENCODE_ENDPOINT` and
`INDICATOR_AGENT_OPENROUTER_ENDPOINT` configure each adapter separately. All
stages of the master agent and its subagents use the same chat API. Embeddings
are sent to OpenCode with Qwen (`qwen3-embedding-8b`) through the connectors API,
independently of the chat provider. Requests include the user prompt and the
stages needed to generate and repair the indicator.
At startup, `memory_admin` scans `src/memory/precharged`, computes a SHA-256 hash
for each TypeScript file, and indexes new or modified files in the LanceDB
`knowledge` table. Vectors use OpenCode's `qwen3-embedding-8b`, 4096 dimensions,
and revision `opencode-current`, as in `/example`. Unchanged files are not sent
for embedding again; model, revision, or chunk-format changes trigger the
corresponding reindexing. Deleted files are removed from the index after a
successful synchronization. The overrides `INDICATOR_AGENT_EMBEDDING_REVISION`,
`INDICATOR_AGENT_EMBEDDING_DIMENSIONS` and
`INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS` are supported; their defaults are
the values above and 30 seconds, respectively.

The local LanceDB database defaults to `data/knowledge.lancedb`; change it with
`INDICATOR_AGENT_KNOWLEDGE_DB`. After expanding the specification,
`memory_admin` searches for similar fragments and passes them to `specBuilder` as
untrusted references. Curated code is sent to the embeddings endpoint during
initial indexing and whenever it changes; each search also sends the indicator
specification. If indexing or search fails, the agent continues without that
context. `data/knowledge.lancedb/` is excluded from Git.

Successful implementation memory is independent: it uses the
`data/implementation_memory.lancedb` database, configurable with
`INDICATOR_AGENT_IMPLEMENTATION_MEMORY_DB`. It shares no database, tables, or
records with `knowledge`. After specification expansion, `memory_admin` searches
for prior cases by embedding and contract. If the contract matches, it retrieves
the saved specification, TypeScript, and tests; `specBuilder` recompiles and
reruns the tests before reusing them. If only a similar case exists, it is
provided as an untrusted reference and code is generated and validated for the
current request. A new experience is stored only after the tests pass and the
artifacts are saved. Each record contains the specification, TypeScript, tests,
hashes, and validation metadata; it does not retain the original prompt or full
sessions. JavaScript is recompiled. A failure in this memory does not prevent
indicator generation or affect `knowledge`.

Explicit visual preferences are applied separately from the calculation
contract: for example, “green color” keeps compatible RSI TypeScript and changes
the preview color. `data/implementation_memory.lancedb/` is also excluded from
Git.
With `INDICATOR_AGENT_DEBUG_SAVE_SPEC=true`, `master` saves the expanded
specification as `spec.json` in the indicator directory immediately after
generating it. The default is `false`; enabling it does not change validation or
the saving of code and tests. If files for that indicator already exist, the
specification and generated artifacts are replaced when a new version is saved.

The agent reports progress to `stderr`: subagent stages and decisions, response
sizes, timings, validations, executed commands, and bounded diagnostics when a
test fails. It does not print the API key or the full contents of model prompts
or responses.

Each run receives a `session_id`. On completion, all events are saved to
`sessions/<session_id>/session.json` and a copy of `src/report/report.html` is
saved as `sessions/<session_id>/timeline.html`, whether the run succeeds, is
rejected, or fails. The session file includes the prompt, outputs generated at
each stage, and full diagnostics; it does not include the API key. It also
records the `memory_admin` process: scanning, changed/unchanged/deleted files,
batches and embedding results, and searches with duration, count, and fragment
paths. Source content and vectors are not saved in these events. On Unix, the
directory and its files are created with private permissions; `sessions/` is
excluded from Git. Events are kept in memory and persisted at the end of the
workflow.

All events share an envelope with `sequence`, `timestamp_unix_ms`, `stage`, and
`event`; the remaining fields are open JSON attributes. New attributes can be
recorded with `SessionLogger::record_with_fields` without changing the logger or
report schema. The timeline displays these attributes in the details panel and
does not assign special meaning to specific stage or event names. Events with
`elapsed_ms`/`duration_ms` are displayed as spans; to pair a start and end event,
provide `span_id` and `phase` with the values `start` and `end`.

No interface is shown while the agent runs. After completion, open
`sessions/<session_id>/timeline.html` in a browser to view the generated timeline
with an embedded copy of the `session.json` data, without a server or file picker.

## UI chat

Install the UI dependencies, then run the agent API and web interface in
separate terminals from the repository root:

```sh
npm --prefix ui install
```

Terminal 1:

```sh
cargo run -- serve
```

Terminal 2:

```sh
npm --prefix ui run dev
```

Open `http://127.0.0.1:5173`. Chat requests run through the agent API on port
`3001`; after validation, the API returns the session preview URL at
`/sessions/<session_id>/indicator`, and the conversation displays that preview in
an iframe. For chat requests, the agent writes the generated indicator artifacts
directly to `sessions/<session_id>/indicator` (without installed dependencies).
The API serves only preview assets from each session directory; session logs
remain private. The UI proxies session previews and chart assets to the API.

## Usage

```sh
cargo run -- "Create an RSI with a configurable period of 14 using closing prices."
```

You can also enter the prompt through standard input:

```sh
cargo run
```

The `master` coordinates the `Interpreter`, `BabelAgent`, `specIndicator`,
`memory_admin`, and `specBuilder` subagents under `src/subagents/`. `Interpreter`
rejects requests that do not ask for an indicator or lack a minimum
specification. If the latest request is indicator source code rather than a
natural-language request, `BabelAgent` translates it into Python twice in
sequential calls and provides both translations as context to `specIndicator`.
If the second request fails, it reuses the first translation so a timeout in
that supplemental request does not abort indicator generation.
`specIndicator` converts the request into a structured
contract that uses one or more `O`, `H`, `L`, `C`, `V`, or `T` series, defines the
output, and includes Zod schemas, inferred TypeScript types, and exactly three
`fc.property(...)` properties with explicit code. `specBuilder` copies these
properties into the test, adds deterministic checks, compiles with TypeScript
strict mode, and runs the tests in an isolated temporary environment. If a
property fails, it repairs its code using the diagnostic and reruns it without
changing its description/invariant; if the failure persists, it proceeds to
repair the implementation.
Each indicator must also pass a test with 5,000 deterministic OHLCV bars. The
specification/code can be repaired for up to five attempts.

Indicators must export `calculate(input)` and return a series of numbers or
`null` (for example, during the warm-up period). Validated files are saved under
`sessions/indicator/` by default (or in the directory configured by
`INDICATOR_AGENT_OUTPUT_DIR`). Each indicator is stored in its own folder with
the TypeScript source, compiled JavaScript, tests, a `package.json`, and a
preview `index.html`. After `specBuilder`, `visualBuilder` creates the page and
configures a scalar-series visualization with `open-charts`, using aligned
synthetic OHLCV data and an independent panel/scale for indicators with
different ranges. The current `specBuilder` output is `(number | null)[]`.

For chat requests, `visualBuilder` also writes a versioned
`visualization.json` contract containing the validated indicator metadata,
module name, visual style, and `open-charts` panel/sample instructions. The chat
API returns this contract to `/ui`, which calculates the generated indicator
module and renders it with `open-charts` directly in the conversation. The
existing generated HTML preview remains available as a separate link and as a
fallback for older saved chats.

To view the generated page, install the `open-charts` dependencies once and
start its local server:

```sh
npm --prefix sessions/indicator/<slug> install --ignore-scripts
npm --prefix open-charts install
npm --prefix open-charts run preview:generated
# Open http://127.0.0.1:5174/generated_indicators/<slug>/index.html
```

To rerun the tests from the indicator directory:

```sh
npm install --ignore-scripts
npm test
```

