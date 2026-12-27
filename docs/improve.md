# Proposal: Quick Edit Mode

## Goal

Add a **Quick Edit** mode for making focused changes to an existing `contract.ts`.
The existing **Prototype** mode remains the default and continues to create an
indicator from a natural-language request.

Quick Edit operates on the contract currently loaded in the editor. It must not
silently replace the original session file or overwrite newer unsaved editor
content.

## Current limitation

The current workflow treats each request as a new indicator specification:

```text
Request
  -> Interpreter
  -> optional BabelAgent
  -> specIndicator
  -> specBuilder
  -> contractBuilder
  -> compiler validation
```

That route is intended for prototyping, not targeted edits. It can reject an edit
request or regenerate more of the implementation than the user intended.
`contractBuilder` also expects a saved specification and generated implementation
files; it is not currently an editor for a standalone existing contract.

## Proposed user flow

```text
Editor source + edit instruction
              |
              v
      Quick Edit workflow
      - create an isolated session copy
      - request a minimal contract change
      - compile and, if needed, correct
              |
              v
     Return validated contract
              |
              v
       User applies the edit
```

The Prototype route remains unchanged:

```text
Request -> Interpreter -> optional BabelAgent -> specIndicator
        -> specBuilder -> contractBuilder -> compiler validation
```

For the first version, users can load a previously generated contract into the
editor from its saved chat artifact and then start a Quick Edit. Selecting a
server-side session file directly is out of scope.

## Request contract

Extend the chat request with:

- `mode`: `prototype` or `quick_edit`.
- `contract_source`: optional source text, required for `quick_edit`.

Default omitted `mode` to `prototype` to preserve compatibility with existing
clients. Validate the edit instruction and source size at the API boundary.
Quick Edit should use the current user instruction and supplied source as its
primary inputs; it should not infer a target from an arbitrary filesystem path.

## Workflow and builder

Add a dedicated Quick Edit workflow rather than branching the existing prototype
steps internally. It should:

1. Validate the request mode and contract source.
2. Create a private session directory and save a working copy of the input
   contract under `indicator/contract.ts`.
3. Start a restricted OpenCode builder session with the edit instruction and
   contract context.
4. Permit edits only to that session's `indicator/contract.ts`; deny shell access.
5. Compile the resulting source with the existing `/compiler` stdin entry point.
6. If compilation fails, provide bounded compiler diagnostics for a limited
   correction attempt.
7. Return the validated source to the UI without changing the prior session's
   files.

The Quick Edit prompt should instruct the builder to make the smallest change
that fulfills the request, preserve unrelated behavior and public interfaces,
and avoid inventing indicator behavior. It may use `open-charts-generator` for
chart API guidance where needed.

The current compiler invocation and diagnostic bounding are private to
`src/subagents/contract_builder/workflow.rs`. Make them reusable for both
builders, for example by extracting a shared contract-validation module.

## UI behavior

Add a Prototype / Quick Edit mode selector to the chat. Quick Edit should be
unavailable when the editor has no source.

Pass the editor source through the existing component chain:

```text
EditorWorkspace -> PreviewPane -> AgentChat
```

Quick Edit requests should include a snapshot of the editor contents. On success,
show the result as an **Apply edit** action, distinct from the existing
**Load generated indicator** action. Applying should replace the editor contents
only after validation succeeds.

If the editor contents differ from the submitted snapshot when the result
arrives, warn the user and do not silently overwrite those newer changes. A
diff view is recommended if it fits the initial UI scope; at minimum, make the
replacement explicit and reversible through the editor's undo history.

## Progress and results

Report Quick Edit and contract-validation progress through the existing streamed
event mechanism. The UI should identify Quick Edit results as edits, while
continuing to display the session timeline link.

Persist mode, stage events, compiler attempts, and outcome in the session log.
Do not store the full input source in event fields when the session artifact
already provides the needed audit trail.

## Likely change areas

- `src/api.rs`
  - Add the request mode and optional source.
  - Validate Quick Edit inputs and carry the new fields through the internal
    process command.
  - Add or adapt progress and terminal result events.
- `src/main.rs`
  - Dispatch by mode while preserving the existing Prototype behavior.
  - Handle Quick Edit success, cancellation, and failure in session status and
    final UI events.
- `src/quick_edit.rs` (new)
  - Orchestrate the isolated edit and validation flow.
- `src/session.rs`
  - Add a helper to create a private Quick Edit session directory without
    requiring `spec.md`.
- `src/subagents/quick_edit_builder/` (new)
  - Add the focused edit prompt and builder workflow.
- `src/subagents/contract_builder/workflow.rs` or a shared validation module
  - Reuse compiler invocation and bounded diagnostics.
- `src/connectors/opencode_server.rs`
  - Add a narrowly scoped Quick Edit task/permission configuration if the
    existing task abstraction cannot represent the new builder.
- `ui/src/components/EditorWorkspace.vue`
  - Provide the current editor source and protect edits made while a request is
    in progress.
- `ui/src/components/PreviewPane.vue`
  - Forward source, mode state, and apply events between the editor and chat.
- `ui/src/components/AgentChat.vue`
  - Add mode selection, include source in the request, and present an explicit
    apply-edit result.
- `README.md`
  - Document both modes, their inputs, and the fact that compiler validation
    does not run generated tests.

## Tests

Add coverage to verify that:

- An omitted mode still selects Prototype.
- Prototype continues to invoke its current stages in the existing order.
- Quick Edit requires a source and never invokes `Interpreter`, `BabelAgent`,
  `specIndicator`, `specBuilder`, or implementation-memory lookup.
- The builder can edit only the isolated session contract and cannot use shell
  access.
- Valid edits pass compiler validation and are returned to the UI.
- Invalid edits receive bounded diagnostics and only the configured number of
  correction attempts.
- Failure or cancellation leaves the original contract untouched.
- The UI does not apply a stale result over editor changes made during the run.

## Non-goals for the first version

- Listing or browsing server-side session contracts in the UI.
- Directly overwriting a contract in an older session.
- Running generated TypeScript tests as part of Quick Edit.
- Replacing or changing the Prototype workflow.

