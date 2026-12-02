# BA64 — CONTRACTS.md
 
Owner: Baran · Last updated: Nov 30, 2026 (S1 branch naming rule; S2 entry stub, `.org` and size limit; pending proposals P1–P5 added: new directories, ICOUNT and UART ports, mode selection, top module ownership) · Previous: Nov 28, 2026 (S3 STATUS fields, S5 two RAM ports, fault order and self-modifying code, S6 test RAM limit and test template) · Source: Basalt ISA (BA64) Specification v1.1
 
This file defines the contracts that make the two implementations of the Basalt ISA — the reference simulator (ISS, Baran) and the RTL core (Ahmet) — comparable on the same binary. The spec defines the architecture; this file defines how the tools, interfaces and test environment behave. Where the two conflict, the spec wins.
 
Change rule: every change to this file comes through a PR and is not merged without the other person's approval. A decision that affects the spec is also entered in the spec's change log.
 
---
 
## General principles
 
- **Name.** The architecture is called Basalt ISA, short form BA64; the repo is named BA64. "Bazalt-64" and "Hz64" are not used in any file, directory or symbol.
- **The spec is the referee.** When the ISS and RTL traces diverge, neither side is assumed correct by default. The spec is consulted; if the spec says nothing, the decision is written into the spec's change log and both sides are fixed accordingly.
- **Cross-testing.** The tests for a component are written from the spec by the person who did not write it.
---
 
## S1 — Repo layout
 
A single GitHub repo: BA64. main is protected; every PR is reviewed by the other person.
 
**Branch naming.** All work happens on branches cut from `main`, named `<name>/<topic>`: the owner's lowercase first name, then a short kebab-case topic, prefixed with the task ID when there is one (e.g. `baran/b3-assembler-lexer`, `ahmet/a1-decoder`, `baran/docs-contracts-spec`). The owner of the branch is the person who opens the PR; the other person reviews it. Branches are deleted after merge.
 
| Directory | Owner | Contents |
|---|---|---|
| `spec/` | Baran | Basalt ISA specification and change log |
| `CONTRACTS.md` | Baran | This file |
| `rtl/core/` | Ahmet | Core RTL (Verilog-2005) |
| `rtl/soc/` | Baran | Address decoder, bus fault, UART, timer RTL |
| `tb/` | Ahmet | RTL testbench, RAM model, trace writer |
| `sw/asm/` | Baran | Assembler |
| `sw/disasm/` | Baran | Disassembler |
| `sw/iss/` | Baran | Reference simulator |
| `tests/core/` | Baran | Core tests (directed, edge case, exception, interrupt, privilege) |
| `tests/toolchain/` | Ahmet | Assembler and disassembler tests |
| `tests/soc/` | Ahmet | UART, timer, bus fault tests |
| `tools/difftest/` | Ahmet | Diff runner, CI scripts, forbidden-construct scan |
 
Tests live in the directory of the person who wrote them; the author of the code under test touches that directory only through a PR and with the test author's approval.
 
> Pending proposal: `sw/isa/`, `sw/fuzz/`, `rtl/common/` and the top module directory — see **P1**, **P5**.
 
---
 
## S2 — Program image
 
The assembler produces two files; the ISS and the RTL testbench load the same image.
 
**Layout**
 
- The image starts at 0x8000_0000.
- Section order: `.text`, `.rodata`, `.data`, `.bss`. The start of each section is aligned to 8 bytes.
- The entry symbol (`--entry`, default `_start`) is at the start of `.text`; if not, the assembler places a single `b <symbol>` at 0x8000_0000 (spec → Entry point).
- **Entry stub.** When the stub is emitted, it is the first word of `.text`: the rest of `.text` starts at 0x8000_0004, and all label addresses are computed accordingly.
- `.bss` is written into the image as zeros. No crt0 is needed, and software does not have to rely on the reset value of RAM.
- There is no separate linker in v1.x; the assembler produces a flat image directly from a single source tree (via `.include`).
- **`.org` in a flat image.** A forward `.org` fills the gap with zeros. A backward `.org` (to an address lower than the current location in the section) or an `.org` outside the RAM region (0x8000_0000 – 0x8FFF_FFFF) is an assembler error.
- **Size limit.** The assembler checks only the architectural RAM limit: the whole image, `.bss` included, must fit in 256 MiB. The 1 MiB test RAM limit is enforced by the tb and the ISS when loading the image (S6), not by the assembler.
**`.bin`**
 
