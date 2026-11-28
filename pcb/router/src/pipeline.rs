//! The passes: normal rules, then (optionally) the relaxed rules, then rip-up with each of them.
//!
//! Without the second pass this is one run of the router: every net is joined, and a net that stays open is ripped
//! up for at once.  With it, the passes run on the board as the previous pass left it, only on the nets that are
//! still open, so everything that closed with the normal rules stays as it is:
//!
//! 1. join with the normal rules,
//! 2. join the open nets with the relaxed rules (narrower tracks, smaller clearance),
//! 3. rip-up with the normal rules (only with `rip_up`),
//! 4. rip-up with the relaxed rules.

use crate::model::{BoardJson, OutTrack, OutVia, ResultJson, TrackJson, ViaJson};
use crate::router::{Router, Settings};

struct Acc {
    tracks: Vec<(String, OutTrack)>,
    vias: Vec<(String, OutVia)>,
    removed: Vec<String>,
}

/// Applies a pass result to `cur` (new copper is unlocked and gets the ids `~n<stage>_<k>`).
fn apply(cur: &mut BoardJson, acc: &mut Acc, r: &ResultJson, stage: usize) {
    for id in &r.removed {
        cur.tracks.retain(|t| &t.uuid != id);
        cur.vias.retain(|v| &v.uuid != id);
        let n = acc.tracks.len() + acc.vias.len();
        acc.tracks.retain(|(i, _)| i != id);
        acc.vias.retain(|(i, _)| i != id);
        if acc.tracks.len() + acc.vias.len() == n {
            acc.removed.push(id.clone());
        }
    }
    for (k, t) in r.tracks.iter().enumerate() {
        let id = format!("~n{stage}_{k}");
        cur.tracks.push(TrackJson {
            uuid: id.clone(),
            net: t.net,
            layer: t.layer.clone(),
            w: t.w,
            a: t.a,
            b: t.b,
            locked: false,
        });
        acc.tracks.push((id, t.clone()));
    }
    for (k, v) in r.vias.iter().enumerate() {
        let id = format!("~v{stage}_{k}");
        cur.vias.push(ViaJson {
            uuid: id.clone(),
            net: v.net,
            pos: v.pos,
            d: v.d,
            drill: v.drill,
            locked: false,
        });
        acc.vias.push((id, v.clone()));
    }
}

/// Runs the router on a board and returns the result and the log.
#[allow(clippy::needless_pass_by_value)]
pub fn complete(board: &BoardJson, s: Settings) -> (ResultJson, Vec<String>) {
    if let Err(e) = s.validate() {
        panic!("{e}");
    }
    let mut stages: Vec<(Settings, &str)> = Vec::new();
    if s.second_pass {
        let mut relaxed = s.clone();
        relaxed.width = s.relaxed_width;
        relaxed.clearance = s.relaxed_clr;
        let mut first = s.clone();
        first.rip_up = false;
        relaxed.rip_up = false;
        stages.push((first, "normal rules"));
        stages.push((relaxed.clone(), "relaxed rules"));
        if s.rip_up {
            let mut n = s.clone();
            n.rip_up = true;
            relaxed.rip_up = true;
            stages.push((n, "normal rules, rip-up"));
            stages.push((relaxed, "relaxed rules, rip-up"));
        }
    } else {
        stages.push((s.clone(), "normal rules"));
    }

    let mut cur = board.clone();
    let mut acc = Acc {
        tracks: vec![],
        vias: vec![],
        removed: vec![],
    };
    let mut log: Vec<String> = Vec::new();
    let mut out = ResultJson {
        version: 1,
        ..Default::default()
    };
    let mut nets: Vec<String> = s.nets.clone();
    let n_stages = stages.len();
    for (k, (mut st, label)) in stages.into_iter().enumerate() {
        st.nets.clone_from(&nets);
        st.explain = Vec::new();
        let header = format!(
            "== pass {} ({label}): width {} clearance {}",
            k + 1,
            st.width,
            st.clearance
        );
        if st.verbose {
            eprintln!("{header}");
        }
        log.push(header);
        let mut router = Router::new(&cur, st.clone());
        let r = router.run();
        log.extend(router.take_log());
        if k == 0 {
            out.stats.nets_todo = r.stats.nets_todo;
            out.stats.open_before = r.stats.open_before;
        }
        out.stats.routes += r.stats.routes;
        out.stats.expansions += r.stats.expansions;
        out.stats.rip_ups_tried += r.stats.rip_ups_tried;
        out.stats.rip_ups_ok += r.stats.rip_ups_ok;
        out.stats.seconds += r.stats.seconds;
        out.stats.open_after = r.stats.open_after;
        let relaxed_pass = s.second_pass && (k == 1 || k == 3);
        if relaxed_pass {
            out.connected_relaxed.extend(r.connected.iter().cloned());
            out.connected_relaxed
                .extend(r.connected_by_rip_up.iter().cloned());
        } else {
            out.connected.extend(r.connected.iter().cloned());
        }
        if !relaxed_pass {
            out.connected_by_rip_up
                .extend(r.connected_by_rip_up.iter().cloned());
        }
        out.failed.clone_from(&r.failed);
        apply(&mut cur, &mut acc, &r, k);
        nets.clone_from(&r.failed);
        if nets.is_empty() {
            break;
        }
        if k + 1 == n_stages {
            // the state the last pass left: why do these nets stay open?
            for name in &s.explain {
                if nets.contains(name) {
                    out.explain.push(format!(
                        "pass {} ({label}): width {} clearance {}",
                        k + 1,
                        st.width,
                        st.clearance
                    ));
                    out.explain.extend(router.explain(name));
                }
            }
        }
    }
    out.tracks = acc.tracks.into_iter().map(|(_, t)| t).collect();
    out.vias = acc.vias.into_iter().map(|(_, v)| v).collect();
    out.removed = acc.removed;
    (out, log)
}
