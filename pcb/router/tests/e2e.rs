//! End-to-end tests on small hand-made boards: board JSON in, result JSON out, and the result applied to the board
//! must leave every routable net in one piece.
// Grid maths: mm <-> cell index casts are deliberate and bounded by the grid size.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::suboptimal_flops,
    clippy::use_self,
    clippy::must_use_candidate,
    clippy::missing_const_for_fn,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::implicit_hasher
)]

mod common;

use common::{Synth, apply, settings};
use steno_router::complete;
use steno_router::model::{BoardJson, ResultJson};

fn run(b: &BoardJson, rip: bool) -> ResultJson {
    complete(b, settings(rip)).0
}

/// True when running the router again on the board would find nothing to do (every net is one island).
fn all_connected(b: &BoardJson) -> bool {
    let r = run(b, true);
    r.stats.nets_todo == 0
}

#[test]
fn two_pads_in_the_open_are_joined_by_one_straight_track() {
    let mut s = Synth::new(20.0, 10.0);
    let n = s.net("A");
    s.pad(n, 5.0, 5.0, 0.3, &["F.Cu"]);
    s.pad(n, 15.0, 5.0, 0.3, &["F.Cu"]);
    let r = run(&s.b, false);
    assert_eq!(r.connected, vec!["A"]);
    assert!(r.failed.is_empty() && r.vias.is_empty() && r.removed.is_empty());
    assert_eq!(r.tracks.len(), 1);
    let t = &r.tracks[0];
    assert_eq!((t.layer.as_str(), t.net, t.w), ("F.Cu", n, 0.2));
    assert!(
        (t.a[1] - t.b[1]).abs() < 1e-9 && (t.a[1] - 5.0).abs() <= 0.31,
        "horizontal inside the pads: {t:?}"
    );
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn a_diagonal_pair_uses_45_degrees_with_few_segments() {
    let mut s = Synth::new(20.0, 20.0);
    let n = s.net("A");
    s.pad(n, 4.0, 4.0, 0.3, &["F.Cu"]);
    s.pad(n, 12.0, 8.0, 0.3, &["F.Cu"]);
    let r = run(&s.b, false);
    assert_eq!(r.connected, vec!["A"]);
    assert!(r.tracks.len() <= 3, "{} segments", r.tracks.len());
    for t in &r.tracks {
        let (dx, dy) = ((t.b[0] - t.a[0]).abs(), (t.b[1] - t.a[1]).abs());
        assert!(
            dx < 1e-6 || dy < 1e-6 || (dx - dy).abs() < 1e-6,
            "not 0/45/90 degrees: {t:?}"
        );
    }
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn pads_on_opposite_layers_need_exactly_one_via() {
    let mut s = Synth::new(20.0, 10.0);
    let n = s.net("A");
    s.pad(n, 5.0, 5.0, 0.3, &["F.Cu"]);
    s.pad(n, 15.0, 5.0, 0.3, &["B.Cu"]);
    let r = run(&s.b, false);
    assert_eq!(r.connected, vec!["A"]);
    assert_eq!(r.vias.len(), 1);
    assert!(
        r.tracks.iter().any(|t| t.layer == "B.Cu"),
        "the long run is on B.Cu"
    );
    assert_eq!((r.vias[0].d, r.vias[0].drill), (0.6, 0.3));
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn a_locked_wall_on_both_layers_blocks_and_a_gap_lets_the_net_through() {
    for gap in [false, true] {
        let mut s = Synth::new(20.0, 20.0);
        let a = s.net("A");
        s.pad(a, 10.0, 4.0, 0.3, &["F.Cu"]);
        s.pad(a, 10.0, 16.0, 0.3, &["F.Cu"]);
        for (k, layer) in ["F.Cu", "B.Cu"].into_iter().enumerate() {
            // every wall piece is its own net, so the router has nothing to join in it
            if gap {
                let (w1, w2) = (s.net(&format!("W{k}a")), s.net(&format!("W{k}b")));
                s.track(w1, layer, &[[0.0, 10.0], [8.0, 10.0]], true);
                s.track(w2, layer, &[[12.0, 10.0], [20.0, 10.0]], true);
            } else {
                let w = s.net(&format!("W{k}"));
                s.track(w, layer, &[[0.0, 10.0], [20.0, 10.0]], true);
            }
        }
        let r = run(&s.b, true);
        if gap {
            assert_eq!(r.connected, vec!["A"]);
            assert!(all_connected(&apply(&s.b, &r)));
        } else {
            assert_eq!(r.failed, vec!["A"]);
            assert!(r.tracks.is_empty() && r.vias.is_empty() && r.removed.is_empty());
        }
    }
}

#[test]
fn a_via_crosses_a_wall_that_blocks_one_layer() {
    // the wall is on F.Cu only: the net has to hop to B.Cu with two vias
    let mut s = Synth::new(20.0, 20.0);
    let (a, w) = (s.net("A"), s.net("WALL"));
    s.pad(a, 10.0, 4.0, 0.3, &["F.Cu"]);
    s.pad(a, 10.0, 16.0, 0.3, &["F.Cu"]);
    s.track(w, "F.Cu", &[[0.0, 10.0], [20.0, 10.0]], true);
    let r = run(&s.b, false);
    assert_eq!(r.connected, vec!["A"]);
    assert_eq!(r.vias.len(), 2);
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn a_pad_boxed_in_by_locked_copper_fails_cleanly() {
    let mut s = Synth::new(20.0, 20.0);
    let a = s.net("A");
    s.pad(a, 10.0, 10.0, 0.3, &["F.Cu", "B.Cu"]);
    s.pad(a, 16.0, 10.0, 0.3, &["F.Cu", "B.Cu"]);
    for layer in ["F.Cu", "B.Cu"] {
        let w = s.net(&format!("BOX{layer}"));
        s.track(
            w,
            layer,
            &[
                [8.0, 8.0],
                [12.0, 8.0],
                [12.0, 12.0],
                [8.0, 12.0],
                [8.0, 8.0],
            ],
            true,
        );
    }
    for rip in [false, true] {
        let r = run(&s.b, rip);
        assert_eq!(r.failed, vec!["A"], "rip-up = {rip}");
        assert!(
            r.tracks.is_empty() && r.vias.is_empty() && r.removed.is_empty(),
            "{:?} {:?}",
            r.tracks,
            r.vias
        );
    }
}

/// Wall at y = 10 with a one-track gap at x = 10; B.Cu is closed everywhere, so nothing can change layer.
/// Net X (unlocked) dips into the gap from above, net Y has to get through the gap.
fn gap_board(y_top: f64) -> (Synth, Vec<String>) {
    let mut s = Synth::new(20.0, 20.0);
    let (x, y, w1, w2, plane) = (
        s.net("X"),
        s.net("Y"),
        s.net("WL"),
        s.net("WR"),
        s.net("PLANE"),
    );
    s.block_layer(plane, "B.Cu");
    s.track(w1, "F.Cu", &[[0.0, 10.0], [9.5, 10.0]], true);
    s.track(w2, "F.Cu", &[[10.5, 10.0], [20.0, 10.0]], true);
    s.pad(x, 6.0, 8.0, 0.3, &["F.Cu"]);
    s.pad(x, 14.0, 8.0, 0.3, &["F.Cu"]);
    let ids = s.track(x, "F.Cu", &[[6.0, 8.0], [10.0, 10.0], [14.0, 8.0]], false);
    s.pad(y, 10.0, y_top, 0.3, &["F.Cu"]);
    s.pad(y, 10.0, 16.0, 0.3, &["F.Cu"]);
    (s, ids)
}

#[test]
fn without_rip_up_the_plugged_gap_fails() {
    let (s, ids) = gap_board(5.0);
    let r = run(&s.b, false);
    assert_eq!(r.failed, vec!["Y"]);
    assert!(r.removed.is_empty() && r.tracks.is_empty());
    assert_eq!(ids.len(), 2);
}

#[test]
fn rip_up_succeeds_when_the_ripped_net_can_go_around() {
    let (s, ids) = gap_board(5.0);
    let r = run(&s.b, true);
    assert_eq!(r.failed, Vec::<String>::new(), "open nets");
    assert_eq!(r.connected_by_rip_up, vec!["Y"]);
    let mut removed = r.removed.clone();
    removed.sort();
    let mut want = ids;
    want.sort();
    assert_eq!(removed, want, "X's two tracks are ripped up");
    assert!(r.tracks.iter().any(|t| t.net == 1), "X is re-routed");
    assert_eq!(r.stats.rip_ups_ok, 1);
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn rip_up_that_cannot_reroute_the_victim_reverts_everything() {
    // Y's top pad sits in the board-edge band, so X cannot arch over it once Y is in the gap
    let (s, _) = gap_board(1.4);
    let r = run(&s.b, true);
    assert_eq!(r.failed, vec!["Y"]);
    assert!(r.removed.is_empty(), "removed {:?}", r.removed);
    assert!(
        r.tracks.is_empty() && r.vias.is_empty(),
        "left {} tracks",
        r.tracks.len()
    );
    assert_eq!(r.stats.rip_ups_ok, 0);
    assert!(r.stats.rip_ups_tried >= 1);
}

#[test]
fn locked_copper_is_never_ripped() {
    let (mut s, _) = gap_board(5.0);
    for t in &mut s.b.tracks {
        t.locked = true; // X's dip is now locked too
    }
    let r = run(&s.b, true);
    assert_eq!(r.failed, vec!["Y"]);
    assert_eq!(r.removed, Vec::<String>::new());
}

#[test]
fn plane_nets_are_skipped_and_the_nets_filter_works() {
    let mut s = Synth::new(20.0, 10.0);
    let (g, a, b) = (s.net("GND"), s.net("A"), s.net("B"));
    s.pad(g, 3.0, 3.0, 0.3, &["F.Cu"]);
    s.pad(g, 17.0, 3.0, 0.3, &["F.Cu"]);
    s.pad(a, 3.0, 5.0, 0.3, &["F.Cu"]);
    s.pad(a, 17.0, 5.0, 0.3, &["F.Cu"]);
    s.pad(b, 3.0, 7.0, 0.3, &["F.Cu"]);
    s.pad(b, 17.0, 7.0, 0.3, &["F.Cu"]);
    let r = run(&s.b, false);
    assert_eq!(r.stats.nets_todo, 2);
    assert!(r.tracks.iter().all(|t| t.net != g));
    let mut st = settings(false);
    st.nets = vec!["B".into()];
    let r = complete(&s.b, st).0;
    assert_eq!(r.connected, vec!["B"]);
    assert!(r.tracks.iter().all(|t| t.net == b));
}

#[test]
fn json_round_trip_through_the_cli_types() {
    let mut s = Synth::new(20.0, 10.0);
    let n = s.net("A");
    s.pad(n, 5.0, 5.0, 0.3, &["F.Cu"]);
    s.pad(n, 15.0, 5.0, 0.3, &["F.Cu"]);
    let text = serde_json::to_string(&s.b).unwrap();
    let b: BoardJson = serde_json::from_str(&text).unwrap();
    let r = run(&b, false);
    let back: ResultJson = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back.tracks, r.tracks);
}

#[test]
fn the_result_is_deterministic_across_thread_counts() {
    let (s, _) = gap_board(5.0);
    let a = serde_json::to_string(&run(&s.b, true).tracks).unwrap();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let b = pool.install(|| serde_json::to_string(&run(&s.b, true).tracks).unwrap());
    assert_eq!(a, b);
}

#[test]
fn touching_pads_tracks_and_vias_form_one_island() {
    let mut s = Synth::new(20.0, 10.0);
    let n = s.net("A");
    s.pad(n, 4.0, 5.0, 0.3, &["F.Cu"]);
    s.track(n, "F.Cu", &[[4.0, 5.0], [8.0, 5.0]], false); // starts inside the pad
    s.via(n, 8.0, 5.0, false); // on the track end
    s.track(n, "B.Cu", &[[8.0, 5.0], [12.0, 5.0]], false); // the via joins the layers
    s.pad(n, 12.0, 5.0, 0.3, &["B.Cu"]);
    assert_eq!(run(&s.b, true).stats.nets_todo, 0);
    // a gap of 0.5 mm between the track and the second pad splits the net
    let mut t = Synth::new(20.0, 10.0);
    let n = t.net("A");
    t.pad(n, 4.0, 5.0, 0.3, &["F.Cu"]);
    t.track(n, "F.Cu", &[[4.0, 5.0], [8.0, 5.0]], false);
    t.pad(n, 9.0, 5.0, 0.3, &["F.Cu"]);
    let r = run(&t.b, false);
    assert_eq!(r.stats.nets_todo, 1);
    assert_eq!(r.connected, vec!["A"]);
}

#[test]
fn a_rotated_pad_blocks_its_true_shape_not_its_bounding_box() {
    for oriented in [false, true] {
        let mut s = Synth::new(20.0, 20.0);
        let (p, a) = (s.net("P"), s.net("A"));
        // a thin pad on the anti-diagonal; the corners of its bounding box are far from the copper
        s.oriented_pad(p, 10.0, 10.0, 6.0, 0.4, 45.0, "rect", "F.Cu");
        if !oriented {
            s.b.pads.last_mut().unwrap().shape = None;
        }
        s.pad(a, 8.2, 8.2, 0.15, &["F.Cu"]);
        s.pad(a, 9.4, 8.2, 0.15, &["F.Cu"]);
        let r = run(&s.b, false);
        if oriented {
            assert_eq!(r.connected, vec!["A"]);
            assert!(all_connected(&apply(&s.b, &r)));
        } else {
            assert_eq!(r.failed, vec!["A"], "the box swallows both pads");
        }
    }
}

#[test]
fn a_lane_that_only_the_relaxed_rules_fit_is_closed_by_the_second_pass() {
    let mut s = Synth::new(20.0, 20.0);
    let (a, w1, w2, plane) = (s.net("A"), s.net("WL"), s.net("WR"), s.net("PLANE"));
    s.block_layer(plane, "B.Cu");
    // two parallel walls with a 0.6 mm lane between their edges (y = 9.7 .. 10.3); the net's pads sit inside it
    s.track(w1, "F.Cu", &[[4.0, 9.6], [16.0, 9.6]], true);
    s.track(w2, "F.Cu", &[[4.0, 10.4], [16.0, 10.4]], true);
    s.pad(a, 5.0, 10.0, 0.1, &["F.Cu"]);
    s.pad(a, 15.0, 10.0, 0.1, &["F.Cu"]);
    let first = complete(&s.b, settings(true)).0;
    assert_eq!(
        first.failed,
        vec!["A"],
        "the normal rules do not fit the lane"
    );
    let mut st = settings(true);
    st.second_pass = true;
    let r = complete(&s.b, st).0;
    assert_eq!(r.failed, Vec::<String>::new(), "open nets");
    assert_eq!(r.connected_relaxed, vec!["A"]);
    assert_ne!(r.tracks.len(), 0);
    assert!(
        r.tracks.iter().all(|t| (t.w - 0.15).abs() < 1e-9),
        "relaxed width on the new copper"
    );
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn rules_below_the_fab_minimum_are_refused() {
    let mut st = settings(false);
    st.relaxed_width = 0.12;
    assert!(st.validate().is_err());
    let mut st = settings(false);
    st.relaxed_clr = 0.126;
    assert!(st.validate().is_err());
    assert!(settings(false).validate().is_ok());
}

#[test]
fn rip_up_never_leaves_fewer_nets_connected() {
    // success: Y closes, X stays closed (re-routed)
    let (s, _) = gap_board(5.0);
    let r = run(&s.b, true);
    assert_eq!((r.stats.open_before, r.stats.open_after), (1, 0));
    // revert: the board is exactly as it was
    let (s, _) = gap_board(1.4);
    let r = run(&s.b, true);
    assert_eq!((r.stats.open_before, r.stats.open_after), (1, 1));
    assert!(r.stats.open_after <= r.stats.open_before);
    // and on a board with several routable nets none of the connected ones opens
    let mut s = Synth::new(20.0, 20.0);
    for (k, y) in [3.0, 5.0, 7.0].into_iter().enumerate() {
        let n = s.net(&format!("N{k}"));
        s.pad(n, 3.0, y, 0.3, &["F.Cu"]);
        s.pad(n, 17.0, y, 0.3, &["F.Cu"]);
        s.track(n, "F.Cu", &[[3.0, y], [17.0, y]], false);
    }
    let z = s.net("Z");
    s.pad(z, 10.0, 1.4, 0.3, &["F.Cu"]);
    s.pad(z, 10.0, 12.0, 0.3, &["F.Cu"]);
    let r = run(&s.b, true);
    assert!(r.stats.open_after <= r.stats.open_before, "{:?}", r.stats);
}

#[test]
fn explain_says_whether_a_pad_is_walled_in_and_what_blocks_it() {
    let mut s = Synth::new(20.0, 20.0);
    let a = s.net("A");
    s.pad(a, 10.0, 10.0, 0.3, &["F.Cu", "B.Cu"]);
    s.pad(a, 16.0, 10.0, 0.3, &["F.Cu", "B.Cu"]);
    for layer in ["F.Cu", "B.Cu"] {
        let w = s.net(&format!("BOX{layer}"));
        s.track(
            w,
            layer,
            &[
                [8.0, 8.0],
                [12.0, 8.0],
                [12.0, 12.0],
                [8.0, 12.0],
                [8.0, 8.0],
            ],
            true,
        );
    }
    let mut st = settings(true);
    st.explain = vec!["A".into()];
    let r = complete(&s.b, st).0;
    let text = r.explain.join("\n");
    assert!(text.contains("explain A"), "{text}");
    assert!(text.contains("WALLED IN"), "{text}");
    assert!(
        text.contains("straight line between the island centres: 6.00 mm"),
        "{text}"
    );
    assert!(text.contains("fixed copper/clearance of net BOX"), "{text}");
    assert!(text.contains("no path"), "{text}");

    // plugged gap: the blocker is the removable copper of X
    let (s, _) = gap_board(1.4);
    let mut st = settings(false);
    st.explain = vec!["Y".into()];
    let r = complete(&s.b, st).0;
    let text = r.explain.join("\n");
    assert!(
        text.contains("REMOVABLE (unlocked) copper/clearance of net X"),
        "{text}"
    );
    assert!(text.contains("reaches the other island: NO"), "{text}");
}

/// Regression: the cells of an island were "every cell of the net's copper inside the bounding box of each shape". A
/// long diagonal track has a huge bounding box that swallowed the pad of another island of the same net; both islands
/// then had a cell in common, the path between them had length 1 and the net was given up (while `--explain` said a
/// path exists).
#[test]
fn islands_do_not_share_cells_through_a_long_diagonal_tracks_bounding_box() {
    let mut s = Synth::new(20.0, 20.0);
    let n = s.net("A");
    s.pad(n, 2.0, 2.0, 0.3, &["F.Cu"]);
    s.track(n, "F.Cu", &[[2.0, 2.0], [18.0, 18.0]], false); // island 1: pad + diagonal track
    s.pad(n, 10.0, 4.0, 0.3, &["F.Cu"]); // island 2 lies inside the bounding box of the track, 4 mm from it
    let r = run(&s.b, false);
    assert_eq!(r.connected, vec!["A"], "failed: {:?}", r.failed);
    assert!(all_connected(&apply(&s.b, &r)));
    // and the explanation agrees with the router
    let mut st = settings(false);
    st.explain = vec!["A".into()];
    let r = complete(&s.b, st).0;
    assert!(r.failed.is_empty() && r.explain.is_empty());
}

/// A net with many islands once it is ripped up completely must not be ripped up completely: only the items under
/// the crossing are taken, so the re-join needs one or two joins instead of more than the join limit.
#[test]
fn rip_up_takes_only_the_crossed_items_of_a_big_net() {
    let mut s = Synth::new(18.6, 20.0);
    let (x, y, plane) = (s.net("X"), s.net("Y"), s.net("PLANE"));
    s.block_layer(plane, "B.Cu");
    // X: 15 pads on a line, joined by 14 short tracks, from edge band to edge band
    let xs: Vec<f64> = (0..15).map(|k| 1.0 + 1.2 * f64::from(k)).collect();
    for &px in &xs {
        s.pad(x, px, 10.0, 0.1, &["F.Cu"]);
    }
    let pts: Vec<[f64; 2]> = xs.iter().map(|&px| [px, 10.0]).collect();
    let ids = s.track(x, "F.Cu", &pts, false);
    s.pad(y, 10.0, 7.0, 0.3, &["F.Cu"]);
    s.pad(y, 10.0, 13.0, 0.3, &["F.Cu"]);
    let r = run(&s.b, true);
    assert!(
        r.failed.is_empty(),
        "failed: {:?}\n{}",
        r.failed,
        r.stats.rip_ups_tried
    );
    assert_eq!(r.connected_by_rip_up, vec!["Y"]);
    assert!(
        !r.removed.is_empty() && r.removed.len() < ids.len(),
        "removed {} of {}",
        r.removed.len(),
        ids.len()
    );
    assert!(all_connected(&apply(&s.b, &r)));
}

/// True when the disc of a via overlaps a square pad of side `side` centred at `(px, py)`.
fn via_hits_pad(v: [f64; 2], d: f64, px: f64, py: f64, side: f64) -> bool {
    let dx = ((v[0] - px).abs() - side / 2.0).max(0.0);
    let dy = ((v[1] - py).abs() - side / 2.0).max(0.0);
    dx.hypot(dy) < d / 2.0
}

#[test]
fn no_via_lands_in_an_smd_pad_unless_allowed() {
    // an F.Cu pad and a B.Cu pad of one net at the same spot: the cheapest via is right in the pads
    let mut s = Synth::new(20.0, 10.0);
    let n = s.net("A");
    s.pad(n, 10.0, 5.0, 1.0, &["F.Cu"]);
    s.pad(n, 10.0, 5.0, 1.0, &["B.Cu"]);
    let r = run(&s.b, false);
    assert!(r.failed.is_empty(), "{:?}", r.failed);
    assert!(
        r.vias
            .iter()
            .all(|v| !via_hits_pad(v.pos, v.d, 10.0, 5.0, 2.0)),
        "{:?}",
        r.vias
    );
    // both pads are still one island once the result is applied
    assert!(all_connected(&apply(&s.b, &r)));
    let mut st = settings(false);
    st.allow_pad_vias = true;
    let (r2, _) = complete(&s.b, st);
    assert!(r2.failed.is_empty(), "{:?}", r2.failed);
    assert!(
        r2.vias
            .iter()
            .any(|v| via_hits_pad(v.pos, v.d, 10.0, 5.0, 2.0)),
        "the test needs the rule to matter: {:?}",
        r2.vias
    );
}

/// A 2-pad part on F.Cu at (10, 10): pads of nets P and Q 4 mm apart, keep-out margin 0.2 mm; a plane on B.Cu so that no
/// via can take a net underneath it.  Returns the board, net A and the part's nets.
fn part_board(with_keepout: bool) -> (Synth, i32, i32, i32) {
    let mut s = Synth::new(20.0, 20.0);
    let (a, p, q, plane) = (s.net("A"), s.net("P"), s.net("Q"), s.net("PLANE"));
    s.block_layer(plane, "B.Cu");
    s.pad(p, 8.0, 10.0, 0.3, &["F.Cu"]);
    s.pad(q, 12.0, 10.0, 0.3, &["F.Cu"]);
    s.pad(a, 10.0, 4.0, 0.3, &["F.Cu"]);
    s.pad(a, 10.0, 16.0, 0.3, &["F.Cu"]);
    if with_keepout {
        s.b.keepout_margin = 0.2;
        s.b.keepouts.push(steno_router::model::KeepoutJson {
            reference: "C1".into(),
            layer: "F.Cu".into(),
            nets: vec![p, q],
            hull: vec![[7.7, 9.7], [12.3, 9.7], [12.3, 10.3], [7.7, 10.3]],
        });
    }
    (s, a, p, q)
}

/// Smallest distance from a track's copper edge to the hull rectangle x 7.7..12.3, y 9.7..10.3.
fn gap_to_hull(t: &steno_router::model::OutTrack) -> f64 {
    let n = 400;
    (0..=n)
        .map(|i| {
            let u = f64::from(i) / f64::from(n);
            let (x, y) = (
                t.a[0] + (t.b[0] - t.a[0]) * u,
                t.a[1] + (t.b[1] - t.a[1]) * u,
            );
            let dx = (7.7 - x).max(x - 12.3).max(0.0);
            let dy = (9.7 - y).max(y - 10.3).max(0.0);
            dx.hypot(dy) - t.w / 2.0
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn without_keepouts_a_net_threads_the_gap_between_the_pads() {
    let (s, _, _, _) = part_board(false);
    let r = run(&s.b, false);
    assert_eq!(r.failed, Vec::<String>::new());
    assert!(
        r.tracks.iter().any(|t| gap_to_hull(t) < 0.0),
        "the straight track runs between the pads: {:?}",
        r.tracks
    );
}

#[test]
fn a_keepout_makes_the_net_go_round_the_part() {
    let (s, a, _, _) = part_board(true);
    let r = run(&s.b, false);
    assert_eq!(r.failed, Vec::<String>::new(), "open nets");
    assert!(r.tracks.iter().all(|t| t.net == a));
    for t in &r.tracks {
        assert!(
            gap_to_hull(t) >= 0.2 - 1e-9,
            "copper edge {:.3} mm from the part's hull: {t:?}",
            gap_to_hull(t)
        );
    }
    assert!(all_connected(&apply(&s.b, &r)));
    // the same board with the keep-outs switched off threads the gap again
    let mut st = settings(false);
    st.keepouts = false;
    assert!(
        complete(&s.b, st)
            .0
            .tracks
            .iter()
            .any(|t| gap_to_hull(t) < 0.0)
    );
}

#[test]
fn the_margin_comes_from_the_board_and_can_be_overridden() {
    let (s, _, _, _) = part_board(true);
    let mut st = settings(false);
    st.keepout_margin = Some(0.0);
    assert!(
        complete(&s.b, st)
            .0
            .tracks
            .iter()
            .any(|t| gap_to_hull(t) < 0.0),
        "margin 0 switches them off"
    );
    let mut wide = s.b;
    wide.keepout_margin = 1.0;
    let r = run(&wide, false);
    assert_eq!(r.failed, Vec::<String>::new());
    assert!(
        r.tracks.iter().all(|t| gap_to_hull(t) >= 1.0 - 1e-9),
        "a 1 mm margin from the board is honoured: {:?}",
        r.tracks
    );
}

#[test]
fn the_parts_own_nets_still_reach_their_pads() {
    let (mut s, _, p, _) = part_board(true);
    // a second pad of P below the part: P has to leave its pad inside the keep-out
    s.pad(p, 5.0, 14.0, 0.3, &["F.Cu"]);
    let r = run(&s.b, false);
    assert_eq!(r.failed, Vec::<String>::new(), "open nets");
    assert!(r.connected.contains(&"P".to_string()));
    assert!(all_connected(&apply(&s.b, &r)));
}

#[test]
fn a_keepout_that_walls_the_board_fails_cleanly_and_explain_names_the_part() {
    let (mut s, _, _, _) = part_board(true);
    // a hull as wide as the board: nothing can pass
    s.b.keepouts[0].hull = vec![[0.0, 9.7], [20.0, 9.7], [20.0, 10.3], [0.0, 10.3]];
    let mut st = settings(false);
    st.explain = vec!["A".into()];
    let (r, _) = complete(&s.b, st);
    assert_eq!(r.failed, vec!["A"]);
    assert_eq!(r.tracks.len(), 0);
    let text = r.explain.join("\n");
    assert!(
        text.contains("part keep-out of C1"),
        "explain names the part: {text}"
    );
}

#[test]
fn a_keepout_on_the_other_layer_does_not_block_this_one() {
    let (mut s, _, _, _) = part_board(true);
    s.b.keepouts[0].layer = "B.Cu".into();
    let r = run(&s.b, false);
    assert_eq!(r.failed, Vec::<String>::new());
    assert!(
        r.tracks.iter().any(|t| gap_to_hull(t) < 0.0),
        "F.Cu is free to cross a B.Cu keep-out"
    );
}
