# indicatorAgent

Rust AI agent with two workflows: Prototype creates a new indicator from a
natural-language request, while the web UI's Quick Edit mode makes a focused
change to a standalone `contract.ts`. Prototype remains the default for CLI runs.

## Requirements

- Rust 1.95 or later (edition 2024)
- Credentials for the selected chat provider (`OPENCODE_API_KEY` or
  `OPENROUTER_API_KEY`) when using Prototype.
- The OpenCode CLI, configured with a model/provider, for implementation and
  contract generation.
- Node.js 22.14 or later and npm, for contract validation and the web UI.

Before running the agent, install the compiler and local chart-generator
dependencies:

```sh
npm --prefix open-charts install
npm --prefix compiler install
```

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
# To use OpenRouter, also set OPENROUTER_API_KEY and
# INDICATOR_AGENT_PROVIDER=openrouter.
# export INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS=16384
# The implementation stage starts `opencode serve` locally by default.
# To connect to an existing server instead, set the URL in config.yaml or:
# export INDICATOR_AGENT_OPENCODE_SERVER_URL="http://127.0.0.1:4096"
# Keep remote server credentials in the environment:
# export INDICATOR_AGENT_OPENCODE_SERVER_PASSWORD="..."
# Optional OpenCode builder settings (these override config.yaml):
# export INDICATOR_AGENT_OPENCODE_BINARY="opencode"
# export INDICATOR_AGENT_OPENCODE_AGENT="build"
# export INDICATOR_AGENT_OPENCODE_MODEL="provider/model#variant"
# export INDICATOR_AGENT_OPENCODE_TIMEOUT_SECONDS=3600
# export INDICATOR_AGENT_OPENCODE_STARTUP_TIMEOUT_SECONDS=30
```

The root `config.yaml` controls chat model selection, token budgets, and the
shared OpenCode Server settings used by `specBuilder`, `contractBuilder`, and
Quick Edit:

```yaml
chat:
  provider: opencode # opencode or openrouter
  model: deepseek-v4.1-flash
  timeout_seconds: 1800
  token_budgets:
    default_max_output_tokens: 8192
    spec_indicator_max_output_tokens: 65536
    babel_agent_max_output_tokens: 16384
    default_reasoning_max_tokens: 4096
    retry_reasoning_max_tokens: 1024
    spec_indicator_reasoning_max_tokens: 4096
    spec_indicator_retry_reasoning_max_tokens: 2048
    openrouter_max_output_tokens: 16384

implementation_memory:
  enabled: true

opencode_server:
  # Omit or set to null to start a local OpenCode server.
  url: null
  binary: opencode
  agent: build
  model: opencode/deepseek-v4.1-flash
  timeout_seconds: 3600
  startup_timeout_seconds: 30
```

`INDICATOR_AGENT_PROVIDER` and `INDICATOR_AGENT_MODEL` override the `chat`
values; provider-specific model variables also override `chat.model`.
Token limits are configured under `chat.token_budgets`; the
`INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS` environment variable overrides
`chat.token_budgets.openrouter_max_output_tokens`.
`INDICATOR_AGENT_OPENCODE_SERVER_URL`, `INDICATOR_AGENT_OPENCODE_BINARY`,
`INDICATOR_AGENT_OPENCODE_AGENT`, `INDICATOR_AGENT_OPENCODE_MODEL`,
`INDICATOR_AGENT_OPENCODE_TIMEOUT_SECONDS`, and
`INDICATOR_AGENT_OPENCODE_STARTUP_TIMEOUT_SECONDS` override their corresponding
`opencode_server` values. When chat uses OpenCode, `INDICATOR_AGENT_OPENCODE_MODEL`
also overrides its chat model. `INDICATOR_AGENT_OPENCODE_SERVER_PASSWORD` is
environment-only and is never read from `config.yaml`.
Set `INDICATOR_AGENT_IMPLEMENTATION_MEMORY_ENABLED=false` to disable
implementation memory.

When enabled, Prototype searches implementation memory after saving the
specification and passes a bounded prior example to `specBuilder` as untrusted
reference material. After `/compiler` accepts `contract.ts`, it stores the
specification and TypeScript artifacts in the separate local
`data/implementation_memory.lancedb` database. Memory open, retrieval, and
storage failures do not fail indicator generation. Embedding the specification
requires `OPENCODE_API_KEY`, including when another provider is used for chat;
the specification text is sent to the configured embedding endpoint, while the
implementation artifacts are stored in the local database.

`src/connectors/` provides the normalized internal chat API.
The default chat provider is OpenCode and the default model is DeepSeek V4.1
Flash; select the provider and model in `config.yaml` or through the environment.
For example, OpenCode supports `deepseek-v4.1-flash` and `gpt-6-luna`.
OpenRouter defaults to `deepseek/deepseek-v4.1-flash-1214`, as in `/example/`.
`INDICATOR_AGENT_ENDPOINT` overrides the active chat provider's endpoint;
`INDICATOR_AGENT_OPENCODE_ENDPOINT` and
`INDICATOR_AGENT_OPENROUTER_ENDPOINT` configure each adapter separately. The
Prototype uses this chat API for the `Interpreter`, optional `BabelAgent`
translation, and `specIndicator` stages. After the specification is saved,
`specBuilder` uses the OpenCode Server API to create the implementation, then
`contractBuilder` uses it again to combine the implementation and `visual.ts`
into one `contract.ts` module. Quick Edit uses the same configured OpenCode
Server/model to make a focused change to an imported standalone contract. The
root `opencode.json` registers the `open-charts-generator` skill from
`open-charts/.agents/skills`; only the `contractBuilder` and Quick Edit sessions
are allowed to load that skill. These are separate OpenCode integrations: the
server uses the OpenCode CLI's local
provider configuration, not `OPENCODE_API_KEY` from the inference connector.
By default, the agent starts `opencode serve` on a free loopback port and stops
the process it started when the build ends. Set
`opencode_server.url` or `INDICATOR_AGENT_OPENCODE_SERVER_URL` to use an existing
server instead; remote servers must use HTTPS and a password. The OpenCode Server
API, including its session-wait endpoint, is experimental, so use a compatible
OpenCode CLI version.
The builder defaults to `opencode/deepseek-v4.1-flash`. Set
`opencode_server.model` or `INDICATOR_AGENT_OPENCODE_MODEL` to another OpenCode
model ID (`provider/model`, with an optional `#variant`) to override it for all
builder sessions. The model must be available to the OpenCode server.
Builder sessions deny shell execution. `specBuilder` can edit files only in
the current session's implementation directory and creates TypeScript
implementation, visual, and test files. `contractBuilder` can edit only
`contract.ts`; the workflow validates it with `/compiler` using the compiler's
stdin entry point. If compilation fails, `contractBuilder` gets one correction
attempt with bounded compiler diagnostics. Quick Edit can read its input
snapshot and chart API guidance but can edit only its separate output
`contract.ts`. Prototype generated implementation and tests are not run by the
workflow.

