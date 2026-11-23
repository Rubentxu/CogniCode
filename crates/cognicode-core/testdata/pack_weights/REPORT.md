# The weights of the adaptive pack and the signal of proximity, over real trees

The pack of an adaptive selection weighs four signals —the name, the
PageRank of the neighbourhood, the closeness to a seed and how many symbols
depend on the candidate— and the weights are declared per mode
(`SelectionPolicy::for_mode`). The evaluation that ships with the product
measures them over a small synthetic corpus and says so: it is "small,
synthetic and homogeneous on purpose", and "the refactor and architecture
weights are declared, not searched".

This report is the measurement over real code that the declaration was
waiting for. It says which mode holds over real trees, which one does not,
and what was done with the proximity.

## The corpus

Three subtrees of this repository, read at the revision
`092a82776fece22cf89fccbe1bd43930b570ea12`, and eighteen requests written by
hand against them:

| tree | path | requests |
| --- | --- | --- |
| `app` | `crates/cognicode-core/src/application` | 7 |
| `cli` | `crates/cognicode-cli/src` | 6 |
| `mcp` | `crates/cognicode-core/src/interface/mcp` | 5 |

Six requests per mode —`diagnose`, `refactor`, `architecture`— and fifty
symbols of truth in total: fourteen in diagnose, thirteen in refactor and
twenty-three in architecture. The corpus is
[`corpus.json`](corpus.json), and every case carries the label that says why
its truth is the truth it is.

**The rule of the label.** The truth of a request is the set of symbols a
reader of that request needs and does not already have. It was written by
reading the declaration of each symbol in the tree and asking whether the
request can be answered without it; a symbol that only shares a word with
the request is not in the set. A request that names a symbol anchors the
pack on it, and the anchored symbol is never part of the truth —the request
already carried it, so it is also left out of the denominator of the
precision.

**The trees are real code.** The corpus was written against this repository
at the revision above, and it names that revision: every measurement prints
it, so a number always says which tree it was read from. The ground truth
names the file of every symbol, so a symbol that moved is a miss and not a
near miss.

## The instrument

The harness is
[`crates/cognicode-core/tests/it/adaptive_pack_real_tree.rs`](../../../tests/it/adaptive_pack_real_tree.rs).
It builds the graph of each tree with the product's own analyzer, freezes it
as a snapshot, and reads the packs of every arm over the same graph, so the
only thing that changes between arms is the policy.

```text
cargo test -p cognicode-core --test it adaptive_pack_real_tree -- --ignored --nocapture
```

The measurement builds three graphs of real trees and reads hundreds of
packs, so it is not part of the suite: it is a command asked on purpose.
The budget is the default of the product (2000 tokens) counted with the
exact tokenizer of the product (`lexical-v1`), so the items of a page are
items and not bytes.

Four arms per mode:

| arm | what it is |
| --- | --- |
| `IDF only` | the name alone: the lexical weight, the graph never walked, no diversity and no role bonus |
| `PPR only` | the walk alone: the PageRank weight, the name never weighed, no diversity and no role bonus |
| `hybrid` | the policy of the mode |
| `hybrid - proximity` | the policy of the mode with the weight of the proximity set to zero |

## The instrument this measurement does not touch

The measurement does not touch `scripts/measure/context_pack_ab.py`. That
instrument drives the `pack` goal over a session of the MCP server, and the
surface cannot express the arms this measurement needs: the goal takes a
mode, and the mode fixes the weights, so a session can be asked for the
policy of a mode and not for the name alone, the walk alone or the policy
without the weight of the proximity. The harness of this report is the
deterministic equivalent over the same application layer, and it is the one
that can hold the arms. The other branch that touches that instrument
(`feat/perf/cgh-106-pack-eval`, revision `82ae91e5`) keeps its own version
of it, and there is no conflict to integrate: this branch does not change
it.

## The numbers

Mean over the six requests of the mode. The recall is the share of the
truth of the request that the page carried; the precision is the share of
the page that was of the truth; the last column counts the truth symbols
the whole mode found, out of the symbols its corpus holds.

### diagnose — 6 requests, 14 symbols of truth

