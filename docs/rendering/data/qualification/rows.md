# Hosted row updates — ASCII follow-up

Median µs per update. A negative paired change means less time. These are two revisions of the same framework. PTY delivery, ANSI and display are outside the timer.

| Content | Live rows | afb1f8fc | This revision | Paired change |
| --- | --- | ---: | ---: | ---: |
| unchanged | one | 7.98 | 6.81 | -14.4% |
| unchanged | all | 7.93 | 6.77 | -14.1% |
| ab | one | 8.06 | 6.92 | -13.9% |
| ab | all | 8.61 | 7.48 | -12.9% |
| abc | one | 8.12 | 6.99 | -13.7% |
| abc | all | 11.84 | 10.63 | -9.6% |
| counter | one | 8.15 | 6.99 | -14.1% |
| counter | all | 11.88 | 10.76 | -9.3% |
| sparse | one | 8.12 | 6.97 | -13.8% |
| sparse | all | 9.46 | 8.31 | -11.8% |
| style | one | 8.18 | 7.58 | -6.9% |
| style | all | 12.30 | 11.83 | -3.9% |
| mixed | one | 134.62 | 6.97 | -94.8% |
| mixed | all | 118.30 | 30.52 | -73.7% |
| mixed_static | one | 134.47 | 6.35 | -95.3% |
| mixed_static | all | 135.05 | 6.32 | -95.3% |
| mixed_sparse | one | 134.70 | 6.67 | -95.0% |
| mixed_sparse | all | 137.04 | 14.36 | -89.4% |
| mostly_ascii | one | 58.33 | 6.77 | -88.4% |
| mostly_ascii | all | 62.55 | 19.32 | -68.8% |
| wide | one | 66.74 | 7.09 | -89.4% |
| wide | all | 48.83 | 37.95 | -21.8% |
| combining | one | 179.51 | 172.46 | -2.7% |
| combining | all | 161.07 | 153.99 | -3.8% |
| emoji | one | 283.19 | 281.68 | -1.2% |
| emoji | all | 266.06 | 265.61 | -1.0% |
| short_ab | one | 7.83 | 6.68 | -14.4% |
| short_ab | all | 8.50 | 7.34 | -13.0% |
| short_abc | one | 7.94 | 6.80 | -14.2% |
| short_abc | all | 13.17 | 12.04 | -8.3% |
| padded_ab | one | 8.09 | 6.90 | -14.3% |
| padded_ab | all | 8.69 | 7.54 | -13.0% |
| padded_abc | one | 8.24 | 7.05 | -14.2% |
| padded_abc | all | 14.92 | 13.70 | -8.0% |
