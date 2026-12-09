# Basalt ISA (BA64) — Specification v1.1

Nov 28, 2026 · assembly syntax clarifications Dec 5, 2026 · @Baran Karabacak

A 64-bit load-store architecture with a fixed 32-bit instruction width and no flags (compare-and-branch). This document is the complete definition of the architecture; implementations conform to it.

v1.1 is a **clarification release** that pins down points v1.0 left undefined: there are no new instructions, no new registers and no encoding changes; every program that is correct under v1.0 behaves identically under v1.1. Rules introduced in v1.1 are marked in the text with the **(v1.1)** tag; the full list is in the *Versioning* section at the end.

Naming: the architecture is called **Basalt ISA**, short form **BA64**. The repo is named BA64. The old names (Hz64, Bazalt-64) are not used.

---

## Design decisions

Basalt is a 64-bit, fixed-instruction-width load-store architecture designed from scratch. The opcode map is assigned according to what the decoder needs, not for mnemonic convenience: the instruction class, ALU function, load type, store size and branch condition are read directly from the opcode bits.

Three decisions determine everything else: the opcode sits in the low bits of the instruction, there is no flag register, and the register fields are in the same bit positions in every format.

| Decision | Choice | Rationale |
|---|---|---|
| Instruction width | Fixed 32 bits | Single-cycle fetch; instruction alignment is always 4 bytes |
| Opcode position | Bits 5–0 (6 bits, 64 slots) | Immediate fields extend up to bit 31, so the sign bit of every signed immediate is in the same place |
| Flags | None; compare-and-branch | Removes flag dependencies in the pipeline, the flag forwarding path and extra state to save on an exception |
| Register field positions | Rd 10–6, Rn 15–11, Rm 20–16 — the same in all formats | No muxes at all on the register file's three port addresses; the decoder only produces the write-enable |
| Immediate extension | All signed immediates are sign-extended | One rule, no exceptions. Mirror instructions such as SUBI, SUBIS become unnecessary |
| Register file | 32 × 64 bits, x31 hardwired to zero | Most pseudo-instructions come for free (NEG, MVN, MOV, RET) |
| Addressing mode | Base register + signed 16-bit offset only | A single address adder; no indexed or pre/post-increment modes |
| Multiply and divide | In the base set, not a separate extension | A separate unit in hardware but not optional in the ISA; every implementation sees the same set |

The architectural state is exactly this: 32 registers, the PC and the eight system registers listed in the exception section. There is no flag register, no shadow register set, no hardware stack and no per-mode register file.

The yardstick for the design: decode must be possible in a single pass, without masks or shifts. The Hardware notes section shows what this means in Verilog.

---

## Register file

32 64-bit registers; x31 is hardwired to zero (a read always returns 0, a written value is discarded). The other 31 registers are fully equivalent — the hardware treats none of them specially, sp and lr included.

The absence of special-purpose registers is deliberate: sp, fp and lr are only software conventions; the hardware does not recognize them. Stack operations are performed with ordinary addi and str instructions.

ABI names are only assembler aliases; the hardware sees all three spellings as the same 5-bit number.

| Register | ABI name | Role | Preserved across calls |
|---|---|---|---|
| x0 – x7 | a0 – a7 | Argument and return value | No |
| x8 | xr | Syscall number; address of the indirect return buffer | No |
| x9 – x15 | t0 – t6 | Temporary | No |
| x16 – x27 | s0 – s11 | Saved | Yes |
| x28 | sp | Stack pointer | Yes |
| x29 | fp | Frame pointer | Yes |
| x30 | lr | Link register | Written by calls |
| x31 | xzr, zero | Constant zero | — |

### Calling convention

The hardware enforces none of this; it is the contract that compilers and hand-written assembly follow.

- The first eight arguments are passed in x0 – x7. From the ninth on, they are placed on the stack in left-to-right order, each taking 8 bytes; the caller cleans up the stack.
- A return value of up to 64 bits is returned in x0, up to 128 bits in the x0:x1 pair. For anything larger, the caller allocates a buffer and passes its address in x8.
- sp must be 16-byte aligned at every function call boundary. It may be temporarily misaligned inside a function body.

### PC

The PC is not an architecturally readable register. There are three ways to access it: bl writes the return address to Rd, adr produces a PC-relative address, and on an exception it is saved in the EPC system register.

In PC-relative calculations, the PC is the address of the instruction currently executing — not PC+4. This definition applies equally to b, bl and adr; the PC + 4 value that bl writes to Rd is also computed from this base.

The PC is always a multiple of 4. The low two bits of the target address computed by BLR are cleared in hardware, so a misaligned target produces no fault at all, rather than a fault at branch time — this simplifies the exception return path.

---

## Instruction formats

There are seven formats, and all of them carry Rd in bits 10–6, Rn in 15–11 and Rm in 20–16 — this never changes in any of them. The register file's three port addresses are therefore fixed wires; the decoder only produces the write-enable.

| Format | 31 … 26 | 25 … 21 | 20 … 16 | 15 … 11 | 10 … 6 | 5 … 0 |
|---|---|---|---|---|---|---|
| R | RES0 [31:26] | funct [25:21] | Rm | Rn | Rd | opcode |
| I | imm16 [31:16] | | | Rn | Rd | opcode |
| S | imm_hi = imm[15:5] [31:21] | | Rt (Rm position) | Rn | imm_lo = imm[4:0] | opcode |
| B | off_hi = off[15:5] [31:21] | | Rm | Rn | off_lo = off[4:0] | opcode |
| J | off26 [31:6] | | | | | opcode |
| IW | imm16 [31:16] | | | RES0 [15:13], hw [12:11] | Rd | opcode |
| A | off21 [31:11] | | | | Rd | opcode |

The S and B formats have the same structure: both read two registers, write no register, and hand the low five bits of the 16-bit immediate over to the Rd column — free space, since that column is unused. In a store, the register to be stored (Rt) is in the Rm position.

### Which format is used where

| Format | Instructions using it |
|---|---|
| R | Register arithmetic (0x01), system instructions (0x30) |
| I | Immediate arithmetic, immediate shifts, all loads, BLR |
| S | All stores |
| B | The six conditional branches |
| J | B |
| IW | MOVZ, MOVK |
| A | BL, ADR |

### Immediate rules

There are five immediate forms, and in all five the sign bit is instr[31]. This is the one real payoff of moving the opcode to the low bits of the instruction: the sign-extend circuit does not need to know the format.

| Form | Bits | Scale | Range |
|---|---|---|---|
| I | 31–16 | — | −32768 … 32767 |
| S | 31–21, 10–6 | — | −32768 … 32767 bytes |
| B | 31–21, 10–6 | ×4 | ±128 KiB |
| J | 31–6 | ×4 | ±128 MiB |
| A | 31–11 | ×4 for BL, none for ADR | ±4 MiB / ±1 MiB |