Implementation memory entries are therefore marked as compiler-validated, not
test-validated. Retrieved implementations are references only; the current
specification remains authoritative. The separate curated-knowledge indexing
code remains in the repository but is not invoked by the active workflow.

The agent reports progress to `stderr`, including stage changes, timings, and
bounded diagnostics. It does not print the API key or full model prompts or
responses.

Each run receives a `session_id`. On completion, all events are saved to
`sessions/<session_id>/session.json` and a copy of `src/report/report.html` is
saved as `sessions/<session_id>/timeline.html`, whether the run succeeds, is
rejected, or fails. A successful specification is saved as
`sessions/<session_id>/spec.md`, and generated TypeScript files are saved under
`sessions/<session_id>/indicator/`, including the compiler-validated
`contract.ts`. The session file includes the prompt,
generated outputs, and diagnostics; it does not include API keys or server
passwords. On Unix, the directory and its files are created with private
permissions; `sessions/` is excluded from Git. Events are kept in memory and
persisted at the end of the workflow.

All events share an envelope with `sequence`, `timestamp_unix_ms`, `stage`, and
`event`; the remaining fields are open JSON attributes. New attributes can be
recorded with `SessionLogger::record_with_fields` without changing the logger or
report schema. The timeline displays these attributes in the details panel and
does not assign special meaning to specific stage or event names. Events with
`elapsed_ms`/`duration_ms` are displayed as spans; to pair a start and end event,
provide `span_id` and `phase` with the values `start` and `end`.

For CLI runs, no interface is shown while the agent runs. After completion, open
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
`3001`; requests stream structured workflow progress and save the specification
and generated implementation in that session. The specification appears in chat
when it is saved; after the contract compiles, the chat reports completion and
offers the contract source for loading into the editor. Final results link to the
session timeline. The API serves session timelines but does not expose session
JSON.

### Quick Edit

The editor supports pasting or importing a UTF-8 `.ts` contract and downloading
the current editor contents or an edited result as a new `.ts` file. Importing
never changes the original file, and the editor's local save continues to use
this browser's `localStorage`.

Choose **Quick Edit** in the UI to request a focused change. Quick Edit sends the
exact current editor snapshot and the latest edit instruction to the configured
OpenCode Server/model. The UI discloses this before submission. Each request
creates an independent private workflow session with
`indicator/contract.input.ts` (the unchanged source snapshot),
`indicator/contract.ts` (the edited copy), `session.json`, and `timeline.html`.
It does not read or modify an earlier session and does not need the source
computer's session files.

The input must be a standalone contract accepted by this repository's compiler:
it must export `run(context)`, use the provided `ChartGenerator` and read-only
`ohlcvData`, and avoid local files or unavailable runtime dependencies. The
compiler currently permits `zod` as the only import. Missing dependencies or
unsupported contract shapes are reported as compiler diagnostics. Quick Edit
uses the compiler only; it does not run generated TypeScript tests. Invalid
output can receive at most one correction attempt, and an unvalidated result is
never offered for application. Review the before/after diff, then explicitly
apply the result (only while the editor still matches the submitted snapshot) or
download it.

## Usage

```sh
cargo run -- "Create an RSI with a configurable period of 14 using closing prices."
```

You can also enter the prompt through standard input:

```sh
cargo run
```

The `master` routes requests through `Interpreter`, which can reject requests
that are not sufficiently specified indicator requests. If the request contains
indicator source code, `BabelAgent` translates its calculations and passes that
translation as context. `specIndicator` creates and saves a complete Markdown
specification. `master` dispatches to `specBuilder`, which uses the OpenCode
Server API to create the indicator implementation, visual module, and tests in
the session's `indicator/` directory. After `specBuilder` succeeds, `master`
dispatches to `contractBuilder`. It uses OpenCode and the
`open-charts-generator` skill to combine the indicator and visual behavior into
`contract.ts`, then validates that contract with `/compiler`. UI requests report
the current workflow stages, including contract validation and correction.
Successful UI requests return the compiler-validated contract to the chat; the
generated implementation and tests are not run by the workflow.

GNU GPL V3.0 only.
