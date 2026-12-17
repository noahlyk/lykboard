# Receiver v3: routed, for review

Branch `wireless-receiver-v3`. The board is now **routed** and the fab pack in `fab/` is regenerated (this file kept its old name so links hold). Details, evidence and the buy list: `docs/wireless.md` section 7, "Board v3 routed".

![top 3D](../../docs/img/receiver-v3-3d-top.png)
![bottom 3D](../../docs/img/receiver-v3-3d-bottom.png)
![top copper](../../docs/img/receiver-v3-2d-top.png)
![bottom copper](../../docs/img/receiver-v3-2d-bottom.png)

| Item | Status |
|---|---|
| Size | 11.4 x 17.35 x 0.8 mm, unchanged; LED and button did not move |
| BC840M pad orientation | not mirrored: Fanstel Eagle package, datasheet p. 15 figure and the EV-BC840 Gerber agree. Physical module not tried |
| `tools/check.py` (full) | run: 0 DRC violations, 0 unconnected, courtyards, mask dams, via gaps, angles, keep-out, pin audit, USB skew 0.03 mm |
| Render | looked at, top and bottom |
| Not verified | RF, certification of this layout, shell fit, module notch dimension (Eagle vs STEP differ; keep-out covers both) |
| Buy | module from Mouser; only 5 lines at LCSC (UPS 10 USD per line past five); stock of the Mouser/DigiKey lines not read |

Open choices still yours: pad size 0.3 vs 0.4, button height (shell), LED 0603 vs 0402, which module to order.
