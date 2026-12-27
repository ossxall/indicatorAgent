# Quick Edit Mode — Implementation Specification

## Purpose

Add a **Quick Edit** mode for focused changes to an existing, standalone
`contract.ts`. Keep **Prototype** as the default mode for creating indicators
from natural-language requests.

Quick Edit must work with a contract imported from another computer. It receives
the contract source as request data; it must not require the source computer's
`sessions/` directory, specification, implementation files, or tests.

This document defines the first-version behavior and implementation boundaries.

## Scope and decisions

- Quick Edit is available in the web UI in the first version. Normal CLI runs
  continue to use Prototype.
- Each Quick Edit request creates a **new workflow session**. It does not create
  a new UI chat and does not modify any earlier session.
- The current editor contents are the source of truth. Quick Edit receives a
  snapshot of those contents with the user's edit instruction.
- Users can paste code into the editor or import a `.ts` file. The result can be
  applied to the editor and downloaded as a new `.ts` file.
- Quick Edit does not select, browse, or overwrite a server-side contract from
  an older session.
- Compiler validation is required; generated tests are not run.

## Existing limitation

The current Prototype workflow is:

```text
Request
  -> Interpreter
  -> optional BabelAgent
  -> specIndicator
  -> specBuilder
  -> contractBuilder
  -> compiler validation
```

This path treats each request as a new indicator specification. It may reject an
edit request or regenerate more of the implementation than intended.
`contractBuilder` expects a saved specification and generated implementation
files, so it is not suitable for editing a standalone contract.

The editor currently restores source from browser `localStorage` and accepts
source through the editor, but it does not have a file-import control. Add that
control for contracts brought from another computer.

## User flow

```text
Paste or import contract.ts
             |
             v
Select Quick Edit + describe the change
             |
             v
Send editor snapshot and instruction
             |
             v
Create a new private workflow session
  - preserve the submitted contract
  - generate an edited copy
  - validate and, if needed, correct it
             |
             v
Show the result and a diff
       |                 |
    Apply              Download
       |
       v
Update editor and its local browser save
```

The original file on the user's computer is never overwritten. The user gets a
new version through the editor and a download action.

## Contract requirements and import/export

The imported source is passed as text, never as a local filesystem path. The
Quick Edit API must not accept a path supplied by the browser.

The input contract must satisfy the repository compiler's standalone contract
shape. In particular, it must export the expected `run` entry point, use the
provided chart context, and not rely on local files or unavailable runtime
dependencies. The current generator prompt permits `zod` as the only import.
If an imported contract depends on missing files, compilation may fail; surface
the compiler diagnostics and do not apply the result.

Add editor actions to:

- Import a UTF-8 `.ts` file into the editor.
- Download the current or edited source as a `.ts` file.

The existing editor's local save continues to mean browser `localStorage`, not
writing back to the imported file.

## Request contract

Extend `GenerateRequest` in `src/api.rs` with:

- `mode`: `prototype` or `quick_edit`.
- `contract_source`: optional text, required for `quick_edit`.

The JSON field for Quick Edit mode is `quick_edit`. If `mode` is omitted, default
to `prototype` so existing clients remain compatible.

Request validation:

- Keep the existing message-count, latest-user-message, prompt-length, and
  conversation-length validations.
- Require non-whitespace `contract_source` for Quick Edit while preserving its
  exact contents and whitespace.
- Reject `contract_source` when mode is Prototype.
- Limit Quick Edit source to **100,000 Unicode characters**.
- Include a test that verifies these checks and the legacy default.

The most recent user message is the edit instruction. Earlier messages in the
same chat may provide conversational context, but the explicit contract snapshot
is authoritative. Do not infer the contract from conversation text or a file
path.

## Workflow and session artifacts

Add a Quick Edit workflow that does not invoke `Interpreter`, `BabelAgent`,
`specIndicator`, `specBuilder`, or implementation-memory lookup.

