# Painting the visible text

[Rendering experiments](../README.md) · [Encoding rows and scrolls](output.md)

## Stop painting below the clip

A multiline label may contain a whole log. A short viewport can expose
only a few lines. [#685](https://github.com/tui-lipan/tui-lipan/pull/685)
limits painting to visible rows. The comparison alternated prebuilt
strings and changed the first character on each line. Before and after
builds agreed on cell hashes for 17,280 cases per build, including buffers
already containing text. A clean blank buffer alone would miss a failure
to erase the previous frame.

The next profile still showed work below the viewport. Reconciliation
was counting wrapped lines to compute the label's final rectangle.

## Stop measuring when the answer is fixed

Once wrapping fixes the width and enough lines fill the allocation, a
longer tail cannot change the allocated rectangle. [#690](https://github.com/tui-lipan/tui-lipan/pull/690)
bounded that calculation. A parent requesting the full content height
can still need an exact count.

Eight alternating blocks compared the first five performance PRs on
`0aa7bf2` with that build plus #690 and [#692](https://github.com/tui-lipan/tui-lipan/pull/692).
We timed dispatch through hosted acknowledgement with a controlled clock
at 80 × 24. The separate output change in #692 concerns terminal presentation.
Before and after builds matched 2,520 frame dumps across mixed scripts,
overflow modes and resizes.

| Input | Before µs | After µs | Paired speedup |
| --- | ---: | ---: | ---: |
| 20 wrapped log lines | 21.93 | 22.22 | 0.99× |
| 1,000 wrapped lines | 361.77 | 20.18 | 17.93× |
| 10,000 wrapped lines | 3,362.15 | 52.46 | 64.14× |
| 10,000 wrapped lines in a fresh string | 3,372.75 | 69.55 | 48.36× |
| 10,000 fitting ASCII lines | 50.49 | 50.16 | 1.01× |
| 1,000 fitting mixed CJK lines | 22.42 | 22.95 | 0.98× |

The fitting cases had little expensive wrapping to skip. Input construction
and hashing can still scale with length. An earlier prototype also capped
the simple scanner and pushed fitting mixed CJK from 22.71 to 27.72 µs.
Keeping the cap at the final rectangle reduced that penalty. A compiler
inlining hint helped in one build but the effect varied with linked code,
so we left it out.

## Preserve an overlay in the gap

The [partial painter](https://github.com/tui-lipan/tui-lipan/pull/694)
skips clipped text leaves and reuses uniform blank padding. Suppose rows
4 and 6 change and a notice covers row 5. Joining the two updates into
one paint pass also touches row 5. Checking the notice against just the
two original rows lets the base paint erase it.

[#696](https://github.com/tui-lipan/tui-lipan/pull/696) checks overlays
against the same half-open bands the painter visits. Both stages walk the
sorted rows directly, avoiding two temporary lists. A regression case
needs an overlay **inside the gap**. Testing only an overlay on a dirty row
would miss the defect.

## Check live labels separately

[#697](https://github.com/tui-lipan/tui-lipan/pull/697) compares retained
spans directly during reconciliation. This removes repeated hashing when
a live source changes. The joint comparison of #696–698 found no clear
latency change for the two live-label builds. The [ordinary app](latency.md)
and the live app ask for different amounts of work.