- A flat byte sequence starting at 0x8000_0000; its length is padded with zeros to a multiple of 8.
**`.hex`** (`$readmemh` compatible)
 
- Each line is one 64-bit word, 16 hex digits, lowercase, no prefix.
- Line n (counting from 0) is the word at address 0x8000_0000 + 8n.
- Little-endian: bits 7–0 of the word are the byte at the lowest address. The instruction at the lower address is in bits 31–0 of the word, the one at the higher address in bits 63–32.
---
 
## S3 — Retire trace format
 
Both sides print byte-for-byte identical text; the diff is done by text comparison.
 
**Format rules**
 
- One event per line; fields separated by a single space; no trailing whitespace; line ending `\n`.
- All numbers are lowercase hex, without a `0x` prefix, and fixed width: ICOUNT, address, register and data values 16 digits; instruction word 8 digits; cause 2 digits.
- Registers are written by number (`x5`), not by ABI name.
**Line types**
 
1. **Retire line** — one line for every instruction that retires, in this order:
   - ICOUNT (number of instructions retired before this instruction), PC, instruction word.
   - If there is a register write: the register and its new value. Writes to xzr and instructions that write no register do not include this field.
   - If there is a store (MMIO included): address, size (1, 2, 4, 8 bytes) and the value written (zero-extended according to size, 16 digits).
   - If there is a system register write (MSR): register number and the **stored** value (after masking and clearing of the low two bits).
   - On the retire line of ERET: the restored STATUS value (copied from ESTATUS, in its masked form).
   - Loads produce no separate field; the value read appears in the register write.
2. **Trap line** — one line for every exception and interrupt entry: cause, EPC, EVAL, new STATUS and new ESTATUS. Does not increment ICOUNT. No retire line is printed for the instruction that trapped. Printing STATUS and ESTATUS makes a bug that saves or restores the mode or IE incorrectly visible at the first trap.
3. **End line** — the single, final line: either `halt` and the value of x0 after HLT, or `doublefault` and the PC.
The field names and separators within lines (for example, how a register write is labeled) are fixed jointly in the first ISS and testbench PR and added to this section with example lines; after that date, changing them requires a PR to this file.
 
---
 
## S4 — Exit rule
 
- HLT ends the simulation. The 64-bit value of x0 is printed on the end line.
- Process exit code: 0 if x0 = 0, otherwise 1.
- A double fault fails the test.
- The instruction limit defaults to 10 000 000 retired instructions; it can be changed with a command-line flag. If the limit is exceeded, the test fails.
- Bytes written to UART DATA go to stdout — **from M3 onward.** M1 and M2 tests end with the exit code only.
- A test passes if its exit code is 0 and the ISS and RTL traces are identical.
---
 
## S5 — Core ↔ bus interface
 
The RTL boundary between Ahmet (rtl/core) and Baran (rtl/soc). All signals are in a single clock domain.
 
**Fetch port**
 
| Signal | Direction | Meaning |
|---|---|---|
| `if_addr[31:0]` | core → soc | Fetch address (multiple of 4) |
| `if_rdata[31:0]` | soc → core | Instruction word |
| `if_fault` | soc → core | Bus fault (cause 8) |
| `if_ready` | soc → core | Response ready; constant 1 in M1 |
 
**Data port**
 
| Signal | Direction | Meaning |
|---|---|---|
| `addr[31:0]` | core → soc | Access address |
| `wdata[63:0]` | core → soc | Data to write, placed in byte lanes |
| `wstrb[7:0]` | core → soc | Mask of bytes to write |
| `size[1:0]` | core → soc | Access size: 0 = 1, 1 = 2, 2 = 4, 3 = 8 bytes (for the MMIO size check) |
| `we`, `re` | core → soc | Write / read request |
| `rdata[63:0]` | soc → core | 8-byte-aligned 64-bit word; lane selection and extension are done in the core |
| `fault` | soc → core | Bus fault (cause 3 on load, 4 on store) |
| `ready` | soc → core | Response ready; constant 1 in M1 |
 
