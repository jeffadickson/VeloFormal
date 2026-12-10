# Example 42 Questa-compatible `.do` Tcl script exercising:
# - Tcl `set` / `$var` expansion
# - Backslash `\` line continuations and `{...}` grouping
# - `vlog` flag skipping (`-work work`) and `formal compile`
# - `formal verify` + `xcheck verify` with bit-accurate shifts

set TOP_MOD tx_burst_sva
set SRC_FILE tx_burst_sva.sv

vlog -work work \
    $SRC_FILE
formal compile -d $TOP_MOD -work work $SRC_FILE
formal verify -depth 10 -engine auto
