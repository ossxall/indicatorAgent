# Indicator Catalog Tool

This read-only tool matches indicator names and aliases against `catalog.md`.
It does not access the network and does not infer a definition for an unmatched
term.

## Entry policy

- Add an entry only when its name, formula, and any stated defaults have been
  reviewed.
- Preserve the distinction between calculation parameters and visual guides.
- State when a default is common rather than universal, and cite the reference.
- Add aliases as exact names or phrases; avoid broad words that can match
  unrelated prose.

The application depends on this crate by path and supplies matching entries to
Interpreter as reference context. A catalog match is evidence for interpreting
a request, not proof that the user wants to create an indicator.
