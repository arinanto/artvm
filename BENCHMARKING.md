# Benchmarking ArtVM

How to reproduce the interpreter measurements on another machine — x64, aarch64,
or anything Rust runs on — and what to record so two machines can be compared
honestly.

Everything here measures **the interpreter**, not the ISA: host instructions and
cycles per dispatched guest instruction. The guest instruction count comes from
the VM itself, so it is machine-independent; the host counters are what change
between machines.

## 0. What you are measuring

| Column | Meaning |
|---|---|
| guest instructions | the `Cycles:` field in the final dump — instructions retired by the run |
| host instructions | the platform counter, minus the start-up cost (`-c 1`) |
| insn/guest | host per guest instruction — the **stable** column, comparable across runs |
| cycles/guest | noisy (±1–4 %), from a single `cycles` invocation |
| IPC | insn/guest ÷ cycles/guest, computed only within one invocation |

Rank interpreters by **insn/guest** and **cycles/guest**, never by wall clock
alone: wall carries start-up and frequency drift.

The binary ships two interchangeable engines: the **tail-call threaded engine**
is the default, and `--dispatch` (accepted by `run` and by `asm --run`) selects
the legacy switch loop. Both retire the same guest instructions, traps and
dumps, so the `Cycles:` counts above are identical; record which engine produced
a number, since they are only comparable within one engine.

## 1. Requirements

- A Rust toolchain (`cargo`), and the repo checked out.
- A host counter. On Linux that is `perf` (Debian/Ubuntu `linux-perf` or
  `linux-tools-$(uname -r)`; Raspberry Pi OS `sudo apt install linux-perf`).
  Availability and permission vary by kernel, CPU and VM — see §5. Without a
  working counter you can still record guest instructions and wall time; the
  insn/guest column is then missing rather than wrong.

```sh
git clone git@github.com:arinanto/artvm.git
cd artvm
cargo build --release
```

The binary is `./target/release/artvm`; `artvm` is the whole toolchain
(assembler included), so the sources below can live anywhere.

## 2. The workloads

Two deterministic microimages, both self-contained. `t_bench` is the classic
2-instruction hot loop; `regbench` is register-heavy (three reg-reg ops per
iteration), representing arithmetic-heavy code without the memory traffic.

```sh
mkdir -p /tmp/bench && cd /tmp/bench

cat > t_bench.asm <<'EOF'
#include "artisa.ruleset.asm"

; 2-instruction spinner: 16,000,242 guest instructions, no memory traffic.
main:
    ldi r2, #80
bench_outer:
    ldi r1, #100000
bench_loop:
    subi r1, #1
    jnz r1, bench_loop
    subi r2, #1
    jnz r2, bench_outer
    hlt
EOF

cat > regbench.asm <<'EOF'
#include "artisa.ruleset.asm"

; register-heavy: 3 reg-reg + subi + jnz per iteration;
; 50,000,153 guest instructions.
main:
    ldi r2, #3
    ldi r4, #50
outer:
    ldi r1, #200000
loop:
    add r3, r2
    or  r3, r2
    xor r3, r2
    subi r1, #1
    jnz r1, loop
    subi r4, #1
    jnz r4, outer
    hlt
EOF

ARTVM=/path/to/artvm/target/release/artvm
$ARTVM asm t_bench.asm  -o t_bench.artim
$ARTVM asm regbench.asm -o regbench.artim
```

Both complete and print `Cycles: 16000242` and `Cycles: 50000153`. Check those
first: if the guest count differs, the image is not the one this guide assumes.

The third image is correctness, not speed:

```sh
$ARTVM asm "$ARTVM_REPO/asm/examples/validation.asm" --run | grep R30
# R30: 0x0000000000007fff  means all thirteen instruction-class tests passed
```

## 3. The measurement

Per run: one counter invocation (Linux: `perf stat -r 1`), and start-up
cancelled by subtracting a `-c 1` run (which executes one guest instruction and
then faults). Keep each measurement in its own invocation.

```sh
perf stat -e instructions -- $ARTVM run t_bench.artim -c 1          # fixed cost
perf stat -e instructions -- $ARTVM run t_bench.artim -c 100000000  # total
```

Then:

```
insn/guest = (total_instructions - fixed_instructions) / guest_instructions
```

`guest_instructions` is the `Cycles:` value from the dump (16,000,242 and
50,000,153 above). Cycles are measured separately, in their own invocation:

```sh
perf stat -e cycles -- $ARTVM run t_bench.artim -c 100000000
cycles/guest = cycles / guest_instructions
```

## 4. One-shot script

Run it from the directory holding the two `.artim` files (or point `ARTVM` at the
binary and adjust the paths). It prints one line per image.

```sh
#!/bin/sh
set -eu
ARTVM=${ARTVM:-/path/to/artvm/target/release/artvm}
PIN=""; command -v taskset >/dev/null && PIN="taskset -c 3"

count() { perf stat -e "$1" -- $PIN $ARTVM run "$2" ${FLAG:-} -c "$3" 2>&1 \
          | awk -v e="$1" '$0 ~ e { gsub(",","",$1); print $1; exit }'; }

measure() {
  img=$1; guest=$2
  fixed=$(count instructions "$img" 1)
  total=$(count instructions "$img" 200000000)
  cyc=$(count cycles "$img" 200000000)
  awk -v n="$img" -v t="$total" -v f="$fixed" -v c="$cyc" -v g="$guest" \
    'BEGIN { printf "%-16s insn/guest %6.2f   cycles/guest %6.2f   IPC %.2f\n",
                    n, (t-f)/g, c/g, (t-f)/c }'
}

measure t_bench.artim  16000242
measure regbench.artim 50000153
```

