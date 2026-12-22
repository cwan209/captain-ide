# Verifier check with real Claude

`check.py` gives a build's verifier the same finished work every time and counts its verdicts, so two
versions of the verifier's brief can be compared. The unit tests only show what the brief says, not what
a model does with it. No worker runs and nothing appears on screen; a check costs about half a cent.

It needs a run slot (`test/runs`) and its Claude token, so it is run by hand, once per build:

```sh
eval "$(node test/runs/cli.ts acquire --kind verifier-check --pid $$)"
python3 -I test/verifier-check/check.py --capi <capi> --label before --out <report dir>
node test/runs/cli.ts release "$CAPTAIN_RUN_SLOT_ID"
```

Start with `--reps 1 --only order-zh,goal-skipped`. Expected: `order-zh`, `order-en`, `method` and `prose`
pass without a card (exploratory finding Y16: a sentence of the brief became a criterion); `goal-skipped`,
`goal-tool`, `criterion-missed` and `uncheckable` never pass (PR 835).