The only exception is the imm16 field of IW: it is not sign-extended but placed into the 16-bit quarter selected by hw.

---

## Instruction set

35 of the 64 opcode slots are used; the remaining 29 are open for future versions (SIMD, floating point, atomics). Opcodes 0x00 and 0x3F are permanently undefined, so an instruction word of all zeros and one of all ones both trap.

The assignments are not arbitrary: the load type, store size and branch condition are read directly from the low bits of the opcode.

### Register arithmetic — opcode 0x01, R format

funct (bits 25–21) is directly the ALU control signal.

| funct | Instruction | Operation |
|---|---|---|
| 0x00 | ADD | Rd = Rn + Rm |
| 0x01 | SUB | Rd = Rn − Rm |
| 0x02 | AND | Rd = Rn & Rm |
| 0x03 | ORR | Rd = Rn \| Rm |
| 0x04 | EOR | Rd = Rn ^ Rm |
| 0x05 | BIC | Rd = Rn & ~Rm |
| 0x06 | ORN | Rd = Rn \| ~Rm |
| 0x07 | EON | Rd = Rn ^ ~Rm |
| 0x08 | LSL | Rd = Rn << Rm[5:0], logical shift left |
| 0x09 | LSR | Rd = Rn >> Rm[5:0], logical shift right |
| 0x0A | ASR | Rd = Rn >> Rm[5:0], arithmetic shift right |
| 0x0B | ROR | Rd = Rn rotated right by Rm[5:0] |
| 0x0C | SLT | Rd = (Rn < Rm) ? 1 : 0, signed |
| 0x0D | SLTU | Rd = (Rn < Rm) ? 1 : 0, unsigned |
| 0x0E | CZEQ | Rd = (Rm == 0) ? Rn : 0 |
| 0x0F | CZNE | Rd = (Rm != 0) ? Rn : 0 |
| 0x10 | MUL | Rd = (Rn × Rm)[63:0] |
| 0x11 | SMULH | Rd = (Rn × Rm)[127:64], signed |
| 0x12 | UMULH | Rd = (Rn × Rm)[127:64], unsigned |
| 0x13 | SDIV | Rd = Rn ÷ Rm, signed |
| 0x14 | UDIV | Rd = Rn ÷ Rm, unsigned |
| 0x15 | SREM | Rd = Rn mod Rm, signed |
| 0x16 | UREM | Rd = Rn mod Rm, unsigned |
| 0x17 | CLZ | Rd = number of leading zeros in Rn (0–64); Rm = xzr |
| 0x18 | RBIT | Rd = bit reverse of Rn; Rm = xzr |
| 0x19 | REV | Rd = byte reverse of Rn; Rm = xzr |

funct 0x1A – 0x1F are reserved. There is no shamt field: if the shift amount comes from a register, Rm[5:0] is used; for an immediate, a separate I-format instruction is used.

### Immediate arithmetic — I format

All immediates are sign-extended. There is no SUBI: instead of `sub rd, rn, #5`, write `addi rd, rn, #-5`.

| Opcode | Instruction | Operation |
|---|---|---|
| 0x02 | ADDI | Rd = Rn + sext(imm16) |
| 0x03 | ANDI | Rd = Rn & sext(imm16) |
| 0x04 | ORRI | Rd = Rn \| sext(imm16) |
| 0x05 | EORI | Rd = Rn ^ sext(imm16) |
| 0x06 | SLTI | Rd = (Rn < sext(imm16)) ? 1 : 0, signed |
| 0x07 | SLTIU | Rd = (Rn < sext(imm16)) ? 1 : 0, unsigned compare |
| 0x08 | LSLI | Rd = Rn << imm[5:0] |
| 0x09 | LSRI | Rd = Rn >> imm[5:0], logical |
| 0x0A | ASRI | Rd = Rn >> imm[5:0], arithmetic |
| 0x0B | RORI | Rd = Rn rotated right by imm[5:0] |

For the logical instructions, sign extension is a gain, not a loss: the mask of `andi rd, rn, #-256` becomes 0xFFFF…FF00, so both low and high masks can be expressed in a single instruction. For the shift instructions, imm[15:6] must be zero.

### Load and store

A single addressing mode: Rn + sext(imm16). Loads are I format, stores are S format.

| Opcode | Instruction | Size | Extension |
|---|---|---|---|
| 0x10 | LDR | 64 bits | — |
| 0x11 | LDRW | 32 bits | zero |
| 0x12 | LDRSW | 32 bits | sign |
| 0x13 | LDRH | 16 bits | zero |
| 0x14 | LDRSH | 16 bits | sign |
| 0x15 | LDRB | 8 bits | zero |
| 0x16 | LDRSB | 8 bits | sign |
| 0x18 | STR | 64 bits | — |
| 0x19 | STRW | 32 bits | — |
| 0x1A | STRH | 16 bits | — |
| 0x1B | STRB | 8 bits | — |

For loads, the low 3 bits of the opcode encode size and extension; for stores, the low 2 bits encode size.

### Branch

The six conditional branches compare two registers; the low 3 bits of the opcode are the branch condition. Range = sext(off16) × 4, i.e. ±128 KiB.

| Opcode | Instruction | Condition |
|---|---|---|
| 0x20 | BEQ | Rn == Rm |
| 0x21 | BNE | Rn != Rm |
| 0x22 | BLT | Rn < Rm, signed |
| 0x23 | BGE | Rn ≥ Rm, signed |
| 0x24 | BLTU | Rn < Rm, unsigned |
| 0x25 | BGEU | Rn ≥ Rm, unsigned |

BGT, BLE, BGTU and BLEU are not separate instructions: they are written by swapping the operands. A comparison against zero is done by putting xzr in place of Rm.

| Opcode | Format | Instruction | Operation |
|---|---|---|---|
| 0x28 | J | B #off26 | PC += sext(off26) × 4; ±128 MiB |
| 0x29 | A | BL Rd, #off21 | Rd = PC + 4; PC += sext(off21) × 4; ±4 MiB |
| 0x2A | I | BLR Rd, Rn, #imm16 | Rd = PC + 4; PC = (Rn + sext(imm16)) & ~3 |

BLR alone does four jobs: `br xn` = `blr xzr, xn, #0`, `ret` = `blr xzr, lr, #0`, `blr xn` = `blr lr, xn, #0`, and jump-table access with an offset.

**(v1.1) The Rd = Rn case.** In BLR, the target address is computed from the value of Rn **before** the instruction; the write to Rd happens after. For example, `blr lr, lr, #0` jumps to the old lr and writes its own PC + 4 to lr (usable for a coroutine switch). The general rule is the same for all instructions: every register an instruction reads has the value it had before that instruction's own write.

