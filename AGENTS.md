# Agent instructions

- Always write text in English. This applies to all text created or modified by agents, including UI copy, labels, logs, error messages, comments, documentation, and responses.
- Preserve existing non-English text unless the task explicitly asks to translate or modify it. When modifying such text, use English unless the task requires otherwise.
- For structured communication between the orchestrator and subagents, or between subagents, define typed Rust contracts with `serde` and `schemars` when a machine-readable contract is needed. Serialize and deserialize payloads through those types, and provide the generated JSON Schema to the communicating agents. Keep unstructured, free-form exchanges as prose; do not add schemas when they are not useful.

# UI instructions

When working in `/ui`, use the Nuxt UI components documentation as the primary reference for choosing and implementing UI components:
https://ui.nuxt.com/docs/components

Follow the documented component APIs, props, slots, and accessibility guidance. Adapt examples to this project's existing Vue/Vite setup; do not add Nuxt-only dependencies unless the task explicitly requires them.
