# Example 25: ZipCPU Formal Verification Corpus — Native `.sby` & VeloFormal `.vfc` DSL

This suite brings together **12 iconic formal verification examples** from Dan Gisselquist's [ZipCPU Formal Verification Courseware](https://zipcpu.com/tutorial/formal.html), Beginner Tutorial, and [ZipCPU Blog](https://github.com/ZipCPU/website/tree/master/examples) — running **both**:

1. **Native SymbiYosys / Verilog (`veloformal sby`, `prove`, `cover`, `vacuity`, `audit`)** on the original unmodified ZipCPU RTL and `.sby` files.
2. **VeloFormal `.vfc` v1.0 Contract DSL (`veloformal contract --no-formal --vacuity`, `audit`, `compose`, `emit-sva`)** proving the exact same ZipCPU RTL non-invasively with zero `` `ifdef FORMAL `` edits, automatic cycle-0 `$vfc_hist_valid` guards, built-in `handshake` / `fifo_scoreboard` templates, and 4-gate Anti-Cheating Trust Audits.

> **Upstream Attribution & Licensing**: Original Verilog (`.v`) and SymbiYosys (`.sby`) files are sourced verbatim from [`ZipCPU/website`](https://github.com/ZipCPU/website) by Dan Gisselquist, Ph.D. (Gisselquist Technology, LLC), with their original copyright and license headers (Public Domain or GPL v3) preserved intact. All `.vfc` contracts and documentation in this directory are part of VeloFormal (MIT).

## Summary Matrix

| # | Directory | ZipCPU Source | Native ZipCPU / `.sby` Result | VeloFormal `.vfc` DSL Result | Highlights |
|---|---|---|---|---|---|
| 01 | [`01_counter`](01_counter/) | Course Ex. 01 (`counter.v`) | `sby` catches uninit bug at cycle 0 (`FAIL`) | `counter_fixed.v` + `counter.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` | Classic "Hello World" BMC bug vs fixed unbounded proof |
| 02 | [`02_pastassert`](02_pastassert/) | Course Ex. 02 (`pastassert.v`) | `F_TESTID=1` `FAIL` at cycle 0; `F_TESTID=4` `PROVED` (k=1) | `pastassert.vfc` (`--no-formal`): `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` | `.vfc` eliminates manual `f_past_valid` boilerplate automatically |
| 03 | [`03_busyctr`](03_busyctr/) | Course Ex. 03 (`busyctr.v`) | Blank student exercise (pure RTL) | `busyctr.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` | Solves Ex. 03 non-invasively (`require`, `operation ... after 1 cycles`) |
| 04 | [`04_dblpipe`](04_dblpipe/) | Course Ex. 04 (`dblpipe.v` + `lfsr_fib.v`) | Blank student exercise (pure RTL) | `dblpipe.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` (85.7%) | Hierarchical signal invariants (`one.sreg == two.sreg`) |
| 05 | [`05_lfsr_equiv`](05_lfsr_equiv/) | Course Ex. 05 (`lfsr_equiv.v`, `lfsr_fib.v`, `lfsr_gal.v`) | `sby` (k-ind depth 12) `UNKNOWN`; `prove --engine pdr` `PROVED` | `lfsr_equiv.vfc`: `PROVED` (PDR), `REACHED`, `NON-VACUOUS` | Unbounded Fibonacci vs Galois LFSR equivalence via IC3/PDR |
| 06 | [`06_reqarb`](06_reqarb/) | Course Ex. 06 (`reqarb.v`) | Blank student exercise (pure RTL) | `reqarb.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` (66.7%) | Built-in `use handshake(o_req, !i_busy, o_data)` + `emit-sva` |
| 07 | [`07_wbpriarbiter`](07_wbpriarbiter/) | Course Ex. 07 (`wbpriarbiter.v`) | Blank student exercise (pure RTL) | `wbpriarbiter.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` (93.3%) | Full Wishbone priority arbitration & bus multiplexing contract |
| 08 | [`08_kitest`](08_kitest/) | Blog (`kitest.v`) | `sby` (`FORMAL_TEST=1`) `UNKNOWN`; `--engine pdr` `PROVED` | `kitest.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` (66.7%) | Shows k-induction vs PDR vs 1-line `sa == sb` invariant |
| 09 | [`09_dblshift`](09_dblshift/) | Quiz #11 (`dblshift.v`) | `sby` `UNKNOWN`; `--engine pdr` `PROVED` | `dblshift.vfc`: `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` (100%) | Mirror shift registers proved via PDR or bit-reversal invariant |
| 10 | [`10_axis18`](10_axis18/) | Blog (`axis18.v`) | `sby` `prf` `PROVED` (k=1) & `cvr` `PASS` at cycle 33 | `axis18.vfc` (`--no-formal`): `PROVED` (k=1), `NON-VACUOUS`, `AUDIT TRUSTWORTHY` (62.5%) | Native multiclock `(* gclk *)` proof + clean AXI-Stream `.vfc` contract |
| 11 | [`11_sfifo`](11_sfifo/) | Tutorial Ex. 10 (`sfifo.v`, Public Domain) | `prove` (`LGFLEN=4`, 16 entries) `PROVED` (k=1); `cover` (`LGFLEN=2`) all 5 `REACHED` | `sfifo.vfc` (`-G LGFLEN=2 --no-formal --engine pdr`): `PROVED` (PDR), `NON-VACUOUS` | 14-line `.vfc` `use fifo_scoreboard(...)` vs ~170-line manual `$anyconst` FSM |
| 12 | [`12_pitfalls`](12_pitfalls/) | Blog (`contradiction`, `skynet`, `ctr17`, `areset`) | `contradiction.sby` caught by `vacuity` & `audit`; `skynet.sby` circularly passes; `areset.sby` `prove` `PROVED` (k=1) & `cover` `PASS` | `compose` catches `cyberdyne_systems` bug; `ctr17.vfc` & `areset.vfc` `PROVED` (`areset`: 100% mutation) | Classic pitfalls + native `$global_clock` async-reset multiclock proof |

## Running the Examples

Run from the repository root (replace `veloformal` with `target/release/veloformal` or `cargo run --release -p vf-cli --`):

```bash
# 01: Counter — original Exercise 01 BMC bug vs fixed RTL + .vfc contract + Trust Audit
veloformal sby examples/25_zipcpu_formal/01_counter/counter.sby
veloformal contract examples/25_zipcpu_formal/01_counter/counter_fixed.v \
    --spec examples/25_zipcpu_formal/01_counter/counter.vfc --depth 25 --vacuity
