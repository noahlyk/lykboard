# Wireless simulation: the table before channel adaptation

The output of `radio-sim run all --markdown` at commit `99ee238` (`test(radio-sim): Wi-Fi grid, microwave, Bluetooth
neighbours and range-edge scenarios (baseline before channel adaptation)`), which has the new scenarios and the firmware logic of
`2153c66`: the dongle starts on RF channel 5, the keyboard sweeps four fixed channels, the 250 ms silence timer moves the dongle.
Same seeds, same air model as the table in `wireless-sim-report.md`; `firmware/tools/radio-sim-report.sh` joins the two into the
"Before and after" table. Not regenerated: it is the reference. (Two scenarios, `wifi13-arrives` and `wifi-comes-and-goes`, were
run on that code with their scenario definition and the `SetInterferers` action added to the harness only.)

| scenario | seed | p50 ms | p99 ms | p99.9 ms | max ms | states lost | air retransmits | max stuck ms | radio duty % | radio mA (avg) | UART resends | result |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| clean-steno | 1 | 1.71 | 3.89 | 4.97 | 5.10 | 0/2082 (0.000 %) | 0.0 % | 8.43 | 4.075 | 0.53 | 0 | pass |
| clean-roll | 2 | 1.69 | 2.46 | 2.71 | 3.14 | 0/1620 (0.000 %) | 0.0 % | 3.13 | 5.263 | 0.68 | 0 | pass |
| clean-gaming | 3 | 1.64 | 2.64 | 2.75 | 2.75 | 0/362 (0.000 %) | 0.0 % | 2.70 | 4.400 | 0.57 | 0 | pass |
| wifi-busy | 4 | 3.85 | 66.32 | 88.82 | 89.81 | 0/1996 (0.000 %) | 63.2 % | 95.34 | 19.036 | 2.47 | 329 | pass |
| wifi-saturated | 5 | 13.02 | 108.41 | 140.58 | 142.37 | 0/2162 (0.000 %) | 78.5 % | 142.58 | 35.896 | 4.67 | 876 | FAIL: p50 ms 13.02 > 5.00 |
| ble-overlap | 6 | 1.74 | 4.16 | 17.33 | 19.39 | 0/2082 (0.000 %) | 3.0 % | 21.62 | 4.381 | 0.57 | 7 | pass |
| burst-loss | 7 | 1.78 | 82.36 | 120.14 | 122.21 | 0/2202 (0.000 %) | 31.7 % | 118.58 | 8.947 | 1.16 | 96 | pass |
| hand-shadow | 8 | 1.77 | 511.69 | 814.36 | 839.43 | 222/2146 (10.345 %) | 62.1 % | 154.00 | 18.130 | 2.36 | 310 | pass |
| range-12m-wall | 9 | 1.73 | 4.32 | 5.49 | 6.00 | 0/2186 (0.000 %) | 2.2 % | 10.54 | 4.495 | 0.58 | 0 | pass |
| dup-reorder | 10 | 1.83 | 18.27 | 19.67 | 20.27 | 0/2126 (0.000 %) | 14.0 % | 25.91 | 5.756 | 0.75 | 30 | pass |
| bit-errors | 11 | 1.78 | 12.28 | 18.35 | 21.67 | 0/2088 (0.000 %) | 8.0 % | 24.83 | 4.986 | 0.65 | 12 | pass |
| uart-noise | 12 | 1.97 | 14.17 | 22.59 | 26.57 | 0/2098 (0.000 %) | 0.0 % | 30.49 | 4.118 | 0.54 | 314 | pass |
| dongle-unplug | 13 | 1.73 | 4.29 | 435.20 | 761.53 | 191/2136 (8.942 %) | 47.5 % | 8.59 | 11.863 | 1.54 | 165 | pass |
| keyboard-reboot | 14 | 1.68 | 3.73 | 5.06 | 5.19 | 0/2082 (0.000 %) | 0.0 % | 8.12 | 4.108 | 0.53 | 0 | pass |
| host-suspend | 15 | 1.70 | 4.21 | 21.18 | 21.18 | 0/2096 (0.000 %) | 0.0 % | 26.18 | 4.107 | 0.53 | 0 | pass |
| no-dongle | 16 | 0.00 | 0.00 | 0.00 | 0.00 | 2/2 (100.000 %) | 100.0 % | 0.00 | 1.954 | 0.25 | 1 | pass |
| idle-tier | 17 | 0.00 | 0.00 | 0.00 | 0.00 | 0/0 (0.000 %) | 0.0 % | 0.00 | 0.415 | 0.05 | 0 | pass |
| clean-plus8dbm | 18 | 1.70 | 3.61 | 4.58 | 4.76 | 0/2132 (0.000 %) | 0.0 % | 8.59 | 4.194 | 0.74 | 0 | pass |
| replay-flood | 19 | 1.73 | 3.78 | 4.91 | 5.60 | 0/2112 (0.000 %) | 0.0 % | 8.17 | 4.119 | 0.54 | 0 | pass |
| wifi1-30 | 30 | 3.51 | 50.85 | 78.00 | 83.18 | 0/2168 (0.000 %) | 53.0 % | 88.92 | 15.062 | 1.96 | 188 | pass |
| wifi1-60 | 31 | 268.25 | 777.47 | 916.03 | 920.81 | 160/2166 (7.387 %) | 92.7 % | 570.00 | 90.923 | 11.82 | 1696 | FAIL: p50 ms 268.25 > 5.00; avg radio mA 11.82 > 6.00; loss 0.0739 > 0.0200; stuck 570.0 ms > 200.0 |
| wifi1-90 | 32 | 1.69 | 3.76 | 4.80 | 4.95 | 0/2174 (0.000 %) | 0.1 % | 8.15 | 4.230 | 0.55 | 0 | pass |
| wifi6-30 | 40 | 1.72 | 3.71 | 4.11 | 4.18 | 0/2150 (0.000 %) | 0.0 % | 8.57 | 4.175 | 0.54 | 0 | pass |
| wifi6-60 | 41 | 1.68 | 3.88 | 4.84 | 6.19 | 0/2174 (0.000 %) | 0.0 % | 8.14 | 4.222 | 0.55 | 0 | pass |
| wifi6-90 | 42 | 1.72 | 4.01 | 4.57 | 5.20 | 0/2142 (0.000 %) | 0.0 % | 8.63 | 4.173 | 0.54 | 0 | pass |
| wifi11-30 | 50 | 1.70 | 3.89 | 4.98 | 5.70 | 0/2180 (0.000 %) | 0.0 % | 8.69 | 4.249 | 0.55 | 0 | pass |
| wifi11-60 | 51 | 1.74 | 3.85 | 4.62 | 5.46 | 0/2130 (0.000 %) | 0.0 % | 8.12 | 4.173 | 0.54 | 0 | pass |
| wifi11-90 | 52 | 1.71 | 3.84 | 5.32 | 5.78 | 0/2114 (0.000 %) | 0.0 % | 8.49 | 4.166 | 0.54 | 0 | pass |
| wifi-two-1-11 | 60 | 195.22 | 721.87 | 843.75 | 919.60 | 159/2246 (7.079 %) | 92.1 % | 615.00 | 87.603 | 11.39 | 1753 | FAIL: p50 ms 195.22 > 5.00; avg radio mA 11.39 > 6.00; loss 0.0708 > 0.0200; stuck 615.0 ms > 200.0 |
| wifi-two-6-11 | 61 | 1.70 | 3.92 | 4.64 | 5.34 | 0/2132 (0.000 %) | 0.0 % | 8.31 | 4.146 | 0.54 | 0 | pass |
| wifi-three-90 | 62 | 1.71 | 3.63 | 18.20 | 21.54 | 0/2170 (0.000 %) | 0.7 % | 8.17 | 4.289 | 0.56 | 2 | pass |
| microwave | 63 | 1.71 | 3.91 | 4.50 | 4.58 | 0/2142 (0.000 %) | 0.0 % | 8.73 | 4.158 | 0.54 | 0 | pass |
| ble-three | 64 | 1.79 | 17.26 | 28.81 | 29.87 | 0/2070 (0.000 %) | 11.6 % | 33.87 | 5.350 | 0.70 | 36 | pass |
| range-edge | 65 | 1.89 | 17.95 | 23.35 | 26.50 | 0/2120 (0.000 %) | 19.4 % | 30.10 | 6.481 | 0.84 | 36 | pass |
| wifi13-arrives | 66 | 1.75 | 3.97 | 4.44 | 5.10 | 0/2264 (0.000 %) | 0.0 % | 8.14 | 4.362 | 0.57 | 0 | pass |
| wifi-comes-and-goes | 67 | 34.37 | 667.15 | 776.66 | 777.35 | 96/2632 (3.647 %) | 85.9 % | 593.75 | 53.051 | 6.90 | 1221 | FAIL: p50 ms 34.37 > 5.00; avg radio mA 6.90 > 6.00; loss 0.0365 > 0.0200; stuck 593.7 ms > 200.0 |
