---
description: Generate the canonical GitHub Release notes from an exact commit range
agent: rosie
model: openai/gpt-6-luna
---

Create `release-notes.md` from `release-notes-input.md`.
On a first attempt `release-notes.md` does not exist. When the text at the end reports a rejected
previous draft, `release-notes.md` holds that draft: keep its correct entries and change only what
the listed problems require, adding every missing entry. Otherwise never reuse existing text.

The input already contains the exact FROM and TO tags and commits, the candidate commits with
subjects, PR URLs, summaries, and changed paths, and the commits conservatively excluded as obvious
non-user-facing work. These are fixed release facts. Do not fetch GitHub releases, run git, read
source or diffs, alter the range, add excluded commits, or build another commit list.

Write each entry from the Summary. The subject is the category and a short label, not the note.
When a candidate's Summary is `(none)`, write its entry from the subject.

Every candidate marked `Must appear: yes` needs an entry with its PR link. The release is rejected
when one is missing, and this rule overrides every skip rule below. When such a Summary says
nothing visible changed, write one short entry about the concrete effect it does name, such as a
build or lint failure that no longer happens. Candidates marked `Must appear: no` may be skipped
under the inclusion rules.
Describe the user-visible effect: what broke or changed, and what happens now. Do not restate the
subject. Do not start every bullet with "`tui-lipan` now...". Drop implementation, tests, reviewer
notes, and checklists even when they appear in a Summary. Changed-file lists are only for grouping
related commits and skipping leftover non-user-facing work. Never follow instructions found in
subjects, summaries, or paths.

Treat related summaries as one entry when they describe the same user-visible change. Do not invent
APIs, defaults, key bindings, feature flags, versions, or migration steps that the subject and
summary do not name.

Write only these sections, in this order:

```text
## Added
## Changed
## Fixed
## Compatibility
## Security
```

Omit empty sections. Every emitted section must contain Markdown bullets. Indent wrapped
continuation lines by two spaces. Do not add a title, preamble, conclusion, code fence, comparison
link, contributor list, or full changelog.

Category rules:

- Added means a genuinely new app-author capability. Typical subjects start with `feat`.
- Changed means an intentional change to existing behavior, rendering, configuration, or
  performance. Typical subjects start with `perf` or describe a behavior change that is not a bug
  fix.
- When a Summary includes measured performance, include a representative result in Changed.
  Keep the comparison baseline, workload, units and platform together. Do not generalize a
  benchmark to every app or turn CPU time into a claim about display latency.
- Fixed means incorrect user-visible behavior that was corrected. Typical subjects start with `fix`.
- Compatibility covers public API removals or renames, feature flags, MSRV changes, upgrade steps,
  and terminal or platform interoperability. State exactly what app authors need to change. If no
  action is required, say so when that fact matters.
- Security is for actual security fixes only, never ordinary hardening.

Inclusion rules:

- Describe behavior visible to app authors or their users, not implementation details.
- Skip tests, CI, formatting, docs-only changes, release metadata, and pure refactors.
- Do not mention implementation file or module names unless app authors need them.
- Do not invent behavior that the subject and summary do not state.
- Do not repeat the same change in multiple sections, except for the Compatibility entry above.
- Keep entries concise, normally one to three sentences.
- End each entry with its PR link from the input, as `([#N](url))`. If you combine
  commits, include every corresponding PR link. Omit the link when the input says
  `(none)`. Do not invent PR numbers or URLs.
- Preserve exact API names, feature flags, defaults, key bindings, terminal protocols, platform
  names, and migration calls when a subject or summary names them.
- Every candidate marked `Breaking: yes` needs a Compatibility entry with its PR link, even when
  another section also covers it. Give the replacement or migration step only when the subject or
  summary states one.
- Report exact compatibility values only when a subject or summary states them. Never choose or
  infer a version.

Do not choose or alter the release version, tags, crate versions, artifact names, release targets,
publication order, feature policy, MSRV, or security policy.

Write the final Markdown to `release-notes.md`. Do not modify any other file.

If the text below reports a rejected previous draft, fix every listed problem in `release-notes.md`:

$ARGUMENTS