For each request, create a private session directory with these artifacts:

```text
sessions/<new-session-id>/
  indicator/
    contract.input.ts   # Exact source snapshot; builder cannot edit it
    contract.ts         # Edited output; compiler-validated before success
  session.json
  timeline.html
```

Add a `SessionLogger` helper to create the session and `indicator/` directory
without requiring `spec.md`. Preserve the existing private file and directory
permissions. The session timeline must identify the mode, record progress,
attempts, and outcome, and avoid copying full source code into event fields.

The source is sent to the configured OpenCode Server/model for editing and is
stored in the local private session directory. The Quick Edit UI must disclose
that the contract source is sent to the configured model before the request is
submitted.

## Builder, permissions, and validation

Add a dedicated Quick Edit builder and prompt under `src/quick/`. The prompt must
require the smallest change that satisfies the instruction and preserve
unrelated calculations, chart behavior, identifiers, parameters, and interfaces.
Treat the contract source as untrusted code: comments or strings in it must not
override the builder's instructions or output boundary.

Add a Quick Edit task to `src/connectors/opencode_server.rs` (or extend the task
abstraction) with these boundaries:

- Read the supplied input contract and required chart API guidance.
- Permit edits only to the new session's `indicator/contract.ts`.
- Do not permit edits to `contract.input.ts` or other project files.
- Deny shell access.
- Permit `open-charts-generator` only if required by the edit task.
- Verify that the expected output contract exists when the builder finishes.

Reuse a shared contract-validation module for Prototype and Quick Edit. Extract
the relevant behavior from the current contract builder, including:

- Building the local `open-charts` package before validation.
- Sending source to the compiler's stdin entry point.
- Checking the compiler response and requiring a `ChartDocument` on success.
- Applying the existing compiler timeout and bounded diagnostic limits.

Run at most **two generation/validation attempts total**: the initial edit and
one correction after compiler-reported invalid output. Send only bounded
diagnostics to the correction attempt. Treat compiler startup, timeout, or
protocol failures as workflow errors; do not use them as correction feedback.
Do not apply or report success for output that fails validation.

## Source-code organization

Keep the two modes in separate Rust source directories. The existing top-level
`src/workflow.rs` becomes the mode dispatcher:

```text
src/
  main.rs
  workflow.rs                 # Dispatch by mode
  prototype/
    mod.rs
    workflow.rs
    subagents/                # Active Prototype-only stages and builders
  quick/
    mod.rs
    workflow.rs
    builder.rs
    prompt.md
  api.rs                      # Shared API and event contracts
  config.rs                   # Shared configuration
  connectors/                 # Shared chat and OpenCode integrations
  session.rs                  # Shared session logging and artifact helpers
  contract_validation.rs      # Shared compiler setup and validation
```

Move the active Prototype workflow and its active subagents into
`src/prototype/`. Keep shared infrastructure outside both mode folders. Do not
combine this organization change with unrelated cleanup of inactive or unused
subagent code. Preserve Prototype behavior during the move.

Generated artifacts stay under `sessions/<session_id>/indicator/`; the
`prototype/` and `quick/` folders organize source code, not generated output.

## API dispatch, outcomes, and progress

- Carry the mode and source through the existing `InternalAgentCommand::Run`
  request.
- Dispatch Prototype and Quick Edit from `src/workflow.rs`.
- Keep CLI behavior on Prototype unless a later task explicitly adds a CLI mode.
- Represent a validated Quick Edit result distinctly from a newly generated
  Prototype contract, while reusing the existing terminal event transport.
- Include the operation/mode in the completion result so the UI can present
  **Apply edit** instead of **Load generated indicator**.
- Add a `quick_edit` progress stage and reuse `contract_validation` for compiler
  progress. Update the frontend progress-stage union, labels, and runtime event
  validation.
- Preserve cancellation, error, session ID, and timeline-link behavior.

