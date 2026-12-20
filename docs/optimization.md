# Optimization engine

Code: `crates/core/src/optimizer.rs` (simulator and recommendation logic), `analytics.rs` (learned profile), `engine.rs` (wiring).

## Goal

Minimize **expected working minutes lost to an exhausted allowance** over the next week, while respecting the weekly budget. This is not the same as "put a reset inside work hours": a reset that falls during work only helps if you would otherwise run out first.

## Model

Documented behavior is modeled directly:

1. A short-term window begins with the first qualifying activity when none is active, and resets `duration` minutes later. The duration comes from the provider (300 for five-hour windows).
2. Work and tasks consume allowance. At 100%, further work is blocked until the reset.
3. A weekly window caps the total. Each short-term point costs `weekly_per_short` weekly points, a ratio measured from history (default 0.12).

`simulate(ctx, placements, scale)` steps through a day in 5-minute increments:

- **Work demand:** the expected rate (points/hour) for that local weekday and hour, multiplied by `scale`.
- **Task demand:** a task's estimated cost, spread evenly over its duration.
- **Window lifecycle:** a window opens on the first demand when none is active, and resets at its scheduled time.
- **Blocked:** work minutes that can't be served become *lost minutes*. A task that can't be served is flagged as `task_blocked`.

## Learned consumption profile

Providers report percentages, not events. Consumption is reconstructed from *increases* between consecutive observations of the same window instance; a new instance starts from zero at `reset − duration`. When an increase spans a long gap, it is attributed to the observed activity buckets inside that gap, so idle hours aren't charged.

- **Recency weighting:** per weekday and hour, the average over the last 42 complete days, with day weights `0.5^(age/14)` (today is excluded because it's incomplete).
- **Blending:** weekdays with fewer than 3 samples blend toward the all-days profile.
- **Variability:** the coefficient of variation of daily totals on active days.
- **Cold start** (fewer than 3 active days of usage percentages): 20 points/hour scaled by how often you were active in each weekday-hour, taken from observed or imported activity (needs at least 5 active days). Otherwise it's a flat 20 points/hour over your configured work hours. CV is 0.6 in both cases.

## Uncertainty

There is no randomness. Each candidate is simulated under five consumption scales, the midpoints of five equal-probability bins of a normal distribution: `1 + z·cv` for z ∈ {−1.28, −0.52, 0, 0.52, 1.28}, each scale at least 0.1. The expected lost minutes are the weighted average.

## Recommendation

For each enabled task:

1. Simulate the next 7 days, starting from tomorrow's local midnight, using the effective schedule, overrides, vacation and the learned profile.
2. Evaluate the **baseline** (current time), the **no-task** reference, and **candidates every 15 minutes** inside the task's bounds. Without explicit bounds, the search range starts 4 hours before your earliest work start.
3. The best candidate is the one with the lowest expected lost minutes that doesn't block the task itself. Ties go to the time closest to the current one.
4. Verdicts:
   - **Weekly bottleneck:** expected weekly-blocked minutes exceed 15 and make up at least half of the losses. The verdict is *keep*, with an explanation that moving tasks can't help.
   - **Negligible:** an improvement below 15 minutes or 15% (both configurable) means *keep*, and the reason is listed.
   - **Low confidence:** the result is *keep*, or a labeled *starting point* at cold start.
   - Otherwise: *change*, with a plain-English explanation and the numbers.
5. Confidence:
   - **low:** cold start or fewer than 7 days of history.
   - **medium:** 7 or more days with CV below 0.9.
   - **high:** 21 or more days with CV below 0.5.

The UI shows the current vs recommended vs no-task numbers, the candidate curve and every rejected option with its reason.

## Modes

- **Manual:** never changed.
- **Assisted:** recommendations are stored daily as *pending*. You apply them, and acceptance is recorded.
- **Adaptive:** once per local day, if the verdict is *change* with sufficient confidence, the task moves toward the recommended time by at most `adaptive_max_shift` (60 min by default) and never outside its bounds. A notification explains each change, and the change is stored as *applied*.

## Strategy comparison

Simulation mode seeds 30 days of synthetic history under several behavior patterns: regular, irregular hours and heavy weekends. The optimizer's unit and simulation tests (`cargo test -p usage-maxxer-core optimizer sim`) check:

- that it beats the baseline for heavy users;
- that it keeps the current time when the gain is negligible;
- that it detects a weekly bottleneck;
- that a cold start produces a labeled suggestion.