veloformal audit examples/25_zipcpu_formal/01_counter/counter_fixed.v \
    --spec examples/25_zipcpu_formal/01_counter/counter.vfc

# 02: Past Assertions — cycle-0 $past pitfall vs automatic .vfc history guards
veloformal sby examples/25_zipcpu_formal/02_pastassert/pastassert.sby
veloformal prove examples/25_zipcpu_formal/02_pastassert/pastassert.v -G F_TESTID=4
veloformal contract examples/25_zipcpu_formal/02_pastassert/pastassert.v --no-formal \
    --spec examples/25_zipcpu_formal/02_pastassert/pastassert.vfc --depth 25 --vacuity

# 03: Busy Counter — non-invasive .vfc solution + Trust Audit
veloformal contract examples/25_zipcpu_formal/03_busyctr/busyctr.v --no-formal \
    --spec examples/25_zipcpu_formal/03_busyctr/busyctr.vfc --depth 25 --vacuity
veloformal audit examples/25_zipcpu_formal/03_busyctr/busyctr.v --no-formal \
    --spec examples/25_zipcpu_formal/03_busyctr/busyctr.vfc

# 04: Dual Pipeline LFSRs — hierarchical .vfc invariants + Trust Audit
veloformal contract examples/25_zipcpu_formal/04_dblpipe/lfsr_fib.v \
    examples/25_zipcpu_formal/04_dblpipe/dblpipe.v --top dblpipe --no-formal \
    --spec examples/25_zipcpu_formal/04_dblpipe/dblpipe.vfc --vacuity

# 05: Fibonacci vs Galois LFSR Equivalence — PDR proof (native & .vfc)
veloformal prove examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_fib.v \
    examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_gal.v \
    examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_equiv.v --top lfsr_equiv --engine pdr
veloformal contract examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_fib.v \
    examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_gal.v \
    examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_equiv.v --top lfsr_equiv --no-formal \
    --spec examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_equiv.vfc --vacuity

# 06: Request Arbiter — .vfc `use handshake(...)` + Trust Audit + IEEE 1800 SVA export
veloformal contract examples/25_zipcpu_formal/06_reqarb/reqarb.v --no-formal \
    --spec examples/25_zipcpu_formal/06_reqarb/reqarb.vfc --vacuity
