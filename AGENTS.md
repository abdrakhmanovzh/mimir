# Rules
- Do not add comments
- Testing:
  - Prefer end-to-end / integration tests for features and real user flows over granular unit tests.
  - Do not write unit tests for trivial constructors, builders, getters, field assignments, or one-line predicates/wrappers.
  - Reserve unit tests for non-trivial pure logic, parsers, security boundaries, and invariants; prefer property-based or table-driven invariant checks over one-test-per-case sprawl.
  - Do not duplicate the same behavior across unit and integration layers.
