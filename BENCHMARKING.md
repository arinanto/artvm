# Benchmarking ArtVM

How to measure ArtVM from version to version, and how to put those numbers
beside host runtimes, without relying on wall clock alone or on a workload that
changes from run to run.

The suite is built around one deterministic benchmark: the C program in the
companion `artisa-c` project at `examples/benchmark.c`, assembled as
`benchmark.artim`. It uses fixed data and fixed loop counts, reads no devices
and no entropy, and retires **5,408,058,589 guest instructions** on every run.
The same six phases have straight JS and Python ports for cross-runtime
context.

## 0. What is in the suite

| Phase | Fixed work | What it exercises |
|---|---|---|
| `alu` | 30,000,000 iterations of 64-bit multiply/add/xor/shift | register ALU, immediate and variable shifts |
| `sort` | 300 heapsorts over 4,096 64-bit values | loads/stores, comparisons, calls, branches |
| `sieve` | 240 sieves up to 65,536 | byte memory traffic and branchy loops |
| `crc` | 1,500 passes over a 16 KiB buffer of FNV-1a | byte loads and 64-bit multiplies |
| `fp` | 650 32×32 double matrix multiplies | floating-point arithmetic |
| `fib` | recursive `fib(35)` | calls, returns and stack traffic |

The program prints seven 16-digit hex lines: one checksum for each phase followed
by a digest of the six. A correct run prints:

```
81da025cd174b54c
1a066f05257e4ddc
000000000017f520
51d28ea3f4f6bfdb
0000000000f7a8c1
00000000008cccc9
1cb963c6bdf14fca
```

Always check all seven lines and the VM's `Cycles:` value before trusting a
timing.

This suite replaces the earlier microbenchmarks (`t_bench`, `regbench`) and the
RSA-2048 keygen workload. The microbenchmarks covered only a single instruction
shape; RSA did a variable amount of work because key generation searches for
random primes. Here every run executes the same instructions and takes the same
branches.

## 1. What you are measuring

| Column | Meaning |
|---|---|
| guest instructions | the `Cycles:` field in the final dump — instructions retired by the guest |
| host instructions | the platform counter for the whole process |
| host cycles | the platform counter for the whole process |
| wall time | elapsed time reported by `perf` or the shell |
| insn/guest | host instructions ÷ guest instructions |
| cycles/guest | host cycles ÷ guest instructions |
| IPC | host instructions ÷ host cycles, within one invocation |

For comparing ArtVM builds, keep the same `benchmark.artim` image and record
**guest instructions, insn/guest, cycles/guest, wall time and host counters**.
For comparing host runtimes, wall time and host cycles/instructions are the
comparable columns; there is no meaningful guest-instruction count for Node or
Python.

IPC is a ratio, not a score. Removing independent interpreter overhead can make
IPC fall while both cycles and wall time improve, so use it only to explain a
change in the other columns.

The binary ships two interchangeable engines: the **tail-call threaded engine**
is the default, and `--dispatch` (accepted by `run` and by `asm --run`) selects
the legacy switch loop. Both retire the same guest instructions, traps and
dumps, so the guest count and checksums are identical; record which engine
produced a number.

## 2. Requirements and building it

- A Rust toolchain (`cargo`), and the ArtVM repo checked out.
- A host counter. On Linux that is `perf` (Debian/Ubuntu `linux-perf` or
  `linux-tools-$(uname -r)`). Availability and permission vary by kernel, CPU
  and VM — see §6. Without a working counter, record guest instructions and
  wall time.
- The companion `artisa-c` checkout to build `benchmark.artim` (or a prebuilt
  copy of that exact image).

Build ArtVM and the benchmark image:

```sh
# ArtVM
git clone git@github.com:arinanto/artvm.git
cd artvm
cargo build --release
ARTVM=$PWD/target/release/artvm

# benchmark.artim, from the companion artisa-c checkout
cd ../artisa-c
./cproc/cproc -S -o /tmp/benchmark.ql examples/benchmark.c
./alink.sh -o /tmp/benchmark.asm /tmp/benchmark.ql
"$ARTVM" asm /tmp/benchmark.asm -o /tmp/benchmark.artim
```

Run it with a budget above the fixed guest count, otherwise the VM stops on the
budget instead of `hlt`:

```sh
"$ARTVM" run /tmp/benchmark.artim -c 20000000000
```

The dump must report `Cycles: 5408058589` and the program must print the seven
checksum lines above. If the guest count differs, the image is not the
benchmark this guide assumes.

The correctness smoke test is separate from the benchmark:

```sh
"$ARTVM" asm asm/examples/validation.asm --run | grep R30
# R30: 0x0000000000007fff  means all thirteen instruction-class tests passed
```

The JS and Python ports use the same six phases and constants. JS uses `BigInt`
with a 64-bit mask; Python masks its arbitrary-precision integers to 64 bits.
Both must produce the same seven checksums.

## 3. The measurement

Pin one core and run each implementation in its own `perf` invocation. Use a
budget that lets ArtVM finish; 20,000,000,000 is comfortably above 5.4B.

```sh
perf stat -e cycles,instructions -- \
  taskset -c 10 "$ARTVM" run /tmp/benchmark.artim -c 20000000000
```

`perf stat -o /tmp/perf.txt` keeps the counters and elapsed time separate from
the program's stdout. Parse the `cycles`, `instructions` and
`seconds time elapsed` lines from that file, and keep the program output to
verify the seven checksums.

```text
insn/guest   = host_instructions / 5408058589
cycles/guest = host_cycles       / 5408058589
IPC          = host_instructions / host_cycles
```

The numbers in §5 are raw totals, including process startup. At a 5.4B-guest
run that is well under 0.01%. If you want strict startup subtraction, measure a
`-c 1` run and subtract it:

```sh
perf stat -e instructions -- "$ARTVM" run /tmp/benchmark.artim -c 1
insn/guest = (total_instructions - fixed_instructions) / 5408058589
```

## 4. One-shot script

Run this from a directory holding `benchmark.artim`, `benchmark.js` and
`benchmark.py`, or override the paths with the variables at the top. It prints
one line per implementation.

```sh
#!/bin/sh
set -eu
ARTVM=${ARTVM:-./target/release/artvm}
BENCH=${BENCH:-benchmark.artim}
NODE=${NODE:-node}
PY=${PY:-python3.15}
JS=${JS:-benchmark.js}
PYS=${PYS:-benchmark.py}
PIN=""
command -v taskset >/dev/null && PIN="taskset -c 10"
GUEST=5408058589

measure() {
  name=$1; shift
  perf stat -e cycles,instructions -o /tmp/bench.perf -- $PIN "$@" \
    > /tmp/bench.out
  cyc=$(awk '/ cycles / { gsub(",",""); print $1; exit }' /tmp/bench.perf)
  ins=$(awk '/ instructions / { gsub(",",""); print $1; exit }' /tmp/bench.perf)
  wall=$(awk '/seconds time elapsed/ { print $1; exit }' /tmp/bench.perf)
  awk -v n="$name" -v w="$wall" -v c="$cyc" -v i="$ins" -v g="$GUEST" \
    'BEGIN { printf "%-18s wall %6.2fs  cycles %7.2fB  insn %7.2fB  IPC %4.2f  ins/guest %5.2f  cyc/guest %5.2f\n",
                    n, w, c/1e9, i/1e9, i/c, i/g, c/g }'
}

measure artvm-tail     "$ARTVM" run "$BENCH" -c 20000000000
measure artvm-dispatch "$ARTVM" run "$BENCH" -c 20000000000 --dispatch
measure node           "$NODE" "$JS"
measure node-jitless   "$NODE" --jitless "$JS"
measure python         "$PY" "$PYS"
```

`PIN` is intentionally unquoted inside the invocation so an empty value works;
if your shell's `perf` does not accept the wrapper, drop `taskset` or pass it
outside the script. `perf stat` writes counters and elapsed time to
`/tmp/bench.perf`; the program's checksums are in `/tmp/bench.out` and should be
checked before recording a run.

For the cross-runtime rows, note that the JS port's `BigInt` operations and
Python's masked integers are not the same machine model as ArtVM's 64-bit
registers. Node's JIT warms up during the fixed workload; the run is a
whole-process wall time, not a steady-state microbenchmark. Record the Node and
Python versions when comparing results.

## 5. Reference values

Measured on Linux `7.3.4-300.fc45.x86_64`, AMD Ryzen 7 5800X3D (8-core), in an
LXC container with CPUs 10–13 online, pinned with `taskset -c 10`. Each row is
the average of two runs; all five implementations printed the same seven
checksums. Node is `v26.15.0`; Python is `3.15.3`.

| Implementation | Wall time | Host cycles | Host instructions | IPC |
|---|---:|---:|---:|---:|
| Node `v26.15.0` (JIT) | 6.10 s | 26.26B | 117.51B | 4.48 |
| ArtVM v3 tail-call (default) | 11.54 s | 49.93B | 159.60B | 3.20 |
| ArtVM v3 dispatch (`--dispatch`) | 12.74 s | 55.50B | 202.60B | 3.65 |
| Node `v26.15.0 --jitless` | 14.65 s | 63.26B | 245.82B | 3.89 |
| Python `3.15.3` | 18.13 s | 78.17B | 328.81B | 4.21 |