| arm | recall | precision | items per page | truth found |
| --- | --- | --- | --- | --- |
| IDF only | 0.500 | 0.040 | 25.5 | 6/14 |
| PPR only | 0.722 | 0.130 | 13.8 | 9/14 |
| hybrid | **0.750** | 0.082 | 21.5 | **10/14** |

The policy of the mode finds more of the truth than the name alone: ten of
the fourteen symbols against six. It buys them with six more items per page
than the walk alone delivers, and pays for them in precision (0.082 against
0.130). Against the walk alone the difference is one symbol (ten against
nine), and the second corpus of the cross-check below puts it the other way
round (ten against twelve). The two corpora disagree by one or two symbols
out of fourteen and nineteen, so what this measurement sustains about the
diagnose mode is that the hybrid beats the name alone, and not that it
beats the walk alone.

### refactor — 6 requests, 13 symbols of truth

| arm | recall | precision | items per page | truth found |
| --- | --- | --- | --- | --- |
| IDF only | **0.694** | 0.053 | 24.8 | **8/13** |
| PPR only | 0.194 | 0.046 | 12.2 | 3/13 |
| hybrid | 0.333 | 0.050 | 15.2 | 5/13 |

The mode does not hold: the policy finds five of the thirteen symbols where
the name alone finds eight, and the walk alone finds three. The declared
weights of the mode —impact over who depends on a symbol— push the hubs of
the tree to the top of the page, and over a real tree the hubs are the test
functions. The cross-check below repeats the finding over another corpus
(five of sixteen against six for the name alone).

### architecture — 6 requests, 23 symbols of truth

| arm | recall | precision | items per page | truth found |
| --- | --- | --- | --- | --- |
| IDF only | 0.167 | 0.023 | 27.5 | 4/23 |
| PPR only | 0.181 | 0.042 | 17.7 | 4/23 |
| hybrid | 0.125 | 0.027 | 18.2 | 3/23 |

The mode does not hold either, but by less: the policy finds three of the
twenty-three symbols where either signal alone finds four, and two of the
six requests of the mode are answered by nothing under any arm.

### The proximity

| mode | items of the pages that entered by `call_proximity` | truth symbols the weight decided |
| --- | --- | --- |
| diagnose | 23 of 129 | 0 of 14 |
| refactor | 38 of 91 | −2 of 13 (with the weight on the mode finds 3, without it 5) |
| architecture | 44 of 109 | 0 of 23 |

The signal is not inert in the pool: it proposes a fifth of the items of a
page. It is inert in the outcome: with the weight on it brought no symbol
of the truth that the other signals did not bring, and in the refactor mode
it cost two of the thirteen.

## The decisions

### The proximity is retired

The weight of the proximity is zero in every mode. The signal is still
computed and still published —the item carries its reason, `call_proximity`,
and the weight is part of the answer —but it no longer decides the order.

The freed weight is not given to another signal. The weights are relative,
the score is their weighted mean and only the ratios matter; the ratios
between the surviving signals are the ones that were measured, and giving
the weight to any of them would change a ratio that no measurement
supports.

### The diagnose weights stay, with a caveat

The hybrid finds more of the truth than the name alone in both corpora (ten
of fourteen and ten of nineteen, against six and seven), and the numbers of
the synthetic corpus of the evaluation still hold with the proximity retired
(the ablation `- proximity` is now a no-op by construction and reports the
same numbers as the hybrid). The search that produced them is unchanged, and
the grid now also tries the zero weight of the proximity, which the search
keeps among the best policies.

The caveat is that the hybrid does not beat the walk alone in both corpora
(one symbol in one, two in the other): the diagnose weights are not
separated from the walk-only policy by a corpus of this size. They stay
because they are the weights a search with a held-out check kept, and
because they are above the name alone in every corpus measured here.

### The refactor and architecture weights stay declared

They were declared, and the real trees do not sustain a search of them
either. The search over the real corpus trains on four requests of the mode
and is checked on the two it never saw, over a grid of twenty-seven
policies:

| mode | the declared weights | the best on the train | the second and third on the train |
| --- | --- | --- | --- |
| refactor | train 0.078, held-out 0.100 | train 0.106, held-out 0.139 | train 0.093, held-out 0.081 |
| architecture | train 0.067, held-out 0.000 | train 0.104, held-out 0.000 | train 0.104, held-out 0.000 |

