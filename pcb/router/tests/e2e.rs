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
    assert!(r.failed.is_empty(), "failed: {:?}", r.failed);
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
