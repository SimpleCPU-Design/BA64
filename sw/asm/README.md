# ba64-asm — BA64 assembler

Owner: Baran (B3). Tests: Ahmet, in `tests/toolchain/` (O3).

Turns BA64 assembly source into a program image (`.bin` and `.hex`) that both the ISS and the RTL testbench load.

## References

- **Language:** spec → *Assembly syntax*, *Pseudo-instructions*, *Pseudo-instruction expansions* (including L12–L16). This README does not repeat those rules.
- **Output format:** CONTRACTS.md S2 (layout, entry stub, `.org`, size limit, `.bin`, `.hex`).

## Usage

    ba64-asm <input.s> -o <base> [--entry <symbol>] [--deny-warnings]

| Option | Meaning |
|---|---|
| `-o <base>` | Writes `<base>.bin` and `<base>.hex`. The extension is appended, not replaced: `build/prog.v1` → `build/prog.v1.bin`. Missing directories are created. |
| `--entry <symbol>` | Entry symbol, default `_start`. It must be defined in `.text` (S2). |
| `--deny-warnings` | Treats every warning as an error. |

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Success; both output files written. |
| 1 | Assembly failed: errors in the source, or warnings with `--deny-warnings`. |
| 2 | Usage or I/O error: bad arguments, unreadable input, output cannot be written. |

On any failure, existing `<base>.bin` and `<base>.hex` are deleted, so a stale image from an earlier run can never be loaded. On success, the two files are written together: either both are replaced or neither is.

## Diagnostics

    file:line:column: error: message
    file:line:column: warning: message

Diagnostics go to stderr. The assembler reports up to 20 errors, then stops. Warnings never change the output files.

Error messages name what a conflict is with, e.g.

    prog.s:4:1: error: label 'sp' conflicts with register sp (x28)
    prog.s:9:5: error: 'add' takes no immediate operand; use 'addi'

## Warnings

| Warning | When |
|---|---|
| Misaligned data | `.half` at an odd address, `.word` at an address that is not a multiple of 4, `.dword` at one that is not a multiple of 8. A load of that data would raise an alignment fault (cause 1). |
| Unused label | A label that is never referenced. Local labels (`1:`), the entry symbol and `.globl` symbols are exempt. |
| Write to xzr | An instruction written in the source whose destination is xzr, so its result is discarded, e.g. `add xzr, x1, x2` or `mov xzr, x1`. Exempt: `nop` and its expansion `addi xzr, xzr, #0`; loads (`ldr xzr, [x1]` reads memory on purpose, e.g. to clear UART rx_valid); `bl xzr` and `blr xzr` (`br`, `ret`). |

## Implementation choices not fixed by the spec

| Choice | Decision |
|---|---|
| Register names | `x31` and leading-zero names (`x05`) are rejected. The disassembler prints x31 as `xzr`, also with `--abi-names`. |
| System register names | `epc`, `ecause`, `evec`, `estatus`, `status`, `eval`, `scratch`, `icount`, case-insensitive; no numeric form. |
| Unused register fields | Zero for SVC, ERET, WFI, HLT, BRK; Rn for MRS; Rd for MSR. xzr (31) in Rm for CLZ, RBIT, REV, as the spec requires. |
| `la` sizing | Each `la` starts as one `adr`. If its target is out of the ±1 MiB range it becomes a `movz` / `movk` pair, and layout is repeated. An `la` never shrinks once grown, so layout always terminates. |

## Pipeline

1. **Lexer:** source text to tokens.
2. **Parser:** tokens to statements (labels, instructions, directives).
3. **Layout:** sizes, label addresses, `.align`, `.org`, `la` sizing; repeated until stable.
4. **Encode:** each instruction through `ba64-isa`.
5. **Image:** `image.rs` builds the flat buffer, `output.rs` writes the files.