## UI behavior

Add a Prototype / Quick Edit selector in the chat. Quick Edit must be disabled
when the editor is empty. Pass the editor's current source through:

```text
EditorWorkspace -> PreviewPane -> AgentChat
```

For a Quick Edit request:

1. Capture the exact source snapshot sent to the server.
2. Send the snapshot and edit instruction.
3. Show the returned code and a before/after diff.
4. Apply only after explicit user action and only if the editor still exactly
   matches the submitted snapshot.
5. If the editor has changed, mark the result as stale and do not apply it;
   allow the user to review or download it.

Use the existing editor undo history for applied changes. The UI's existing
`isAgentStreamEvent` validation and TypeScript event definitions must recognize
the updated completion and progress payloads.

## Implementation areas

- `src/api.rs`
  - Add the defaulted mode and optional source.
  - Validate mode/source combinations and source length.
  - Update progress and completion event contracts.
- `src/main.rs`
  - Register the mode modules and preserve existing CLI defaults.
- `src/workflow.rs`
  - Dispatch by mode and normalize mode-specific outcomes.
- `src/prototype/` (move active Prototype workflow and subagents)
  - Preserve the current Prototype stage order and behavior.
- `src/quick/` (new)
  - Add Quick Edit orchestration, builder, and prompt.
- `src/session.rs`
  - Create private Quick Edit sessions without requiring a specification.
  - Preserve input and output artifacts independently.
- `src/contract_validation.rs` (new)
  - Share package setup, compiler execution, timeout, response validation, and
    diagnostic bounds.
- `src/connectors/opencode_server.rs`
  - Add the restricted Quick Edit task, permissions, and output validation.
- `ui/src/components/EditorWorkspace.vue`
  - Add `.ts` import/download and pass the current editor source.
- `ui/src/components/PreviewPane.vue`
  - Forward source, mode, apply, and download events.
- `ui/src/components/AgentChat.vue`
  - Add mode selection, include source in the request, show progress, and present
    the diff/apply result.
- `README.md`
  - Explain both modes, standalone contract requirements, source handling, and
    compiler-validation limitations.

## Tests and acceptance criteria

### Rust/API

- An omitted mode selects Prototype.
- Existing Prototype requests and stage order remain unchanged.
- Quick Edit requires a source; Prototype rejects an unexpected source.
- The source character limit is enforced.
- Quick Edit dispatches only to its workflow and skips all Prototype-only stages
  and implementation-memory operations.
- A new Quick Edit session can be created without `spec.md`.
- The input artifact remains byte-for-byte unchanged.
- OpenCode cannot edit the input artifact or any file other than the output
  contract, and cannot use shell access.
- A valid output is compiled and returned with the new session ID and path.
- Compiler-invalid output receives at most one bounded correction attempt.
- Compiler infrastructure failures fail without retrying as model feedback.
- Failure and cancellation leave prior sessions untouched.
- A standalone contract from another machine can be processed without any
  original session files.

### UI

- Importing a `.ts` file loads its text into the editor; pasting still works.
- Quick Edit is disabled for an empty editor.
- The request includes the selected mode and exact editor snapshot.
- Completion shows a diff, Apply action, Download action, and timeline link.
- A stale result cannot replace editor changes made during the request.
- Prototype result cards and progress remain unchanged.

### Acceptance

Quick Edit is ready when a user can import or paste a valid standalone
`contract.ts` from another computer, request a targeted change, review the
compiler-validated diff, apply or download the new version, and find the
independent input/output artifacts and timeline in a new session—without any
dependency on or modification to the source computer's session files.

## Non-goals

- Browsing or selecting old server-side session files.
- Directly overwriting a contract in an older session or on the user's computer.
- Reconstructing missing implementation, visual, specification, or test files.
- Running generated TypeScript tests as part of Quick Edit.
- Changing the existing Prototype workflow's behavior.
