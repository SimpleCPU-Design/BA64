# BA64

A from-scratch 64-bit CPU built on the **Basalt ISA (BA64)**: a Verilog-2005 RTL core and SoC, a Rust reference simulator (ISS), assembler and disassembler, and a diff-testing flow that runs the same binary on both implementations and compares their retire traces line by line.

## Documents

- [`spec/Basalt-ISA-v1.1.md`](spec/Basalt-ISA-v1.1.md): the architecture. When the implementations disagree, the spec decides.
- [`CONTRACTS.md`](CONTRACTS.md): repo layout, program image, trace format, exit rule, core ↔ SoC interface, tools, reset state and test-mode timing.

## Repository layout

| Directory | Owner | Contents |
|---|---|---|
| `spec/` | Baran | Basalt ISA specification and change log |
| `rtl/core/` | Ahmet | Core RTL |
| `rtl/soc/` | Baran | Address decoder, bus fault, UART, timer RTL |
| `tb/` | Ahmet | RTL testbench, RAM model, trace writer |
| `sw/asm/` | Baran | Assembler |
| `sw/disasm/` | Baran | Disassembler |
| `sw/iss/` | Baran | Reference simulator |
| `tests/core/` | Baran | Core tests |
| `tests/toolchain/` | Ahmet | Assembler and disassembler tests |
| `tests/soc/` | Ahmet | UART, timer, bus fault tests |
| `tools/difftest/` | Ahmet | Diff runner and CI scripts |

CONTRACTS.md S1 is the authoritative version of this table.

## How it fits together

    test.s ──asm──► image (.bin / .hex) ──┬──► ISS ──► trace ─┐
                                          └──► RTL ──► trace ─┴──► diff

A test passes when it exits with x0 = 0 and both traces are identical.

## Tools

| Purpose | Tool |
|---|---|
| RTL simulation | Icarus Verilog (`iverilog -g2005`) |
| RTL lint | Verilator (`--lint-only -Wall`) |
| ISS, assembler, disassembler | Rust (stable) |
| Diff runner, CI scripts | Python 3 |
| Waveforms | GTKWave |

## Workflow

- `main` is protected; all changes land through pull requests.
- Each PR is reviewed and approved by the other team member.
- Branches are named `<name>/<topic>`, prefixed with the task ID when there is one (e.g. `baran/b3-assembler-lexer`, `ahmet/a1-decoder`).
- Tests for a component are written by the person who did not write it.

## Status

Milestone **M0**: contracts are frozen and the repository skeleton is in place. Next is **M1**: run a small program end to end on both the ISS and the RTL and get identical traces.