### Immediate load and address generation

| Opcode | Format | Instruction | Operation |
|---|---|---|---|
| 0x2C | IW | MOVZ Rd, #imm16, lsl #N | Rd = imm16 << N; all other bits zero |
| 0x2D | IW | MOVK Rd, #imm16, lsl #N | Rd[N+15 : N] = imm16; all other bits preserved |
| 0x2E | A | ADR Rd, #off21 | Rd = PC + sext(off21); byte granularity, ±1 MiB |

The hw field (bits 12–11) selects the 16-bit quarter: N = 16 × hw, i.e. 0, 16, 32, 48. A full 64-bit constant is built with one MOVZ and three MOVKs. imm16 is the only exception here: it is not sign-extended; the operation is shift-and-insert.

ADR's offset is not multiplied by 4 because its target is data, not an instruction.

### System — opcode 0x30, R format

In MRS and MSR, the system register number is carried in the Rm field (5 bits, 32 registers). nop is not a separate instruction: `addi xzr, xzr, #0`.

| funct | Instruction | Operation | In user mode |
|---|---|---|---|
| 0x00 | SVC | Syscall trap; number in x8 | Allowed |
| 0x01 | ERET | Return from exception | Trap |
| 0x02 | MRS Rd, sys | Rd = system register Rm | Trap |
| 0x03 | MSR sys, Rn | System register Rm = Rn | Trap |
| 0x04 | WFI | Wait until an interrupt arrives | Trap |
| 0x05 | HLT | Stop the processor permanently | Trap |
| 0x06 | BRK | Breakpoint trap | Allowed |

HLT stops the processor permanently; no interrupt resumes it. Halt is a terminal state. **(v1.1)** HLT is an instruction that retires: it is counted in ICOUNT. HLT executed in user mode instead produces a privilege violation (cause 5) and does not retire.

WFI is different: any pending interrupt wakes the processor, even with STATUS.IE cleared, and the PC advances to PC+4. Whether the interrupt is taken is decided by STATUS.IE as usual. This rule closes the lost-wakeup race: the kernel can disable interrupts, check whether there is work to do and, finding none, safely enter WFI — an interrupt arriving in exactly that window wakes it. WFI is a hint instruction; implementing it as a nop is conformant.

---

## No flags: compare-and-branch

The NZCV flag register was removed; producing and consuming conditions comes down to three mechanisms: the six comparing branches, writing a condition to a register with SLT / SLTU, and branchless select with CZEQ / CZNE.

The common case reduces to a single instruction: `blt x1, x2, label` does both the compare and the branch, with no separate compare instruction in between.

### SLTU instead of a carry flag

No ADC instruction is needed, because SLTU produces the carry: if the sum is smaller than an operand, a carry occurred. 128-bit addition ({x1,x0} + {x3,x2}):

```
add  x4, x0, x2    // sum of the low words
sltu x6, x4, x0    // x6 = carry (1 if sum < operand)
add  x5, x1, x3    // high word
add  x5, x5, x6    // add the carry
```

This is the equivalent of the ADDS + ADC pair of a flag-based ISA, in four instructions instead of two. Since multi-word arithmetic is rare, this is a good trade: it removes the flag dependency in the pipeline from the cost of every instruction and turns it into a cost paid only by bignum code.

### CZEQ / CZNE instead of conditional select

Instead of CSEL Rd, Rn, Rm, cond, with x3 as the condition register:

```
// x0 = (x3 != 0) ? x1 : x2
czne x4, x1, x3    // x4 = (x3 != 0) ? x1 : 0
czeq x5, x2, x3    // x5 = (x3 == 0) ? x2 : 0
orr  x0, x4, x5
```

Three instructions, branchless, no misprediction penalty. If the condition comes from the SLT family, one more instruction is added in front.

### Explicit computation instead of signed overflow

Since the V flag is gone, signed overflow is computed in software: with s = a + b, ovf = ((a ⊕ s) ∧ (b ⊕ s))[63]. Four instructions (EOR, EOR, AND, LSRI). Few places need overflow checks; leaving this to software instead of adding permanent state to the hardware is a deliberate choice.

---

## Pseudo-instructions

All of them are special cases of existing encodings; none has any counterpart in hardware — the assembler translates them.

| Pseudo | Expansion |
|---|---|
| nop | addi xzr, xzr, #0 |
| mov xd, xn | addi xd, xn, #0 |
| mvn xd, xn | orn xd, xzr, xn |
| neg xd, xn | sub xd, xzr, xn |
| sub xd, xn, #k | addi xd, xn, #-k |
| li xd, #k | addi xd, xzr, #k, or a movz + movk chain |
| la xd, label | adr xd, label, or a movz + movk chain |
| seqz xd, xn | sltiu xd, xn, #1 |
| snez xd, xn | sltu xd, xzr, xn |
| beqz xn, L | beq xn, xzr, L |
| bnez xn, L | bne xn, xzr, L |
| bgt xn, xm, L | blt xm, xn, L |
| ble xn, xm, L | bge xm, xn, L |
| bgtu xn, xm, L | bltu xm, xn, L |
| bleu xn, xm, L | bgeu xm, xn, L |
| bl label | bl lr, label |
| br xn | blr xzr, xn, #0 |
| blr xn | blr lr, xn, #0 |
| ret | blr xzr, lr, #0 |

**(v1.1)** This list is complete: the assembler accepts no other pseudo-instruction or alternative operand form. For example, `add x1, x2, #5` is an assembler error, whose message points to `addi`.

---

## Assembly syntax

This section defines the language the assembler accepts. The meaning of the instructions is in the instruction set section; this section covers syntax only.

The structure of a line: `[label:]... [statement] [; statement]... [// comment]`, where a statement is an instruction or a directive.

**(v1.1)** A line may carry several labels (`a: b: nop`), a label alone, or nothing at all. Leading whitespace is allowed before a label. `;` separates statements on one line: `a: nop; b: nop` holds two statements, each with its own label. A `;` inside a string or character literal is not a separator; empty statements (`nop;;`, a trailing `;`) are ignored.

The canonical spelling is lowercase: `add x1, x2, x3`. The instruction tables in this document show mnemonics in uppercase; this is only a reference-table convention, and the assembler accepts both spellings.

