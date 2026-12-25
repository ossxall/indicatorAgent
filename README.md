# indicatorAgent

Rust AI agent that turns a natural-language indicator request into a complete
Markdown technical specification and a TypeScript implementation. If the request
includes indicator source code, it also translates the calculation as context for
that specification.

## Requirements

- Rust 1.95 or later (edition 2024)
- Credentials for the selected chat provider: OpenCode (`OPENCODE_API_KEY`) or
  OpenRouter (`OPENROUTER_API_KEY`).
- The OpenCode CLI, configured with a model/provider, for generating the
  implementation.
- Node.js 22.14 or later and npm for post-generation compiler validation and the web UI.
  Run `npm --prefix compiler install` once to install the compiler dependencies.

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
# export INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS=4096
# The implementation stage starts `opencode serve` locally by default.
# To connect to an existing server instead:
# export INDICATOR_AGENT_OPENCODE_SERVER_URL="http://127.0.0.1:4096"
# export INDICATOR_AGENT_OPENCODE_SERVER_PASSWORD="..."
# Optional OpenCode implementation settings:
# export INDICATOR_AGENT_OPENCODE_BINARY="opencode"
# export INDICATOR_AGENT_OPENCODE_AGENT="build"
# export INDICATOR_AGENT_OPENCODE_MODEL="provider/model#variant"
# export INDICATOR_AGENT_OPENCODE_TIMEOUT_SECONDS=3600
# export INDICATOR_AGENT_OPENCODE_STARTUP_TIMEOUT_SECONDS=30
# Optional Node executable for generated-contract validation:
# export INDICATOR_AGENT_NODE_BINARY="node"
```

The root `config.yaml` controls chat model selection:

```yaml
chat:
  provider: opencode # opencode or openrouter
  model: deepseek-v4.1-flash
  timeout_seconds: 300
```

`INDICATOR_AGENT_PROVIDER` and `INDICATOR_AGENT_MODEL` override the `chat`
values; provider-specific model variables also override `chat.model`.

`src/connectors/` provides the normalized internal chat API.
The default chat provider is OpenCode and the default model is DeepSeek V4.1
Flash; select the provider and model in `config.yaml` or through the environment.
For example, OpenCode supports `deepseek-v4.1-flash` and `gpt-6-luna`.
OpenRouter defaults to `deepseek/deepseek-v4.1-flash-1214`, as in `/example/`.
`INDICATOR_AGENT_ENDPOINT` overrides the active chat provider's endpoint;
`INDICATOR_AGENT_OPENCODE_ENDPOINT` and
`INDICATOR_AGENT_OPENROUTER_ENDPOINT` configure each adapter separately. The
active workflow uses this chat API for the `Interpreter`, optional `BabelAgent`
translation, and `specIndicator` stages. After the specification is saved,
`specBuilder` uses the OpenCode Server API to create the implementation. These
are separate OpenCode integrations: the server uses the OpenCode CLI's local
provider configuration, not `OPENCODE_API_KEY` from the inference connector.
By default, the agent starts `opencode serve` on a free loopback port and stops
the process it started when the build ends. Set
`INDICATOR_AGENT_OPENCODE_SERVER_URL` to use an existing server instead; remote
servers must use HTTPS and a password. The OpenCode Server API, including its
session-wait endpoint, is experimental, so use a compatible OpenCode CLI version.
The builder defaults to `opencode/deepseek-v4.1-flash`. Set
`INDICATOR_AGENT_OPENCODE_MODEL` to another OpenCode model ID (`provider/model`,
with an optional `#variant`) to override it for the implementation session. The
model must be available to the OpenCode server.
The builder's session permissions restrict file edits to the current session's
implementation directory and deny shell execution. OpenCode is expected to create
TypeScript implementation and test files. After generation, the workflow compiles and
executes the entry point against sample OHLCV data to validate its calculation and
visual contracts; it does not run the generated test module. The compiler requires
the dependencies installed with `npm --prefix compiler install`. The builder loads the
`open-charts-generator` skill, registered in `opencode.json` from
`open-charts/.agents/skills`; ensure the `open-charts` checkout is present at that path
on the OpenCode server host. The builder is permitted to load that skill only, while
shell execution remains denied.

Knowledge indexing and implementation memory modules remain in the repository
but are not invoked by the active workflow.

The agent reports progress to `stderr`, including stage changes, timings, and
bounded diagnostics. It does not print the API key or full model prompts or
responses.

Each run receives a `session_id`. On completion, all events are saved to
`sessions/<session_id>/session.json` and a copy of `src/report/report.html` is
saved as `sessions/<session_id>/timeline.html`, whether the run succeeds, is
rejected, or fails. A successful specification is saved as
`sessions/<session_id>/spec.md`, and generated TypeScript files are saved under
`sessions/<session_id>/indicator/`. The session file includes the prompt,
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
`3001`; successful requests save the specification and generated implementation
in that session. The chat stream reports progress and closes silently after a
successful implementation; it does not add a completion message to the chat.
The API serves session timelines but does not expose session JSON.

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
specification. `master` then dispatches to `specBuilder`, which uses the OpenCode
Server API to create TypeScript implementation files in the session's
`indicator/` directory. `specBuilder` is the final workflow stage. Successful
UI requests end silently after the implementation is persisted; failures are
reported to the UI and recorded in the session timeline.

GNU GPL V3.0 only.
