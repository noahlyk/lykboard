# Keycap research (2026-11-27, web search only, nothing bought)

Constraints: 76 identical 1u caps (the tilted thumbs use the same cap, just rotated 20 degrees), the key pitch (now 19.16 mm, see the decision below; 18 mm when this was written),
low profile, blank, black, uniform row profile (no sculpt), stem that fits the Gateron low-profile Magnetic Jade.

## Facts found
- Gateron KS-33 and Kailh Choc V2 use an **MX-compatible stem**; Choc V1 caps (MBK/MCC) do **not** fit MX stems
  (Keebio guide (https://blog.keeb.io/low-profile-keycap-options-what-works-with-what/),
  Ergonaut Gateron LP guide (https://ergonautkb.com/docs/switches/gateron-low-profile/)).
- The Ergonaut table covers KS-27 and KS-33 only. **Nothing found confirms the stem or housing of the
  Magnetic Jade low profile**; treat it as KS-33-like until a sample is measured.
- **Width at 18 mm pitch:** the gap between caps is 18 mm minus the cap width. The Tai-Hao THT low-profile MX set is
  listed at 18.1 x 18.1 mm (Keebio (https://keeb.io/products/tai-hao-tht-low-profile-mx-keycap-set)): too wide for
  18 mm pitch, and it has legends. Blank MBK Choc caps are listed at 17.5 x 16.5 mm
  (SplitKB (https://splitkb.com/collections/all/products/blank-mbk-choc-low-profile-keycaps)): fit the pitch, but
  these are Choc V1 stems unless the listing says otherwise.
- Keychron LSA low-profile ABS sets have MX-style stems (Keychron (https://www.keychron.com/collections/keychron-low-profile-keycaps/products/low-profile-abs-full-set-keycap-set)),
  but they are sculpted (spherical, angled rows), the size is only in an image, and one review says third-party LSA does not fit
  Keychron stabilisers. Not uniform, so not ideal for steno.
- SplitKB SLK PBT blanks are uniform MX-stem low profile, 18 % shorter than DSA
  (SplitKB (https://splitkb.com/products/slk-pbt-blanks)); no width in mm was listed.
- Steno-specific: StenoToppers (https://github.com/CemraJC/stenotoppers) (3D-printed toppers for Plover boards).

## Ranking for this board (all unverified until a sample is measured)
1. SplitKB SLK PBT blanks (uniform, blank, MX stem, low): measure the width and the Jade stem fit first.
2. A Gateron/Keychron-style low-profile blank MX set with uniform rows, if one measures 17.0 mm or less.
3. MBK Choc blanks only if the Jade takes a Choc V1 stem (not expected).
Avoid: anything 18.0 mm or wider, sculpted sets (LSA/nSA rows), and legends.

## To do before buying a full set
Buy one 10-key sample of SLK blanks with the Jade samples, measure cap width, stem fit and bottom-out clearance,
then decide the pitch gap (a cap wider than about 17.5 mm would force a 19 mm pitch).


## User feedback (2026-11-27) and F10 flat keys
- SLK PBT blanks: rejected (bad for steno). MBK Choc: closer in shape but too angular at the edges. Tai-Hao: same
  shape problem, has legends. Keychron LSA: mixed key sizes, sculpted. StenoToppers: for modding staggered QWERTY
  boards, irrelevant here. The Keebio compatibility blog is only useful for stems, not for steno.
- **F10 "flat" keys** (the user's lead): SP Keyboards sells blank F10 flat keys as individual keys. The 1u key is
  **0.715 in (18.16 mm) square and 0.330 in (8.4 mm) tall**, Cherry-MX stem. Sources:
  https://spkeyboards.com/products/f10-profile-flat-keycaps and https://pimpmykeyboard.com/collections/flat-keys
- **Problem:** 18.16 mm is wider than the 18 mm pitch, so neighbouring caps would touch or overlap, and the tilted
  thumb pairs would collide first. They are also a normal-height key (8.4 mm), not a low-profile one, and they
  are sold per key, so 76 of them costs real money (price not checked).
- Options: (a) a wider pitch (chosen: 19.16 mm, 1 mm gap; board about 15 mm wider and 6 mm deeper, loses some of the tight steno
  spacing); (b) sand or trim the caps (not clean); (c) **custom 3D-printed flat caps at 17.0 mm with an MX
  stem**, modelled on F10 (a print service quote needed); (d) another flat, blank, uniform MX-stem set that
  measures 17.5 mm or less (not found yet).

## Decision (2026-11-27)
F10 flat keys (18.16 mm) with the key pitch raised to **19.16 mm** (1 mm gap). `pcb/layout.json` carries `pitch`
and `keycap`; the PCB generator, router, plate and checks derive everything from it, so a later pitch change is a
regenerate + re-route (`pcb/HANDOFF.md`). The "Width at 18 mm pitch" notes above are the reasoning that led here.

## Decision (2026-11-27)
- User wants the thinnest flat cap (vertical height as small as possible) and a uniform gap everywhere. Design cap:
  **SP Keyboards F5**, 0.720 in (18.29 mm) square, just over 0.150 in (3.8 mm) tall (https://spkeyboards.com/products/f15-profile-flat-keycaps).
  Gap 1.0 mm in both directions, so pitch **19.29 mm** (layout.html: PC = PR = 19.29, CAP = 18.29). F10 (18.16 mm, 8.4 mm tall) also fits
  (gap 1.13 mm). A cheap generic blank MX set (about $12-15, e.g. Opvise 104-key PBT) is the placeholder until F5.
- Open: F5 price and black blank availability; F5's stem is flush with the skirt, so check the cap does not hit the Jade housing before bottom-out.