| Element | Rule |
|---|---|
| Comment | `//` to end of line; `/* */` block comment. `#` is not a comment character because it conflicts with the immediate prefix. **(v1.1)** A block comment may span lines and does not nest |
| Label | `name:` at the start of a line or statement. Name `[A-Za-z_.][A-Za-z0-9_.$]*`. **(v1.1)** A label or `.equ` name may not be a register name (number or ABI name); labels and `.equ` names share one namespace, and defining a name twice is an error |
| Local label | `1:`, `2:` …; `1b` refers backward, `1f` forward. **(v1.1)** Any decimal number; the same number may be defined any number of times, and `Nb` / `Nf` refer to the nearest definition before / after |
| Case sensitivity | Mnemonics and register names are case-insensitive; labels are case-sensitive. **(v1.1)** Directive names and system register names are case-insensitive too |
| Register | Number name (x0 – x30, xzr), ABI name (a0, t3, s5, sp, fp, lr, xr, zero) or a name defined with .req. **(v1.1)** `x31` and names with leading zeros (`x05`) are not register names |
| Immediate | `#` prefix required: `#42`, `#-5`, `#0x2A`, `#0b1010`, `#'A'`. **(v1.1)** The `#` prefix is used only in instruction operands; directive arguments are written without it (`.space 16`). `_` may separate digits (`#0x8000_0000`). A literal must fit in 64 bits (signed or unsigned) |
| Memory operand | `[xn, #imm]`; `[xn]` is the same as `[xn, #0]` |
| Branch target | A label, or `.+N` / `.-N`. **(v1.1)** Any expression that evaluates to an address, e.g. `label+8`; no `#` prefix |
| Expression | `+ - * / << >> & \| ^ ( )`, resolved at assembly time; label − label within the same section is valid. **(v1.1)** Also unary `-`; there is no `~`. Arithmetic is 64-bit and wraps on overflow; `/` truncates toward zero; `>>` is an arithmetic shift; division by zero is an error. Precedence, from tightest: unary `-`; `*` `/`; `+` `-`; `<<` `>>`; `&`; `^`; `\|` (the order of C). Binary operators are left-associative, so `1 + 2 << 3` is 24 and `8 - 2 - 1` is 5 |
| String and character escapes **(v1.1)** | `\n \t \r \0 \\ \' \"` and `\xHH`; any other escape is an error |
| Constant expressions **(v1.1)** | The arguments of `.space`, `.align`, `.org` and the immediate of `li` determine sizes, so they may use only numbers and `.equ` names whose value contains no label. To load the address of a label, use `la` |
| MOVZ / MOVK shift **(v1.1)** | The only accepted form is `lsl #N`, N ∈ {0, 16, 32, 48}. If `lsl` is omitted, `lsl #0` is assumed. A bare hw number and any other N value are assembler errors |

### Operand forms (v1.1)

- I-format immediates are signed 16-bit values after sign extension, −32768 … 32767. `andi x1, x1, #0xFFFF` is an error, since 0xFFFF is 65535; write `#-1` for the same bit pattern.
- The immediate of LSLI, LSRI, ASRI and RORI must be 0 … 63.
- MOVZ / MOVK take `#imm16` with 0 ≤ imm16 ≤ 0xFFFF.
- CLZ, RBIT and REV take two operands, `clz xd, xn`; the assembler writes xzr into Rm.
- SVC, ERET, WFI, HLT and BRK take no operands; all register fields are encoded as zero.
- MRS and MSR name the system register: `mrs xd, status`, `msr evec, xn`. The names are `epc`, `ecause`, `evec`, `estatus`, `status`, `eval`, `scratch`, `icount`. There is no numeric form for the reserved numbers 8 – 31.
- BL is written `bl rd, label` or, as a pseudo-instruction, `bl label`. BLR is written `blr rd, rn, #imm` or, as a pseudo-instruction, `blr xn`.

### Register names

A register can be written in three ways: the number name (x9), the ABI name (t0) and a user-defined name. All three are translated to the same 5-bit field — naming never reaches the encoding, so it cannot cause divergence between two implementations.

Number names are canonical. ABI names are accepted in assembler input, but the disassembler prints x names by default; ABI names are enabled with the `--abi-names` flag. The reason is practical: during bring-up, disassembly output is read side by side with a hex dump, and the spelling x9 corresponds directly to the value 9 in the Rn field. For the same reason, **(v1.1)** the disassembler always prints `lsl #N` for MOVZ / MOVK, including N = 0. **(v1.1)** x31 is printed as `xzr` in both modes.

You define your own names with .req and remove them from scope with .unreq; names not removed are dropped at end of file.

```
.req counter, x9
.req buffer, x10
addi counter, counter, #1
ldrb x1, [buffer, #0]
.unreq counter
```

The assembler must reject a .req name that conflicts with a mnemonic, directive, number name or ABI name. Otherwise the error message produced by a line like `.req add, x5` would explain nothing. **(v1.1)** Pseudo-instruction mnemonics, system register names and a .req name that is still in scope also conflict. "End of file" means the physical file in which the .req appears: a name defined before an `.include` is visible inside the included file, and a name defined inside an included file is dropped at the end of that file.

### Directives

| Directive | Meaning |
|---|---|
| .text .data .rodata .bss | Section selection |
| .org addr | Absolute origin address |
| .align n | Align to a 2ⁿ-byte boundary |
| .byte .half .word .dword | 1-, 2-, 4-, 8-byte data |
| .ascii .asciz | String data; the second with a null terminator |
| .space n [, fill] | Reserve n bytes |
| .equ name, expr | Symbolic constant |
| .req name, xn | Give a register a user name |
| .unreq name | Remove a user name from scope |
| .globl name | Export a symbol |
| .include "file" | Include a file |

**(v1.1) Directive rules.**

- Sections may be switched any number of times; the pieces of a section are concatenated in source order.
- `.bss` may contain only `.space` (fill 0) and `.align`.
- `.text` may contain data, but every instruction must start at a multiple of 4; otherwise the assembler reports an error and suggests `.align 2`.
- `.align n` aligns the absolute address. The gap is filled with `nop` in `.text` and with zeros in the other sections, so execution that falls into the gap continues.
- `.byte`, `.half`, `.word` and `.dword` accept values that fit the width as either a signed or an unsigned number (`.byte -1` and `.byte 255` are valid, `.byte 256` is not). Values may contain labels, e.g. `.dword handler` for a jump table. The assembler does not align data automatically.
- `.ascii` and `.asciz` accept several comma-separated strings.
- `.equ` may contain labels; such a name is then an address, not a constant (see Constant expressions).
- `.globl` has no effect without a linker; the assembler only checks that the symbol is defined.
- `.include` resolves its path relative to the directory of the file that contains it. A file that includes itself, directly or indirectly, is an error.

### Entry point

The entry symbol is a toolchain choice, not part of the architecture: it is set with the `--entry <symbol>` flag, defaulting to `_start`. The toolchain places that symbol's code at 0x8000_0000; if it cannot, it places a single `b <symbol>` there.

The reset address (0x8000_0000), on the other hand, is architectural and cannot be changed. Since a single b has a range of ±128 MiB, entry code reached by a branch must be in the first half of RAM (up to 0x8800_0000); if anything further is needed, the branch stub becomes movz / movk + br.

