# Large collections

Design proposal for the [roadmap](../../ROADMAP.md). Scrolling a few rows
or appending a single entry should take work proportional to the visible
or changed data.

## Tables

[Windowed automation](../automation.md#large-tables) already limits which
cells appear in the semantic tree. The next step is to let
[Table](../widgets/data.md#table) request a range of data from the application
while keeping the existing in-memory API.

The application owns sorting, filtering and fetching. Tag requests with
the current query generation and discard late results from older queries.
Keep focus and edits attached to stable row and column IDs. Preserve logical
counts for assistive tools even when only a few pages are loaded.

## Logs and trees

Share unchanged chunks between rolling log snapshots. A paused view keeps
its entries until it resumes. Preserve contiguous snapshots for existing
callers. For trees, track which branches changed so a collapsed subtree
can be updated without rebuilding unrelated rows.

## First test

Scroll a table with a million logical rows, change the sort order during
a fetch and return the old page last. Verify that the draft stays with its
record. Count requested rows, retained pages and semantic nodes at two data
sizes with the same viewport. Bound memory by the configured page cache and
the state needed for active edits.
