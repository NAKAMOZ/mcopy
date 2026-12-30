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
