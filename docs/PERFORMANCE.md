# Copy benchmarks

## Reproduction

Use an existing scratch directory on the drive or share being measured.
Each trial creates its own temporary source and destination there. Run on an
idle machine and record cache conditions, build profile and worker count.

```powershell
cargo build --locked --example measure
foreach ($root in 'target', 'D:\') {
    foreach ($shape in 'small', 'large', 'deep') {
        target/debug/examples/measure.exe $root $shape -j 4 --repeat 3
    }
}
```

Small creates 2,048 × 4 KiB, large creates 4 × 16 MiB and deep creates
48 directories with 8 × 4 KiB each. The deterministic byte pattern depends
on file number and depth. Each child measures one full copy and then a fresh
copy cancelled from its first completed regular file callback. Timing
includes discovery and preparation. Peak process working set includes fixture
generation. CSV output reports individual trials. Tables show column medians.

## P01 baseline

Windows 10.0.26300, 12 logical processors, rustc 1.99.1, debug build, engine
df83a29, local NVMe SSD and SATA HDD, 2026-12-30. Warm OS caches, no forced
flush. Rates include write caching and cannot be used as sustained device
bandwidth. For example one HDD large copy fell to 80 MiB/s. No test share
was mounted. Run the same commands with a writable UNC root for SMB.

| Volume | Shape | Workers | First file ms | Peak KiB | MiB/s | Cancel ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| SSD | Small | 4 | 168.475 | 12188 | 11.761 | 5.582 |
| SSD | Large | 4 | 21.418 | 13872 | 2781.291 | 5.117 |
| SSD | Deep | 4 | 441.117 | 11156 | 2.765 | 0.899 |
| HDD | Small | 4 | 101.037 | 11564 | 17.261 | 2.83 |
| HDD | Large | 4 | 17.054 | 13912 | 3692.975 | 1.306 |
| HDD | Deep | 4 | 187.598 | 11048 | 5.83 | 1.206 |

## P02 bounded scan

Same setup with `--stream` appended to each invocation. The pull queue
stops scanning at 128 entries and drains before asking for another batch.
Memory also includes one directory cursor per ancestor and the failure list.
Directory decisions follow descendants across batches.

| Volume | Shape | Workers | First file ms | Peak KiB | MiB/s | Cancel ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| SSD | Small | 4 | 12.515 | 11176 | 12.837 | 0.348 |
| SSD | Large | 4 | 20.042 | 14092 | 3090.593 | 3.308 |
| SSD | Deep | 4 | 72.166 | 11224 | 3.12 | 0.323 |
| HDD | Small | 4 | 6.778 | 10992 | 17.836 | 0.249 |
| HDD | Large | 4 | 17.178 | 14012 | 3628.982 | 1.683 |
| HDD | Deep | 4 | 24.888 | 11160 | 6.423 | 0.329 |

For small files the first completion moved from 168 to 13 ms on SSD and
101 to 7 ms on HDD. Peak working set fell by 1,012 and 572 KiB respectively.
Large-file peaks rose slightly. Direct copies offer this mode explicitly.
Full planning remains useful for whole-volume space checks and known totals.

## P03 worker limits

Repeat P01 with `-j 1`, `-j 12`, `-j 24` and finally omit `-j`. Fixed
runs used the P02 engine and include some concurrent build activity on
the SSD. The earlier P01 table supplies the four-worker comparison. The
automatic trials below used the final scheduler. These exploratory samples
include cache and system load variation. They cannot isolate scheduler effects.

| Volume | Shape | Workers | First file ms | Peak KiB | MiB/s | Cancel ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| SSD | Small | 1 | 182.497 | 12240 | 5.102 | 4.437 |
| SSD | Large | 1 | 16.615 | 11460 | 1317.469 | 0.033 |
| SSD | Deep | 1 | 528.01 | 11064 | 1.639 | 1.533 |
| HDD | Small | 1 | 77.888 | 11744 | 9.833 | 2.598 |
| HDD | Large | 1 | 12.68 | 11476 | 1583.931 | 0.063 |
| HDD | Deep | 1 | 161.907 | 10920 | 4.592 | 1.157 |
| SSD | Small | 12 | 291.225 | 12592 | 8.475 | 6.968 |
| SSD | Large | 12 | 58.092 | 13980 | 1045.806 | 3.569 |
| SSD | Deep | 12 | 820.158 | 11600 | 1.649 | 1.617 |
| HDD | Small | 12 | 94.538 | 11776 | 21.793 | 4.477 |
| HDD | Large | 12 | 21.083 | 13960 | 2973.232 | 3.08 |
| HDD | Deep | 12 | 171.937 | 11444 | 6.202 | 1.146 |
| SSD | Small | 24 | 147.886 | 12664 | 15.761 | 5.013 |
| SSD | Large | 24 | 21.711 | 13972 | 2843.433 | 0.292 |
| SSD | Deep | 24 | 414.387 | 11876 | 2.993 | 2.973 |
| HDD | Small | 24 | 80.346 | 12144 | 22.914 | 7.416 |
| HDD | Large | 24 | 16.515 | 13948 | 3644.273 | 0.232 |
| HDD | Deep | 24 | 138.546 | 11768 | 7.724 | 2.23 |

Automatic mode, with the worker column showing the ceiling

| Volume | Shape | Workers | First file ms | Peak KiB | MiB/s | Cancel ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| SSD | Small | 24 | 98.821 | 12636 | 18.115 | 4.159 |
| SSD | Large | 24 | 19.195 | 13968 | 3196.947 | 3.152 |
| SSD | Deep | 24 | 332.58 | 11796 | 3.686 | 1.09 |
| HDD | Small | 24 | 65.727 | 12200 | 23.776 | 2.742 |
| HDD | Large | 24 | 14.719 | 13980 | 4204.745 | 1.262 |
| HDD | Deep | 24 | 135.312 | 11756 | 7.27 | 0.708 |

An initial ceiling of eight gave small-file rates of 11.47 and 15.16 MiB/s
on SSD and HDD. The higher fixed widths helped small files on both drives,
so automatic mode samples 4, 8, the CPU-based ceiling and 2 workers on
successive 128-item windows of small files. It keeps the faster width,
preferring fewer workers within 5%. Large files use the ceiling directly.
Small-file medians reached 18.12 and 23.78 MiB/s, though the deep HDD case
was slower than fixed 24. No network measurements were available.

Run `cargo test --locked --test workers -- --nocapture` to check five
concurrent roots, 40 subdirectories and 40 files. At widths 1 and 4 the
observed peaks for scanning, directory creation and copy were 1/1/1 and
4/4/4. Aggregate peaks were 1 and 4 tasks with 2 and 8 open data file
handles. The example reports these counters on stderr. Directory cursors
and OS-internal handles are outside the data file counter.