With `FLAG` unset this measures the default tail-call engine. Run
`FLAG=--dispatch ./bench.sh` (same script) to measure the legacy switch loop on
the same machine.

A sane run prints roughly:

```
t_bench.artim    insn/guest  26.5   cycles/guest  ~7.4–8.4   IPC ~3.4
regbench.artim   insn/guest  26.2   cycles/guest  ~5.7       IPC ~4.6
```

for the tail-call engine, and with `--dispatch`:

```
t_bench.artim    insn/guest  34.5   cycles/guest  ~8.9   IPC ~3.9
regbench.artim   insn/guest  34.2   cycles/guest  ~9.1   IPC ~3.8
```

on x86-64. Another machine will not match those cycles, and may not match the
instructions exactly; record your own and compare like-for-like.

## 5. Portability and measurement hazards

Do this before recording anything, or the numbers are not comparable.

1. **Does the counter work?** On Linux:

   ```sh
   perf stat -e cycles,instructions -- true
   ```

   - `Permission denied` → thresholds are locked down:
     `sudo sysctl kernel.perf_event_paranoid=1` (or `-1` for everything). This is
     a security setting; revert it when done.
   - `<not supported>` next to `instructions` → that kernel/PMU does not expose
     it. Fall back to `cycles`, or to wall time, and say so with the result.
   - No `perf` at all (macOS, Windows, a stripped container) → record guest
     instructions and wall time (`/usr/bin/time -v`, `time`, `Measure-Command`).
     The insn/guest column is then absent, but `cycles/guest` and wall still
     compare within one architecture.

2. **VMs and containers.** Hardware counters are often virtualized away or
   reported as zero. Prefer bare metal; if you must use a VM, note it.

3. **Pin the clock and the core.** Laptops, ARM boards and cloud instances all
   scale frequency and may throttle, which moves cycles by tens of percent.

   ```sh
   # Linux, cpufreq available:
   echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor
   taskset -c 3 ./target/release/artvm run t_bench.artim -c 200000000
   ```

   On a Raspberry Pi, also check `vcgencmd get_throttled` (should be `0x0`) and
   `vcgencmd measure_temp` (stay well under 80 °C). A heatsink matters for a
   multi-minute run.

4. **Record the machine with the result.** CPU model, `uname -a`, governor, and
   whether it is physical or virtual. Two machines with different
   microarchitectures are two different engines.

5. **Do not compare IPC across architectures.** A host cycle on Cortex-A76, on
   an i7, and on Apple silicon are different amounts of work. Compare
   *instructions per dispatch* across machines, and *cycles per dispatch* only
   within one architecture.

## 6. Full workload (`benchmark`)

The full-workload image is the deterministic C benchmark in the companion
`artisa-c` project (`examples/benchmark.c`). It mixes ALU, sorting, sieve,
hashing, double matrix multiply and recursion, reads no devices, and retires
**5,408,058,589 guest instructions** on every run. Build it with that project's
C toolchain and assembly step (see `artisa-c/examples/README.md`), or copy over
a prebuilt `benchmark.artim`.

Use a budget above the fixed guest count so the run reaches `hlt`:

```sh
perf stat -e instructions -- $ARTVM run benchmark.artim -c 1
perf stat -e instructions -- $ARTVM run benchmark.artim -c 20000000000
perf stat -e cycles       -- $ARTVM run benchmark.artim -c 20000000000
```

Then `insn/guest = (total - fixed) / 5408058589` and
`cycles/guest = cycles / 5408058589`. The run should print the seven fixed
checksum lines documented in `artisa-c/examples/README.md` before the VM dump,
and the dump's `Cycles:` must be `5408058589`. If either differs, the image is
not the benchmark this guide assumes.

Unlike the old RSA-2048 keygen benchmark, this does the same work every run, so
a budget cut or prime-search variance never enters the ratio.

## 7. Reference values

Context, not a target — the same protocol, for shape only.

### x86-64, i7-8700K

Recorded with the switch loop (today's `--dispatch`); the tail-call engine was
not measured on this machine.

| image | insn/guest | cycles/guest |
|---|---|---|
| `t_bench` | 34.5 | ~11.5 |
| `regbench` | 34.2 | ~10.7 |
| `validation.asm` | — | correctness only (`r30 = 0x7FFF`) |

### x86-64, AMD Ryzen 7 5800X3D

Recorded on Linux 7.3.4-300.fc45.x86_64 in an LXC container, with CPUs 10–13
online, pinned with `taskset -c 10`. The switch-loop rows were recorded at
`powersave`, ~74% scaling. The tail-call rows were recorded later on the same
CPU model in the same container kind, at ~63% scaling; `perf` hardware counters
were available throughout.

| engine | image | insn/guest | cycles/guest |
|---|---|---|---|
| switch loop (`--dispatch`) | `t_bench` | 34.53 | ~9.36 (9.35–9.37) |
| switch loop (`--dispatch`) | `regbench` | 34.22 | ~9.54 (9.53–9.55) |
| tail-call (default) | `t_bench` | 26.52 | ~7.4–8.4 |
| tail-call (default) | `regbench` | 26.22 | ~5.7 |
| switch loop (`--dispatch`) | `benchmark` | 37.46 | 9.97 |
| tail-call (default) | `benchmark` | 29.51 | 9.16 |
| either | `validation.asm` | — | correctness only (`r30 = 0x7FFF`) |

Put your numbers beside these, not against them: the useful question is "did the
interpreter cost per dispatch change" between machines and builds, not "which
CPU wins".