The order does not travel. In the refactor mode the best policy of the
train wins on the held-out, but the second and the third —a hundredth of
F1 behind on four requests— lose to the declared weights on the two they
never saw. In the architecture mode every policy of the grid scores zero on
the held-out: the corpus cannot say anything about the weights of that
mode, so there is nothing to find.

The difference between two policies of the refactor mode is of the order of
one symbol out of thirteen, and six requests per mode cannot separate a grid
of weights. What would sustain the search is a corpus of about thirty
labelled requests per mode, with the same rule of the label.

So the weights stay declared, and the deficit is recorded rather than
hidden: **over real trees the refactor policy finds five of the thirteen
symbols of its mode where the name alone finds eight —and five of the
sixteen of the cross-check where the name alone finds six— and the
architecture policy finds three of the twenty-three where either signal
alone finds four.** The numbers are in the repository and the command that
produces them is above, so the next corpus can be measured against them.

The first thing to check when that corpus exists is the policy the search
kept here: the name at 0.15, the PageRank of the neighbourhood at zero and
the impact at 0.25, which was the best of the grid on the four requests of
the train and held on the two it never saw (0.087 and 0.120 against 0.078
and 0.100 of the declared weights). It was not adopted because a grid of
twenty-seven policies over six requests finds one like that by chance, and
because its PageRank weight of zero contradicts the purpose of the mode.

## The cross-check with a frozen corpus of another revision

The corpus of this report is not the only one. The frozen corpus of the
retrieval evaluation —22 requests over the same three trees, written by
hand at the same revision— lives in the branch
`feat/perf/cgh-106-pack-eval` (revision `82ae91e5`) at
`crates/cognicode-core/testdata/pack_eval/corpus.json`. The same harness
measures it, with the corpus named from the outside:

```text
PACK_WEIGHTS_CORPUS=<path to pack_eval/corpus.json> \
  cargo test -p cognicode-core --test it adaptive_pack_real_tree::the_measurement_over_the_real_trees \
  -- --ignored --nocapture
```

The corpus of that branch holds twenty-two requests over the same three
trees —eighteen with a truth and four negative, where the right answer is
that the tree holds nothing about the request— and thirty-five symbols of
truth. The same harness measures it:

| mode | requests | symbols of truth | IDF only | PPR only | hybrid |
| --- | --- | --- | --- | --- | --- |
| diagnose | 11 | 19 | 7/19 | 12/19 | 10/19 |
| refactor | 7 | 16 | 6/16 | 4/16 | 5/16 |

The four negative requests are answered with eighteen to twenty-one items
each; the harness reports them apart, because the truth of a negative
request is empty and it cannot be averaged with the rest.

Two things survive the two corpora. The proximity decides nothing in either
of them. And the refactor mode is below the name alone in both of them: five
of thirteen and five of sixteen, against eight of thirteen and six of
sixteen. The diagnose mode is above the name alone in both of them, but its
place against the walk alone is decided by one or two symbols and the two
corpora do not agree on it.

## The limits of this measurement

- **The corpus is small.** Six requests per mode and fifty symbols of truth.
  A difference of one symbol is visible; a difference of a tenth of a symbol
  is not. Every claim here is a count of symbols, with its denominator.
- **The trees are three subtrees of one repository.** They are real code,
  but they are the code of a product, not of a hundred repositories. A
  tree with a different shape —a monorepo, a library with no CLI, a
  service without a domain layer— is not in the corpus.
- **The truth is the minimum a reader needs**, not everything that could be
  relevant. A wider truth would raise the recall of every arm; the
  comparison between the arms would not change, because every arm is read
  against the same truth.
- **The pages are pages of a budget of 2000 tokens.** A bigger budget
  delivers more items and more of the truth, and the arms would still be
  read against the same budget.
- **The precision is low everywhere** (0.023 to 0.130). Over a real tree
  the pack answers with the neighbourhood of the request, and most of that
  neighbourhood is not what the reader asked for. This is a property of the
  product measured over real code, not of the arms.