**Interrupt lines**: `irq_timer`, `irq_uart_rx`, `irq_uart_tx` — level signals generated combinationally from device state.
 
**Division of responsibility**
 
- **The core checks:** alignment (cause 1 / 2) and bits 63–32 of the address (L3; if non-zero, the request never goes out on the bus and the core produces cause 3 / 4 / 8). Per spec L6, the core checks **alignment first, then the upper bits**: a load that is both misaligned and has non-zero upper bits produces cause 1. An alignment fault cannot occur on fetch (the PC is always a multiple of 4), so the upper-bit check produces cause 8 directly.
- **The SoC checks:** the memory map (unmapped and reserved regions), fetch from outside RAM, MMIO size and offset rules (spec L4, L5); on a violation it raises `fault` / `if_fault`.
- `wstrb` must be consistent with `size` and `addr[2:0]`; the tb checks this on every access.
**RAM ports.** The RAM model is under tb/, not rtl/ (A9). Because the single-cycle core performs both a fetch and a load/store in the same cycle, the RAM model has **two ports**, and the RTL top module exposes both to the tb:
 
- **RAM fetch port** — read-only, 32 bits; same signal set as the fetch port (`addr[31:0]`, `rdata[31:0]`, `ready`). The SoC routes fetch requests that fall in the RAM region here.
- **RAM data port** — read and write, 64 bits; same signal set as the data port. The SoC routes load and store requests that fall in the RAM region here.
**Self-modifying code.** The result of storing to the code region is undefined in v1.x; tests and the fuzzer (B6) do not write to .text. The problem is not limited to the same cycle: in the single-cycle core and the ISS, a store affects the fetch of the very next instruction, while in the pipeline that instruction has already been fetched. So any store to the code region can make the pipeline and single-cycle traces diverge. Store addresses generated by the fuzzer are kept outside .text.
 
> Pending proposal: ICOUNT signal from core to soc, UART ports exposed to the tb, and test/FPGA mode selection — see **P2**, **P3**, **P4**.
 
---
 
## S6 — Tools
 
| Area | Choice |
|---|---|
| RTL simulation | Icarus Verilog (`iverilog -g2005`). CI and the diff runner run on Icarus. |
| Testbench | Verilog-2005, under tb/; trace and stdout output via `$fwrite` / `$write`, program image via `$readmemh` |
| Lint | `verilator --lint-only -Wall`, zero warnings. Verilator is used only for lint, not for simulation. |
| ISS, assembler, disassembler | Rust stable |
| Diff runner and CI scripts | Python 3 |
| CI | GitHub Actions; full diff test suite on every PR |
| Waveforms | GTKWave (Icarus VCD output) |
 
Tool versions are pinned in the CI configuration; upgrades are done through a PR.
 
**Consequences of choosing Icarus**
 
- **Speed.** The combinational divider in M1–M3 (a 64-stage restoring array) runs slowly in Icarus. Test programs are kept short accordingly; the instruction limit in S4 is lowered on the RTL side if needed. In M4, the number and length of fuzzer-generated programs are tuned to CI time.
- **RAM model and test RAM limit.** A full 256 MiB Verilog array consumes a lot of memory in Icarus. So the RAM model in the tb covers only the start of the RAM region: **1 MiB, 0x8000_0000 – 0x800F_FFFF.** It can be enlarged later through a PR.
  - At the start of simulation the tb explicitly fills this array with zeros (in Icarus the initial value is x), then loads the image.
  - If an access (fetch, load or store) goes to a RAM address outside this limit, the simulation stops with an explicit error message and the test fails. This is **not** a bus fault; the address is architecturally valid RAM, and the limit belongs only to the test environment.
  - **The ISS enforces the same limit via a command-line flag** and stops with the same message. The diff runner always turns this flag on, so a test that exceeds the limit stops at the same point on both sides. With the flag off, the ISS models the full 256 MiB.
  - The image (.bss included) must fit within this limit; if it does not, both the tb and the ISS stop while loading the image.
- **Divider and simulation speed.** The inputs of the combinational divider are driven only on DIV/REM instructions and held at zero on all other instructions (operand isolation). This is not an architectural rule but an implementation note for A4; it prevents the divider from being recomputed on every instruction in Icarus.
**Test template**
 
