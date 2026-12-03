# ZipCPU Formal Suite Results (SBY + `.vfc` + Cameo.Formal `.cameo`)

| Suite | Total | PASS | FAIL | TIMEOUT |
| :--- | :---: | :---: | :---: | :---: |
| Upstream `.sby` (`veloformal sby`, 20s cap, 8 workers) | 143 | **23** | 35 | 85 |
| VeloFormal `.vfc` Contracts (`veloformal contract`, 15s cap) | 91 | **10** | 14 | 67 |
| Cameo.Formal `.cameo` Contracts (`veloformal contract`, 15s cap) | 91 | **11** | 13 | 67 |

- **`.vfc` vs `.cameo` parity:** 89 / 91 identical outcomes.
- Full per-project results: `contracts/results_sby.tsv` and `contracts/results_vfc_cameo.tsv`.