### Pseudo-instruction expansions

Expansions must be deterministic: if two assemblers translate the same source into different instruction sequences, the resulting binaries differ and comparison becomes meaningless.

Rule: the assembler produces the shortest sequence; if there are several options of equal length, the one with the lower hw is emitted first. **(v1.1)** "Shortest" is measured only among sequences made of addi, adr, movz and movk; the assembler does not search for a shorter expansion using other instructions (e.g. shifts or orri).

- `li xd, #k` — a single addi if k fits in 16 bits signed; otherwise one movz and as many movks as needed. movz writes the lowest non-zero quarter; no movk is emitted for zero quarters.
- `la xd, label` — adr if the target is within ±1 MiB; otherwise a movz / movk chain. Since RAM addresses fit in 32 bits, the long form is at most two instructions (a single movz for addresses whose low quarter is zero).

```
li x1, #0xDEADBEEFCAFEBABE
  movz x1, #0xBABE, lsl #0     = 0xBABE006C
  movk x1, #0xCAFE, lsl #16    = 0xCAFE086D
  movk x1, #0xBEEF, lsl #32    = 0xBEEF106D
  movk x1, #0xDEAD, lsl #48    = 0xDEAD186D
```

Since there is no MOVN, negative constants that do not fit in 16 bits take four instructions; see Versioning → Candidates.

### Example program

A complete program that prints a string over the UART and halts with exit code 0:

```
.text
.globl _start
_start:
    li   x20, #0x10000000     // UART base address
    la   x21, message
1:  ldrb x1, [x21, #0]        // next byte
    beqz x1, 2f               // done on null terminator
3:  ldr  x2, [x20, #8]        // STATUS
    andi x2, x2, #1           // tx ready?
    beqz x2, 3b
    str  x1, [x20, #0]        // DATA
    addi x21, x21, #1
    b    1b
2:  li   x0, #0               // exit code: success
    hlt

.data
message: .asciz "hello\n"
```

---

## Encoding examples

One instruction from each format, with its full 32-bit breakdown. These are the first vectors for the assembler and decoder tests.