Every test program under `tests/` is written with these assumptions:
 
- Code, data and stack stay within the 1 MiB test RAM.
- sp is set, as the first thing, to **0x8010_0000** (top of the test RAM; 16-byte aligned). The architectural top of RAM, 0x9000_0000, is not used.
- A test ends successfully with `li x0, #0` and `hlt`, and unsuccessfully by writing a non-zero value to x0 and executing `hlt` (S4).
---
 
## S7 — Reset state
 
Every value the spec leaves "architecturally undefined" starts at **0** in both implementations:
 
- x0 – x30
- EVEC, EPC, ECAUSE, ESTATUS, EVAL, SCRATCH
- RAM contents: the RAM model in the tb initializes every address outside the image to 0; the ISS does the same.
The architectural reset values are as in the spec: PC = 0x8000_0000, STATUS = supervisor with IE = 0, ICOUNT = 0, UART CTRL = 0, timer COMPARE = 0xFFFF_FFFF_FFFF_FFFF.
 
---
 
## S8 — Test mode timing
 
So that the ISS, the single-cycle RTL and the pipeline RTL can produce the same trace, every timing-dependent behavior is tied to the number of retired instructions. Diff tests always run in this mode.
 
**Timer**
 
- COUNT = ICOUNT.
- A load that reads COUNT sees the number of instructions retired **before** it (the same rule as reading ICOUNT).
- The timer interrupt condition (COUNT >= COMPARE) is evaluated at every instruction boundary with current values.
**WFI**
 
- WFI is implemented as a nop in both implementations (the spec considers this conformant). This holds throughout v1.x, in both test mode and real hardware mode. Rationale: since COUNT advances only on retire, a real wait would never see the timer interrupt.
**Interrupt check point**
 
- Pending interrupts are checked after every instruction retires, before the next instruction starts (spec L10).
- An interrupt can be taken immediately after an MSR that sets IE to 1.
- If an interrupt is pending after ERET, it is taken immediately; EPC is the ERET's return target.
**UART**
 
- tx_ready is always 1; a byte written to DATA is considered sent immediately.
- rx input is supplied from a file as "ICOUNT, byte" pairs. When ICOUNT reaches that value, the corresponding byte is placed in DATA and rx_valid is raised; if the previous byte has not been read, the new one waits until the next read. The file format is added to this section in the first UART PR (M3).
**Real hardware mode (FPGA)**
 
- COUNT increments every clock and the UART runs at a real baud rate. No trace diff is done in this mode. The target of v1.x is simulation; porting to an FPGA (including external memory for the 256 MiB RAM and a UART bootloader) will be handled as a separate decision.
---
 
## Pending proposals (awaiting Ahmet's approval)
 
Status: **Proposal** · Baran, Nov 30, 2026. The items in this section are not yet part of the contract. Once Ahmet approves, each item is moved into the relevant S section and removed from here; a rejected or modified item is marked here with its rationale.
 
### P1 — New directories in S1
 
| Directory | Owner | Contents |
|---|---|---|
| `sw/` (root: `Cargo.toml`, `rust-toolchain.toml`) | Baran | A single Cargo workspace; members `isa`, `asm`, `disasm`, `iss`, `fuzz`. The Rust version is pinned here (S6). |
| `sw/isa/` | Baran | Shared Rust crate: opcode and funct tables, instruction formats, encode/decode, immediate rules, register and system register names. The assembler, disassembler and ISS take encodings only from here. |
| `sw/fuzz/` | Baran | B6 random program generator (M4). Language Rust, workspace member; added to the tools table in S6. |
| `rtl/common/` | Ahmet | Building blocks shared by the core and the SoC: `adder64` (R1, R4) and the dff/register module (R6). The SoC instantiates them and does not modify them. |
 
Rationale and risk:
 