veloformal audit examples/25_zipcpu_formal/06_reqarb/reqarb.v --no-formal \
    --spec examples/25_zipcpu_formal/06_reqarb/reqarb.vfc

# 07: Wishbone Priority Bus Arbiter — .vfc + Trust Audit (93.3% mutation score)
veloformal contract examples/25_zipcpu_formal/07_wbpriarbiter/wbpriarbiter.v --no-formal \
    --spec examples/25_zipcpu_formal/07_wbpriarbiter/wbpriarbiter.vfc --vacuity
veloformal audit examples/25_zipcpu_formal/07_wbpriarbiter/wbpriarbiter.v --no-formal \
    --spec examples/25_zipcpu_formal/07_wbpriarbiter/wbpriarbiter.vfc

# 08 & 09: k-Induction (`kitest`) & Quiz #11 (`dblshift`) — PDR vs .vfc inductive invariant
veloformal prove examples/25_zipcpu_formal/08_kitest/kitest.v --engine pdr
veloformal contract examples/25_zipcpu_formal/08_kitest/kitest.v --no-formal \
    --spec examples/25_zipcpu_formal/08_kitest/kitest.vfc --depth 20 --vacuity
veloformal prove examples/25_zipcpu_formal/09_dblshift/dblshift.v --engine pdr
veloformal contract examples/25_zipcpu_formal/09_dblshift/dblshift.v \
    --spec examples/25_zipcpu_formal/09_dblshift/dblshift.vfc --vacuity

# 10: AXI-Stream Register Stage (`axis18`) — native multiclock .sby + .vfc + Trust Audit
veloformal sby examples/25_zipcpu_formal/10_axis18/axis18.sby
veloformal contract examples/25_zipcpu_formal/10_axis18/axis18.v --no-formal \
    --spec examples/25_zipcpu_formal/10_axis18/axis18.vfc --vacuity
veloformal audit examples/25_zipcpu_formal/10_axis18/axis18.v --no-formal \
    --spec examples/25_zipcpu_formal/10_axis18/axis18.vfc

# 11: ZipCPU Synchronous FIFO (`sfifo`) — original 2-value $anyconst proof vs 14-line .vfc scoreboard
veloformal prove examples/25_zipcpu_formal/11_sfifo/sfifo.v
veloformal cover examples/25_zipcpu_formal/11_sfifo/sfifo.v -G LGFLEN=2 --depth 12
veloformal contract examples/25_zipcpu_formal/11_sfifo/sfifo.v -G LGFLEN=2 --no-formal \
    --spec examples/25_zipcpu_formal/11_sfifo/sfifo.vfc --engine pdr --vacuity

# 12: Classic ZipCPU Pitfalls (`contradiction`, `skynet`, `ctr17`, `areset`)
# 12a. Contradiction ("proof that n == n + 1"): SBY passes vacuously -> VeloFormal vacuity & audit reject it!
veloformal sby examples/25_zipcpu_formal/12_pitfalls/contradiction.sby
veloformal vacuity examples/25_zipcpu_formal/12_pitfalls/contradiction.v
veloformal audit examples/25_zipcpu_formal/12_pitfalls/contradiction.v

# 12b. Skynet / Cyberdyne: naive assume/assert swap passes circularly -> VeloFormal blackbox `compose` catches it!
veloformal sby examples/25_zipcpu_formal/12_pitfalls/skynet.sby
veloformal compose examples/25_zipcpu_formal/12_pitfalls/skynet.v --top cyberdyne_systems --no-formal \
    --spec examples/25_zipcpu_formal/12_pitfalls/cyberdyne.vfc \
    --sub determine_fate_of_humanity=examples/25_zipcpu_formal/12_pitfalls/skynet.v:skynet:examples/25_zipcpu_formal/12_pitfalls/skynet.vfc

# 12c. ctr17 (missing inductive invariant) & areset (native $global_clock multiclock .sby + .vfc)
veloformal sby examples/25_zipcpu_formal/12_pitfalls/areset.sby
veloformal contract examples/25_zipcpu_formal/12_pitfalls/ctr17.v --no-formal \
    --spec examples/25_zipcpu_formal/12_pitfalls/ctr17.vfc --vacuity
veloformal contract examples/25_zipcpu_formal/12_pitfalls/areset.v --no-formal \
    --spec examples/25_zipcpu_formal/12_pitfalls/areset.vfc --vacuity
veloformal audit examples/25_zipcpu_formal/12_pitfalls/areset.v --no-formal \
    --spec examples/25_zipcpu_formal/12_pitfalls/areset.vfc
```