The two ArtVM engines execute the same 5,408,058,589 guest instructions:

| Engine | Guest instructions | insn/guest | cycles/guest |
|---|---:|---:|---:|
| tail-call (default) | 5,408,058,589 | 29.51 | 9.23 |
| dispatch (`--dispatch`) | 5,408,058,589 | 37.46 | 10.26 |

A second reference point, on aarch64: measured on Linux
`6.12.118+deb13-arm64`, ARM Cortex-A72, in a KVM VM with CPUs 0–2 online,
pinned with `taskset -c 0`. Single run each;
all five implementations printed the same seven checksums and both ArtVM
engines reported `Cycles: 5408058589`. ArtVM is `3.1.0`; Node is `v26.13.1`;
Python is `3.13.5`. No cpufreq governor was exposed, so frequency scaling could
not be pinned or checked.

| Implementation | Wall time | Host cycles | Host instructions | IPC |
|---|---:|---:|---:|---:|
| Node `v26.13.1` (JIT) | 30.99 s | 53.57B | 93.99B | 1.75 |
| ArtVM v3.1 tail-call (default) | 44.47 s | 79.00B | 162.69B | 2.06 |
| ArtVM v3.1 dispatch (`--dispatch`) | 82.52 s | 146.41B | 165.11B | 1.13 |
| Node `v26.13.1 --jitless` | 81.23 s | 141.98B | 229.93B | 1.62 |
| Python `3.13.5` | 93.27 s | 165.41B | 299.61B | 1.81 |

The two ArtVM engines execute the same 5,408,058,589 guest instructions:

| Engine | Guest instructions | insn/guest | cycles/guest |
|---|---:|---:|---:|
| tail-call (default) | 5,408,058,589 | 30.08 | 14.61 |
| dispatch (`--dispatch`) | 5,408,058,589 | 30.53 | 27.07 |

The ordering differs from the x64 table: tail-call beats dispatch by 1.86× in
wall time here versus 1.10× on the Ryzen, while Node's JIT lead over tail-call
shrinks from 1.89× to 1.43×. Absolute cycles and IPC are not comparable across
the two architectures (see §6.5); the Node and Python versions also differ.

Another machine will not match these cycles or wall times. Treat them as shape,
not targets: compare ArtVM builds on the same image and the same core with
like-for-like counters, and record the CPU, kernel, container status, governor,
frequency scaling and exact runtime versions with any result.

## 6. Portability and measurement hazards

1. **Does the counter work?** On Linux:

   ```sh
   perf stat -e cycles,instructions -- true
   ```

   - `Permission denied` → thresholds are locked down:
     `sudo sysctl kernel.perf_event_paranoid=1` (or `-1` for everything). This is
     a security setting; revert it when done.
   - `<not supported>` next to `instructions` → that kernel/PMU does not expose
     it. Fall back to `cycles`, or to wall time, and say so with the result.
   - No `perf` at all → record guest instructions and wall time (`time`,
     `Measure-Command`). The host-insn column is then missing rather than wrong.

2. **VMs and containers.** Hardware counters are often virtualized away or
   reported as zero. Prefer bare metal; if you must use a VM, note it.

3. **Pin the clock and the core.** Laptops, ARM boards and cloud instances all
   scale frequency and may throttle, which moves cycles by tens of percent.

   ```sh
   echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor
   taskset -c 10 ./target/release/artvm run benchmark.artim -c 20000000000
   ```

   On a Raspberry Pi, check `vcgencmd get_throttled` (`0x0`) and
   `vcgencmd measure_temp` (stay well under 80 °C). A heatsink matters for
   repeated runs.

4. **Record the machine and runtimes.** CPU model, `uname -a`, governor,
   physical versus virtual, ArtVM version, engine flag, Node/Python versions,
   and whether the image was recompiled. Two different microarchitectures are
   two different engines.

5. **Do not compare IPC across architectures.** A host cycle on Cortex-A76, on
   an i7, and on Apple silicon are different amounts of work. Compare
   instructions per guest across machines, cycles per guest only within one
   architecture, and wall time only as supporting evidence.

6. **Keep the image fixed.** Guest instruction count is only comparable across
   ArtVM versions if they run the same `benchmark.artim` image. Recompiling the
   C benchmark can change the guest instruction mix; verify the seven checksums
   and `Cycles: 5408058589` after any rebuild. A run that ends on the cycle
   budget instead of `hlt` is not a valid measurement.
