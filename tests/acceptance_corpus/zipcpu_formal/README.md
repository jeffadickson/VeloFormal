# ZipCPU Complete RTL + Upstream Formal Verification Corpus

All **9 ZipCPU repositories** with complete RTL (`rtl/`) and upstream formal verification suites (`bench/formal/`, `.sby`, formal bus VIPs `fwb_*`, `faxil_*`, `faxi_*`, `f_stream`, etc.).

- Total files staged: **464**
- RTL modules with `` `ifdef FORMAL ``: **198** (`manifest_zipcpu_formal.tsv`)
- Upstream SymbiYosys `.sby` formal configs: **143** (`manifest_zipcpu_sby.tsv`)

| Repository | Files | Modules w/ `` `ifdef FORMAL `` | `.sby` Configs |
| :--- | :---: | :---: | :---: |
| `ZipCPU/wb2axip` | 129 | 59 | 42 |
| `ZipCPU/wbuart32` | 16 | 6 | 5 |
| `ZipCPU/sdspi` | 61 | 25 | 18 |
| `ZipCPU/zipcpu` | 97 | 46 | 38 |
| `ZipCPU/vgasim` | 66 | 30 | 15 |
| `ZipCPU/dspfilters` | 32 | 8 | 9 |
| `ZipCPU/dblclockfft` | 24 | 9 | 9 |
| `ZipCPU/qspiflash` | 13 | 4 | 3 |
| `ZipCPU/dbgbus` | 26 | 11 | 4 |
| **Total** | **464** | **198** | **143** |
