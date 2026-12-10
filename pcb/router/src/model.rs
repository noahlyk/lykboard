//! Interchange types: the board JSON and the result JSON.
//!
//! The board JSON is written by `export_board.py`, the result JSON is read by `import_tracks.py`.
//! All lengths are millimetres, all positions board coordinates (y grows downwards, as in the board file).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NetJson {
    pub code: i32,
    pub name: String,
}

/// True shape of a pad: a rectangle `size` (unrotated, mm) with corner radius `r` (0 rect, half the short side for an
/// oval or circle), rotated by `angle` degrees (board convention) around the pad position.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PadShapeJson {
    pub kind: String,
    pub size: [f64; 2],
    #[serde(default)]
    pub angle: f64,
    #[serde(default)]
    pub r: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PadJson {
    pub net: i32,
    #[serde(default, rename = "ref")]
    pub reference: String,
    /// Copper layers the pad is on (`"F.Cu"`, `"B.Cu"`; other layers are ignored).
    pub layers: Vec<String>,
    /// Bounding box `[xmin, ymin, xmax, ymax]` over all layers: this is what the raster blocks.
    pub bbox: [f64; 4],
    pub pos: [f64; 2],
    /// Exact outline per layer, used for connectivity only; missing -> the bounding box.
    #[serde(default)]
    pub polys: std::collections::BTreeMap<String, Vec<[f64; 2]>>,
    /// Drill size `[dx, dy]` when the pad has a hole.
    #[serde(default)]
    pub drill: Option<[f64; 2]>,
    /// Oriented shape; missing -> the bounding box is the shape.
    #[serde(default)]
    pub shape: Option<PadShapeJson>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TrackJson {
    #[serde(default)]
    pub uuid: String,
    pub net: i32,
    pub layer: String,
    pub w: f64,
    pub a: [f64; 2],
    pub b: [f64; 2],
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ViaJson {
    #[serde(default)]
    pub uuid: String,
    pub net: i32,
    pub pos: [f64; 2],
    pub d: f64,
    #[serde(default)]
    pub drill: f64,
    #[serde(default)]
    pub locked: bool,
}

/// Keep-out of a part (see `pcb/tools/check_trespass.py`).
///
/// It is the convex hull of the part's pad copper on `layer`; foreign
/// nets stay `keepout_margin` (+ half a track) away from it.  `nets` are the net codes of the part's own pads.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct KeepoutJson {
    #[serde(default, rename = "ref")]
    pub reference: String,
    pub layer: String,
    #[serde(default)]
    pub nets: Vec<i32>,
    pub hull: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BoardJson {
    #[serde(default)]
    pub version: u32,
    /// Bounding box of the board edges `[xmin, ymin, xmax, ymax]`.
    pub bbox: [f64; 4],
    /// First outline polygon of the board.
    pub outline: Vec<[f64; 2]>,
    pub nets: Vec<NetJson>,
    pub pads: Vec<PadJson>,
    pub tracks: Vec<TrackJson>,
    pub vias: Vec<ViaJson>,
    /// Margin of the part keep-outs, mm (`house.part_keepout_margin` of `pcb/fab_spec.json`, written by the exporter).
    #[serde(default)]
    pub keepout_margin: f64,
    #[serde(default)]
    pub keepouts: Vec<KeepoutJson>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutTrack {
    pub net: i32,
    pub layer: String,
    pub w: f64,
    pub a: [f64; 2],
    pub b: [f64; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutVia {
    pub net: i32,
    pub pos: [f64; 2],
    pub d: f64,
    pub drill: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stats {
    pub nets_todo: usize,
    pub routes: usize,
    pub expansions: u64,
    pub rip_ups_tried: usize,
    pub rip_ups_ok: usize,
    /// Nets (all routable nets of the board) with more than one island before / after.
    pub open_before: usize,
    pub open_after: usize,
    pub seconds: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResultJson {
    pub version: u32,
    /// New tracks (only the ones that survived).
    pub tracks: Vec<OutTrack>,
    pub vias: Vec<OutVia>,
    /// Uuids of tracks / vias of the input board that were ripped up and not restored.
    pub removed: Vec<String>,
    pub connected: Vec<String>,
    pub connected_by_rip_up: Vec<String>,
    /// Nets closed by the relaxed second pass (width / clearance below the normal rules).
    #[serde(default)]
    pub connected_relaxed: Vec<String>,
    pub failed: Vec<String>,
    /// Text of `--explain` for the nets that stayed open.
    #[serde(default)]
    pub explain: Vec<String>,
    pub stats: Stats,
}