- **`sw/isa/`.** Feeding all three tools from the same table makes encoding conflicts between them impossible. The cost: a bug in the table is invisible to an asm → disasm round-trip test. That bug is caught by Ahmet's independent decoder (the diff test) and by the encoding vectors in O3 written from the spec; the cross-testing rule is therefore considered sufficient assurance.
- **`rtl/common/`.** To follow the Rules, the SoC needs the core's building blocks: the unsigned `COUNT >= COMPARE` comparison in the timer is derived from adder64's subtraction per R4; COUNT, COMPARE, CTRL and the UART rx buffer are held in the dff/register module per R6. Calling these from inside `rtl/core/` would tie the SoC to the core's internal files; a shared directory makes ownership and the dependency explicit. The forbidden-construct scan in CI (the list of allowed modules for R1 and R6) covers this directory as well.
### P2 — ICOUNT signal in S5 (core → soc)
 
Problem: S8 says COUNT = ICOUNT in test mode, but S5 has no signal carrying retire information from the core to the SoC; the timer cannot be written without it.
 
Proposal:
 
| Signal | Direction | Meaning |
|---|---|---|
| `icount[63:0]` | core → soc | Current value of the architectural ICOUNT register: number of instructions retired so far |
 
- In test mode the timer has no counter of its own; the COUNT read and the `COUNT >= COMPARE` comparison use `icount` directly. This way the S8 rule "a load reading COUNT sees the number retired before it" is satisfied automatically, from the same source as an ICOUNT read, and two separate counters can never diverge.
- In the pipeline (A10), `icount` is the counter at the commit point; it does not need to change.
- Alternative (not recommended): a `retire` pulse and a separate counter in the timer. It keeps two copies; in the pipeline it must additionally be guaranteed that the update happens at exactly the same moment as ICOUNT.
- `icount` is also exposed from the top module to the tb; the rx timing in P3 uses it.
### P3 — UART ports to the tb in S5 (top → tb)
 
Problem: per S8, the tb feeds rx input from a file, and from M3 onward tx bytes go to stdout (S4); but the signals for these paths are not defined.
 
Proposal:
 
| Signal | Direction | Meaning |
|---|---|---|
| `uart_tx_data[7:0]` | soc → tb | Byte written to UART DATA (bits 7–0, L11) |
| `uart_tx_valid` | soc → tb | A store to DATA takes place in this cycle; the tb prints the byte to stdout |
| `uart_rx_data[7:0]` | tb → soc | Next rx byte |
| `uart_rx_valid` | tb → soc | The tb has a pending byte whose ICOUNT time has come |
| `uart_rx_ready` | soc → tb | The SoC accepted the byte (the rx buffer was empty); the tb moves on to the next entry in the file |
 
- The tb reads the "ICOUNT, byte" pairs in the rx file in order and raises `uart_rx_valid` when `icount` (P2) reaches the entry's value. The rule "if the previous byte has not been read, the new one waits" (S8) is implemented by the `uart_rx_ready` handshake.
- The file format is added in the first UART PR (M3), as stated in S8; the ISS's `--uart-rx` flag reads the same file.
### P4 — Test mode / real hardware mode selection
 
Proposal: a Verilog-2005 parameter `TEST_MODE` on the SoC top module, default 1.
 
- `TEST_MODE = 1`: COUNT = `icount`, tx_ready constant 1 (S8). Diff tests and CI run only in this mode.
- `TEST_MODE = 0`: COUNT increments every clock, the UART runs at a real baud rate. Only a placeholder in v1.x; its behavior is defined together with the FPGA decision (S8).
- Parameter instead of a port: it is constant at synthesis and cannot change during simulation; a signal bug that accidentally switches modes cannot occur.
### P5 — Owner and location of the top module
 
Problem: S5 says "the RTL top module exposes the two RAM ports to the tb", but the top module is not assigned to any directory or person in S1.
 
Proposal:
 
- `rtl/soc/soc.v` (Baran): only the SoC's own top module — address decoder, bus router, MMIO checks, UART, timer. It exposes the S5 fetch/data ports, the two RAM ports, the interrupt lines and the P3 ports.
- `rtl/top.v` (Ahmet): the system top that connects `core` and `soc`; it exposes the RAM ports, `icount` and the UART tb ports to the tb. Since A7 (single-cycle top integration) is already Ahmet's task, ownership falls to him. Added to S1 as a row.
- Alternative: build the top inside the testbench under `tb/` rather than as a separate file. Not recommended: Verilator lint and future FPGA synthesis need a top that is independent of the tb and subject to the Rules.
 