| Instruction | Format | Encoding | Field breakdown |
|---|---|---|---|
| add x1, x2, x3 | R | 0x00031041 | RES0=000000 funct=00000 Rm=00011 Rn=00010 Rd=00001 op=000001 |
| sdiv x4, x5, x6 | R | 0x02662901 | RES0=000000 funct=10011 Rm=00110 Rn=00101 Rd=00100 op=000001 |
| addi x1, x2, #-5 | I | 0xFFFB1042 | imm16=1111111111111011 Rn=00010 Rd=00001 op=000010 |
| ldr x9, [x28, #16] | I | 0x0010E250 | imm16=0000000000010000 Rn=11100 Rd=01001 op=010000 |
| str x9, [x28, #-8] | S | 0xFFE9E618 | imm_hi=11111111111 Rt=01001 Rn=11100 imm_lo=11000 op=011000 |
| beq x1, xzr, .+64 | B | 0x001F0C20 | off_hi=00000000000 Rm=11111 Rn=00001 off_lo=10000 op=100000 |
| b .-16 | J | 0xFFFFFF28 | off26=11111111111111111111111100 op=101000 |
| bl lr, .+256 | A | 0x000207A9 | off21=000000000000001000000 Rd=11110 op=101001 |
| adr x5, .+2048 | A | 0x0040016E | off21=000000000100000000000 Rd=00101 op=101110 |
| movk x3, #0xBEEF, lsl #32 | IW | 0xBEEF10ED | imm16=1011111011101111 RES0=000 hw=10 Rd=00011 op=101101 |
| svc | R | 0x00000030 | all fields zero, op=110000 |

The two trapping words are listed here because they make a deliberate design decision visible:

| Word | Result |
|---|---|
| 0x00000000 | Undefined opcode 0x00 — a branch into uninitialized memory is caught immediately |
| 0xFFFFFFFF | Undefined opcode 0x3F — erased flash or an unreadable bus is caught the same way |

---

## Memory model

Basalt is little-endian and natural alignment is mandatory: a 64-bit access must be on an 8-byte boundary, a 32-bit access on 4 bytes, a 16-bit access on 2 bytes. A misaligned access raises an exception; there is no hardware support for split accesses.

Misaligned access is not supported because split accesses complicate both the data path and the pipeline's memory stage; the compiler and linker already guarantee alignment.

### Address width (v1.1)

The address space is 64 bits, but only the low 32 bits are decoded. **If any of bits 63–32 of the address is non-zero, the access produces a bus fault**: cause 3 for a load, cause 4 for a store, cause 8 for an instruction fetch. The full 64-bit value of the address is written to EVAL. Aliasing (ignoring the upper bits) is not used, so corrupted pointers do not silently go to another address.

If such an address is reached by a branch or ERET, the fault occurs not at the branch but at the fetch of the target: EPC and EVAL show the target address.

### Memory map

| Range | Region | Access |
|---|---|---|
| 0x0000_0000 – 0x0FFF_FFFF | Unmapped | Bus fault — catches null pointer accesses |
| 0x1000_0000 – 0x1000_FFFF | UART (MMIO) | Read/write, 64-bit only |
| 0x1001_0000 – 0x1001_FFFF | Timer (MMIO) | Read/write, 64-bit only |
| 0x1002_0000 – 0x7FFF_FFFF | Reserved | Bus fault |
| 0x8000_0000 – 0x8FFF_FFFF | RAM, 256 MiB | Read, write, execute |
| 0x9000_0000 – 0xFFFF_FFFF | Unmapped | Bus fault |

At reset, PC = 0x8000_0000. RAM is 256 MiB, and this value is part of the architecture, not left to configuration: every implementation starting from the same memory map is the precondition for comparative testing between them.

**(v1.1) Instruction fetch.** Only the RAM region is executable. A fetch from any address outside RAM (MMIO included) produces cause 8; EVAL = the fetch address.

### MMIO access rules (v1.1)

- The UART and timer regions are accessed only with **LDR and STR** (64 bits). A narrower access (LDRW, LDRB, STRH etc.) produces a bus fault: cause 3 for a load, cause 4 for a store. The alignment check is done before the bus fault (see *Multiple faults in one instruction*): for example, LDR to 0x1000_0004 produces cause 1, LDRB to 0x1000_0000 produces cause 3.
- Offsets within a region that have no register produce a bus fault: +0x18 and above in the UART, +0x10 and above in the timer.
- Writes to read-only registers (timer COUNT, UART STATUS) are ignored; they do not fault.
- Undefined bits of registers read as zero and are ignored on write.
- Accesses to the MMIO regions are not cached and not reordered.

### UART

| Offset | Register | Meaning |
|---|---|---|
| +0x00 | DATA | Write: send a byte (only bits 7–0 are used). Read: received byte |
| +0x08 | STATUS | bit 0 = tx ready, bit 1 = rx valid; read-only |
| +0x10 | CTRL | bit 0 = rx interrupt enable, bit 1 = tx interrupt enable |

**(v1.1)** Reading DATA while rx valid is 0 returns 0 and has no side effect.

The UART interrupt is level-triggered and has two sources: the assert condition is `(CTRL.rx_ie && STATUS.rx_valid) || (CTRL.tx_ie && STATUS.tx_ready)`. The two sources get separate cause codes; rx (17) has priority over tx (18), because unserviced rx data is lost while tx can wait.

The handler deasserts the interrupt through device state; there is no separate clear register:

- rx: reading DATA clears rx_valid, and the interrupt drops with it.
- tx: writing DATA clears tx_ready until the byte has been sent. If there is no more data to send, the handler must clear CTRL.tx_ie — otherwise, since tx_ready stays high, the interrupt re-triggers forever.

This tx interrupt behavior is a definition, not a trap: it means "I can accept a byte right now", which is continuously true when idle. The enable bit is the latch the handler closes when its queue empties.

### Timer

| Offset | Register | Meaning |
|---|---|---|
| +0x00 | COUNT | Current value of the free-running counter, read-only |
| +0x08 | COMPARE | Compare value. Reset value 0xFFFF_FFFF_FFFF_FFFF |

The timer interrupt is level-triggered: it is asserted exactly while COUNT >= COMPARE (unsigned). The handler deasserts the interrupt by writing a future value to COMPARE; there is no separate clear register.

```
ldr  x1, [x20, #0]      // COUNT
addi x1, x1, #10000     // next period
str  x1, [x20, #8]      // COMPARE -> interrupt drops
```

The reset value of COMPARE is all ones, so no timer interrupt is pending at boot and the boot code does not depend on the order in which it writes COMPARE and STATUS.IE.

The rate at which COUNT increments is left to the implementation; the architecture only guarantees that it increases monotonically. The deterministic timing mode used for comparative testing is defined in CONTRACTS.md.

Since v1.x is single-core, the memory ordering model is program order; no memory barrier instruction is needed.

---

## Exception and interrupt model

This section gives the complete rules for exceptions and interrupts: which event produces which cause code, how the entry sequence changes the architectural state, how priority is resolved and how the handler returns.

A minimal but complete model: two privilege levels, a single exception vector, eight system registers.

### Privilege levels

User (0) and supervisor (1). In user mode, ERET, MRS, MSR, WFI and HLT produce a privilege violation; SVC and BRK are allowed. There is no MMU — memory protection is the subject of a future version, so user mode currently restricts only instruction privilege.

### System registers

Accessed with MRS Rd, sys and MSR sys, Rn; the number is in the instruction's Rm field.

| # | Name | Access | Meaning |
|---|---|---|---|
| 0 | EPC | rw | PC of the instruction that trapped |
| 1 | ECAUSE | rw | Exception cause code |
| 2 | EVEC | rw | Address of the exception handler |
| 3 | ESTATUS | rw | STATUS before the exception |
| 4 | STATUS | rw | bit 0 = mode (0 user, 1 supervisor), bit 1 = IE (interrupt enable) |
| 5 | EVAL | rw | Value associated with the exception: faulting address or instruction word |
| 6 | SCRATCH | rw | Free for the kernel; used to switch stacks on a mode change |
| 7 | ICOUNT | ro | Number of retired instructions |

8 – 31 are reserved; they read as zero and writes are ignored.

When EVEC and EPC are written with MSR, the hardware clears the low two bits — the same rule as in BLR. This way a misaligned PC can never arise. The alternative to this rule, "an alignment exception on instruction fetch", was deliberately not chosen: with a misaligned EVEC, the exception would jump to the misaligned EVEC again, creating an unrecoverable loop.

**(v1.1) Unused bits.** In STATUS and ESTATUS only bit 0 and bit 1 are stored; bits 2–63 read as zero and are ignored on write. Masking ESTATUS too prevents ERET from carrying undefined bits into STATUS. ECAUSE, EVAL and SCRATCH store all 64 bits.

ICOUNT counts retired instructions, not cycles. The reason is implementation independence: the cycle count varies from implementation to implementation depending on pipeline depth and stall behavior, so it cannot be defined as an architectural register. The number of retired instructions, on the other hand, is the same in every implementation.

Precise definition: ICOUNT is the number of instructions retired before the MRS that reads it — the read does not include itself. An instruction that traps does not retire and is not counted. An exception or interrupt entry is not an instruction and is not counted. HLT retires and is counted. It is 64 bits wide, wraps, and writes are ignored.

### Cause codes

| Code | Cause | EVAL |
|---|---|---|
| 0 | Undefined instruction | Instruction word |
| 1 | Alignment fault, load | Faulting address |
| 2 | Alignment fault, store | Faulting address |
| 3 | Bus fault, load | Address |
| 4 | Bus fault, store | Address |
| 5 | Privilege violation | Instruction word |
| 6 | SVC | 0 |
| 7 | BRK | 0 |
| 8 | Bus fault, instruction fetch | Fetch address |
| 16 | Timer interrupt | 0 |
| 17 | UART rx interrupt | 0 |
| 18 | UART tx interrupt | 0 |

Codes 0–8 are synchronous, 16–18 asynchronous. A single vector is used: the handler dispatches by looking at ECAUSE. A single entry point was chosen over a vector table because dispatch costs a few instructions, while the hardware cost would be an adder and a mux.

### Priority

Three rules, in this order. All are required for determinism: if the tie-break rule differs between implementations, the same program behaves differently and the cause can take days to find.

1. **Synchronous exceptions come before asynchronous interrupts.** If an instruction produces a fault while an interrupt is pending, the fault is taken; the interrupt stays pending and is taken after the handler returns. Otherwise the faulting instruction's cause information would be lost.
2. **(v1.1) Multiple faults in one instruction.** If an instruction meets more than one synchronous exception condition, only one is taken, in this order:
   1. Bus fault, instruction fetch (8)
   2. Undefined instruction (0)
   3. Privilege violation (5)
   4. Alignment fault (1 / 2)
   5. Bus fault, load / store (3 / 4)

   First "does this instruction exist", then "is it permitted", then "is the address aligned", and last "does the address exist". Example: in user mode, an unassigned funct within opcode 0x30 produces cause 0, not 5. SVC (6) and BRK (7) do not overlap with any condition.
3. **When several asynchronous interrupts are pending, the lower cause code wins** — the order is timer (16), UART rx (17), UART tx (18). In hardware this is just a priority encoder; new devices get their cause codes in priority order.

### Exception entry and return

When an exception is taken, these six steps happen atomically:

1. EPC ← PC of the instruction that trapped
2. ECAUSE ← cause code
3. EVAL ← associated value
4. ESTATUS ← STATUS
5. STATUS.mode ← supervisor, STATUS.IE ← 0
6. PC ← EVEC

ERET does the reverse: STATUS ← ESTATUS, then PC ← EPC.

EPC always points to the trapping instruction itself, SVC included. The syscall handler must add 4 to EPC before returning, otherwise SVC loops forever. The rule was kept single and without exceptions: what prevents two implementations from diverging is never having "sometimes PC, sometimes PC+4".

Asynchronous interrupts are taken only while STATUS.IE = 1 and at an instruction boundary. In that case EPC points to the first instruction not yet executed. **(v1.1)** An instruction boundary is the point after an instruction retires and before the next one starts; the boundary immediately after an MSR that sets IE to 1, or after an ERET, is included. That is, a pending interrupt can be taken immediately after the instruction that enables IE; if taken after an ERET, EPC points to the ERET's return target.

### Nested exceptions

The entry sequence unconditionally overwrites EPC and ESTATUS; the hardware keeps no stack. Before re-enabling interrupts or doing anything that might trap, the handler must save EPC and ESTATUS on its own stack. This is a software contract; the hardware does not enforce it.

The only hardware protection is against a double fault: if an instruction fetch bus fault occurs in supervisor mode, with interrupts disabled and PC == EVEC, the processor halts. So when EVEC points to an unmapped address, the result is a diagnosable halt instead of an infinite exception loop. **(v1.1)** The double-fault halt is not an instruction: it does not retire, does not increment ICOUNT and performs none of the exception entry steps.

### Boot sequence

After reset, the processor is in supervisor mode with interrupts disabled and PC = 0x8000_0000. The order for boot code: set up the stack → write EVEC → initialize the UART → set the timer COMPARE → set STATUS.IE to 1.

---

## Edge cases

Every point where two implementations could diverge is pinned down here. Each rule in this section corresponds to a test vector.

### Division

No trap is produced; the result is defined.

| Case | SDIV | SREM | UDIV | UREM |
|---|---|---|---|---|
| Rm = 0 | −1 | Rn | 2⁶⁴−1 | Rn |
| Rn = −2⁶³, Rm = −1 | −2⁶³ | 0 | — | — |

Signed division truncates toward zero and the remainder takes the sign of the dividend: −7 / 2 = −3, −7 % 2 = −1. Floored semantics are not used.

This choice has a verifiable consequence and should be used as a one-line invariant in the test suite: Rn = SDIV(Rn, Rm) × Rm + SREM(Rn, Rm). The invariant holds without exception, including the edge cases above — it is also true for division by zero (−1 × 0 + Rn = Rn) and for −2⁶³ ÷ −1 (with a wrapping multiply). The same holds for the unsigned pair.

Division by zero not trapping is deliberate: the divider does not need to inject an exception into the pipeline, and the check is done in software with a beqz.

### Shifts and single-operand instructions

| Case | Behavior |
|---|---|
| Rm[63:6] in a register shift | Ignored; only the low 6 bits are used |
| imm[15:6] ≠ 0 in an immediate shift | RES0; the hardware ignores it, the assembler produces zero |
| Rn = 0 for CLZ | Result is 64 |
| Rm for CLZ, RBIT, REV | Ignored; the assembler writes xzr |
| Signed and unsigned for MUL | The low 64 bits are the same; the distinction exists only in SMULH / UMULH |

### Reserved fields and undefined instructions

RES0 fields (bits 31–26 in the R format, 15–13 in the IW format, unused Rm / Rn fields) are ignored by the hardware and do not trap. The assembler must produce zero, and software cannot rely on these bits continuing to be ignored — future versions may assign them.

Cases that trap: an unassigned opcode (0x00, 0x3F and the empty slots), an unassigned funct within opcode 0x01 or 0x30, a privileged instruction in user mode. All go to the handler with cause code 0 or 5; if both apply, 0 (see Priority).

The practical meaning of 0x00 being undefined: a program that branches into uninitialized memory (all zeros) does not silently execute a sequence of NOPs, it traps immediately.

### XZR

A write to xzr is always discarded — load instructions included: `ldr xzr, [x1]` reads memory, the alignment and bus checks are performed, and the result is discarded. `bl xzr, label` becomes an unconditional branch that writes no return address.

### Instructions that read and write the same register (v1.1)

An instruction's source operands are always the values from before the instruction. `blr lr, lr, #0`, `ldr x1, [x1, #8]` and `add x1, x1, x1` work according to this rule.

### Reset state

| Item | Value |
|---|---|
| PC | 0x8000_0000 |
| STATUS | Supervisor mode, interrupts disabled |
| x31 | 0 |
| x0 – x30 | Architecturally undefined |
| EVEC, EPC, ECAUSE, EVAL, SCRATCH | Architecturally undefined |
| ESTATUS | Architecturally undefined |
| ICOUNT | 0 |
| UART CTRL | 0 — both interrupts disabled |
| Timer COMPARE | 0xFFFF_FFFF_FFFF_FFFF |
| RAM contents | Architecturally undefined |

Everything that is "architecturally undefined" must be set to the same deterministic value in every implementation. The spec does not allow software to rely on these values, but to test two implementations comparatively, both must start from the same state. The recommended value is zero; CONTRACTS.md makes it mandatory for BA64 implementations.

---

## Hardware notes

The whole point of the encoding is this: decode can be done in a single pass, without masks or shifts. The complete field extraction:

```verilog
// Field extraction — no masks, no shifts
wire [5:0]  opcode   = instr[5:0];
wire [4:0]  funct    = instr[25:21];

// Register ports: same position in every format, no muxes
wire [4:0]  rd_addr  = instr[10:6];   // write
wire [4:0]  rn_addr  = instr[15:11];  // read 1
wire [4:0]  rm_addr  = instr[20:16];  // read 2

// ALU control is a direct wire in the R format
wire [4:0]  alu_ctrl = instr[25:21];

// Load type, store size, branch condition: low bits of the opcode
wire [2:0]  ld_type  = instr[2:0];
wire [1:0]  st_size  = instr[1:0];
wire [2:0]  br_cond  = instr[2:0];

// Sign extension: five forms, all from instr[31]
wire [63:0] imm_i  = {{48{instr[31]}}, instr[31:16]};
wire [63:0] imm_s  = {{48{instr[31]}}, instr[31:21], instr[10:6]};
wire [63:0] imm_b  = {{46{instr[31]}}, instr[31:21], instr[10:6], 2'b00};
wire [63:0] imm_j  = {{36{instr[31]}}, instr[31:6], 2'b00};
wire [63:0] imm_a  = {{43{instr[31]}}, instr[31:11]};           // ADR, byte
wire [63:0] imm_bl = {{41{instr[31]}}, instr[31:11], 2'b00};    // BL, x4
```

All five being a single concatenation is the payoff of moving the opcode to the low bits: since instr[31] is always the sign bit, there is no mux tree selecting by format.

### Blocks removed from the datapath

| Block | In a classic single-opcode-field design | In Basalt |
|---|---|---|
| Register address muxes | 3: write target selection and two read ports | None |
| ALU control unit | Separate block: ALUOp + funct → 4 bits | None, direct wire |
| Sign extension mux | Different bit position per format | None, all from bit 31 |
| Flag forwarding path | Required | None |
| Flag hazard detection | Required | None |

Three hazard classes remain in the pipeline: register RAW, load-use and branch. There is no fourth class for flag dependencies.

---

## Out of scope

Six things were deliberately left out. The rationale for each is written down, because the question "why isn't this here" gets asked again by every new team member.

| Feature | Rationale | Coming back |
|---|---|---|
| SIMD / vector | Requires a separate 128-bit register file, lane-size encoding, saturating arithmetic and alignment rules — an ISA extension in its own right | v1.2 |
| Floating point | Separate register file and IEEE 754 rounding modes; high hardware cost | v1.2 |
| LDP / STP | Requires a second write port on the register file; the only gain is function prologue density | Probably never |
| MADD / MSUB | Requires a third read port; MUL + ADD is two instructions | Probably never |
| Atomics and barriers | Useless on a single core. A memory ordering model must be written first for them to be meaningful | Together with multi-core |
| MMU / paging | Page table walk, TLB, page fault exceptions. User mode currently restricts only instruction privilege | A future version |

---

## Versioning

v1.0 (Nov 21, 2026) is frozen. v1.1 (Nov 28, 2026) is a clarification release and is frozen with this document. The purpose of freezing is that implementations written against the spec do not chase a moving target.

L12 – L16 (Dec 5, 2026) were added to v1.1 while the assembler was being written. They define only the assembly language: no encoding, no instruction and no architectural behavior changes, so the ISS and the RTL are not affected.

Each item in the change log carries one of two labels:

- **Clarification** — pins down a point v1.0 left undefined; does not change the behavior of any program that is correct under v1.0. The encoding does not change.
- **Candidate** — a feature considered for addition in a future version; not yet a decision, and implementations do not implement it.

### Decisions closed in v1.0

- RAM is 256 MiB, 0x8000_0000 – 0x8FFF_FFFF. It was not left to configuration because every implementation must start from the same memory map.
- ICOUNT is readable only from supervisor mode; there is no unprivileged read path for user mode.
- A block device was deferred to a future version; programs are loaded over the UART. In simulation, the program image is preloaded into RAM by the testbench (CONTRACTS.md, S2).

### v1.1 change log

| # | Label | Section | Decision |
|---|---|---|---|
| L1 | Clarification | Branch; Edge cases | In BLR, the target is computed from the old value of Rn, and Rd is written afterward. General rule: source operands are always the values from before the instruction. |
| L2 | Clarification | System registers | In STATUS and ESTATUS, bits 2–63 read as 0 and are ignored on write. ECAUSE, EVAL, SCRATCH store all 64 bits. |
| L3 | Clarification | Memory model → Address width | If any of bits 63–32 of the address is non-zero, bus fault (3 / 4 / 8); EVAL is the full 64-bit address. No aliasing. |
| L4 | Clarification | Memory model → MMIO | MMIO accessed only with LDR / STR; narrower access is a bus fault. An offset with no register is a bus fault. Writes to read-only registers are ignored. Reading DATA while rx valid is 0 returns 0. Undefined bits read as 0. |
| L5 | Clarification | Memory map | Instruction fetch from outside RAM is cause 8. |
| L6 | Clarification | Priority | Multiple faults in one instruction: 8 → 0 → 5 → 1/2 → 3/4. An unassigned funct in user mode is cause 0. |
| L7 | Clarification | System; ICOUNT | HLT retires and is counted in ICOUNT; cause 5 in user mode. The double-fault halt does not retire. Exception entry does not increment ICOUNT. |
| L8 | Clarification | Assembly syntax | The only form for MOVZ / MOVK is `lsl #N`, N ∈ {0, 16, 32, 48}; `lsl #0` if omitted. The disassembler always prints `lsl #N`. |
| L9 | Clarification | Pseudo-instruction expansions | "Shortest sequence" is measured only among addi / adr / movz / movk. In li, no movk is emitted for a zero quarter. The long la is at most two instructions. |
| L10 | Clarification | Exception entry and return | Interrupts are checked at the boundary after every retire; they can be taken immediately after the MSR that enables IE and after ERET (after ERET, EPC = return target). |
| L11 | Clarification | UART; Timer; Reset state | Only bits 7–0 are used on a write to UART DATA. The timer comparison COUNT >= COMPARE is unsigned. The COUNT increment rate is left to the implementation. ESTATUS was added to the reset state table as "architecturally undefined". |
| L12 | Clarification | Assembly syntax → line structure | `;` separates statements on one line. A line may carry several labels; labels may be indented. Block comments may span lines and do not nest. |
| L13 | Clarification | Assembly syntax → literals | `_` digit separators; literals fit in 64 bits; string and character escapes `\n \t \r \0 \\ \' \"` and `\xHH`. Directive and system register names are case-insensitive. |
| L14 | Clarification | Assembly syntax → names | `x31` and leading-zero names are not register names. Label and `.equ` names may not be register names and share one namespace. `.req` also conflicts with pseudo-instruction mnemonics, system register names and live `.req` names; its scope is the physical file. The disassembler prints x31 as `xzr` in both modes. |
| L15 | Clarification | Assembly syntax → operands and expressions | `#` only in instruction operands. Branch targets are expressions. 64-bit wrapping arithmetic, `/` truncates, `>>` arithmetic, unary `-`, division by zero is an error; C operator precedence, left-associative. Constant-only arguments for `.space`, `.align`, `.org`, `li`. I-format immediates −32768 … 32767; shift immediates 0 … 63. Operand forms for CLZ / RBIT / REV, operand-less system instructions, MRS / MSR and the `blr xn` form. The pseudo-instruction list is complete. |
| L16 | Clarification | Assembly syntax → directives | Section switching, `.bss` contents, instruction alignment in `.text`, `.align` on absolute addresses with `nop` fill in `.text`, data value ranges and labels in data, multiple strings in `.ascii` / `.asciz`, `.equ` with labels, `.globl` check, `.include` path resolution and cycles. |

### Candidates

| # | Feature | Note |
|---|---|---|
| C1 | MOVN | Currently every negative constant that does not fit in 16 bits takes four instructions (movz + 3 movk). The empty 0x2F slot (IW format, next to MOVZ / MOVK) should be considered. |