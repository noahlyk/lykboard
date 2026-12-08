//! Packing a steno folder as keymux loads it, for the brain's dictionary partition.
//!
//! keymux's rules (`steno/source.rs`, `steno/dict.rs`): the roots are files and folders, highest priority first; a
//! folder gives every `.json` and `.rtf` in it, however deep. Inside a folder names that start with a number come
//! first (lowest first: `00-user.json` before `01-lyk-commands.json`), then plain files, then plain folders, each
//! alphabetically ignoring case; hidden names and names starting with `disabled` are skipped. An outline means what
//! the first file that has it says, `{:deleted}` included. `american_english_words.txt` (the orthography's word
//! list) and `.keymux-notation.json` (the theory's notation, and how its dictionaries' keys are spelled) are found
//! the same way. Plugins (`.rs`) cannot run on the board: lyk's solver is the lexicon partition and its two mods
//! (`06-lyk-sticky-plus`, `07-lyk-outline-join`) are built in.

pub mod rtf;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use steno_engine::dict::Builder;
use steno_engine::layout::Layout;
use steno_engine::notation::{FILE_NAME as NOTATION_FILE, Notation};

/// The orthography's word list, by keymux's name for it.
pub const WORDLIST_FILE: &str = "american_english_words.txt";

/// Plugins whose behaviour the board has built in.
const BUILT_IN_PLUGINS: [&str; 3] = [
    "05-lyk-solver.rs",
    "06-lyk-sticky-plus.rs",
    "07-lyk-outline-join.rs",
];

/// The board's own strokes, packed below every file (so any entry of yours wins).
///
/// The number bar, every left-hand key, the star and one right-hand key choose how characters US QWERTY lacks are
/// typed on this PC.
pub const BOARD_COMMANDS: [(&str, &str); 5] = [
    ("#STKPWHR*F", "{:board:unicode:linux}"),
    ("#STKPWHR*R", "{:board:unicode:windows}"),
    ("#STKPWHR*P", "{:board:unicode:mac}"),
    ("#STKPWHR*B", "{:board:unicode:ascii}"),
    ("#STKPWHR*G", "{:board:unicode:auto}"),
];

/// What to pack.
pub struct Options {
    pub layout: Layout,
    /// keymux's `spaces_after`, `start_attached`, `start_capitalized`, when not its defaults
    pub session: Option<(bool, bool, bool)>,
    /// Add [`BOARD_COMMANDS`]
    pub board_commands: bool,
    pub version: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            layout: Layout::lyk(),
            session: None,
            board_commands: true,
            version: 0,
        }
    }
}

/// What was packed.
#[derive(Debug, Default)]
pub struct Packed {
    pub image: Vec<u8>,
    /// Dictionary files in priority order
    pub files: Vec<PathBuf>,
    pub entries_read: usize,
    pub keys_not_parsed: usize,
    pub words: Option<PathBuf>,
    pub notation: Option<PathBuf>,
    /// Plugins the board has no counterpart of
    pub plugins_left_out: Vec<String>,
    /// Entries too long to pack
    pub skipped: usize,
}

type OrderKey = (u8, u64, String, String);

fn order_key(name: &OsStr, is_folder: bool) -> OrderKey {
    let name = name.to_string_lossy().into_owned();
    let digits = name.chars().take_while(char::is_ascii_digit).count();
    // Digits are a number only if they stand alone: `00-user` is numbered, `3dprinting.json` is a name
    let alone = name[digits..]
        .chars()
        .next()
        .is_none_or(|next| !next.is_alphanumeric());
    if digits > 0 && alone {
        let number = name[..digits].parse().unwrap_or(u64::MAX);
        return (0, number, name[digits..].to_lowercase(), name);
    }
    (if is_folder { 2 } else { 1 }, 0, name.to_lowercase(), name)
}

fn is_disabled(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        name.get(..8)
            .is_some_and(|start| start.eq_ignore_ascii_case("disabled"))
    })
}

/// The entries of `dir` that count, in priority order: `(path, is a folder)`.
fn listed(dir: &Path) -> Vec<(PathBuf, bool)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<(OrderKey, PathBuf, bool)> = read
        .flatten()
        .filter_map(|entry| {
            let (path, name) = (entry.path(), entry.file_name());
            let hidden = name.to_str().is_some_and(|name| name.starts_with('.'));
            let meta = std::fs::metadata(&path).ok()?;
            (!hidden && !is_disabled(&name))
                .then(|| (order_key(&name, meta.is_dir()), path, meta.is_dir()))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.into_iter().map(|(_, p, d)| (p, d)).collect()
}

fn walk(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    for (path, is_folder) in listed(dir) {
        if !is_folder {
            files.push(path);
        } else if depth < 32 {
            walk(&path, depth + 1, files);
        }
    }
}

/// Every file `roots` stand for, in priority order.
#[must_use]
pub fn expand(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in roots {
        if root.is_dir() {
            walk(root, 0, &mut files);
        } else {
            files.push(root.clone());
        }
    }
    let mut seen = std::collections::HashSet::new();
    files.retain(|file| seen.insert(file.clone()));
    files
}

/// The first `name` in the roots' folders, a folder's own file before its subfolders'.
fn find_in_folders(roots: &[PathBuf], name: &str) -> Option<PathBuf> {
    fn find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
        let own = dir.join(name);
        if own.is_file() {
            return Some(own);
        }
        if depth >= 32 {
            return None;
        }
        listed(dir)
            .into_iter()
            .filter(|(_, is_folder)| *is_folder)
            .find_map(|(folder, _)| find(&folder, name, depth + 1))
    }
    roots
        .iter()
        .filter(|root| root.is_dir())
        .find_map(|root| find(root, name, 0))
}

fn extension_is(path: &Path, wanted: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(wanted))
}

/// UTF-8, or failing that Latin-1, as Plover reads a dictionary.
fn decode(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect())
}

/// The notation a dictionary file's keys are spelled in: its folder's notation file, when that says so.
fn keys_notation(file: &Path, layout: &Layout) -> Option<Notation> {
    let text = std::fs::read_to_string(file.parent()?.join(NOTATION_FILE)).ok()?;
    let notation = Notation::from_json(layout.clone(), &text).ok()?;
    notation.spells_keys().then_some(notation)
}

/// Pack `roots`.
///
/// # Errors
/// A file that cannot be read or is not a dictionary.
#[allow(clippy::too_many_lines)]
pub fn pack(roots: &[PathBuf], options: &Options) -> Result<Packed, String> {
    let layout = &options.layout;
    let mut out = Packed::default();
    let mut builder = Builder::new();
    let fail = |path: &Path, why: &dyn std::fmt::Display| format!("{}: {why}", path.display());
    let mut texts: Vec<(PathBuf, String)> = Vec::new();
    for file in expand(roots) {
        let name = file
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if name == WORDLIST_FILE {
            if out.words.is_none() {
                out.words = Some(file);
            }
            continue;
        }
        if extension_is(&file, "rs") {
            if !BUILT_IN_PLUGINS.contains(&name.as_str()) {
                out.plugins_left_out.push(name);
            }
            continue;
        }
        let rtf = extension_is(&file, "rtf");
        if !rtf && !extension_is(&file, "json") {
            continue;
        }
        let bytes = std::fs::read(&file).map_err(|e| fail(&file, &e))?;
        let (table, bad) = if rtf {
            let mut table = Vec::new();
            let mut bad = 0;
            for (outline, text) in rtf::parse_rtf(&bytes).map_err(|e| fail(&file, &e))? {
                match layout.parse_strokes(&outline) {
                    Some(strokes) => table.push((strokes, text)),
                    None => bad += 1,
                }
            }
            (table, bad)
        } else {
            let text = decode(bytes);
            let object: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(text.trim_start_matches('\u{feff}'))
                    .map_err(|e| fail(&file, &e))?;
            let keys = keys_notation(&file, layout);
            let mut table = Vec::with_capacity(object.len());
            let mut bad = 0;
            for (key, value) in object {
                let strokes = keys.as_ref().map_or_else(
                    || layout.parse_strokes(&key),
                    |notation| notation.parse_strokes(&key),
                );
                match (strokes, value) {
                    (Some(strokes), serde_json::Value::String(text)) => table.push((strokes, text)),
                    _ => bad += 1,
                }
            }
            texts.push((file.clone(), text));
            (table, bad)
        };
        // Most keys unreadable: the wrong layout, or a notation file that is not beside them
        if bad * 10 > table.len() + bad {
            return Err(fail(
                &file,
                &format!(
                    "{bad} of {} keys are not strokes of this layout (a theory's notation needs its \
                     {NOTATION_FILE} in the same folder)",
                    table.len() + bad
                ),
            ));
        }
        out.entries_read += table.len();
        out.keys_not_parsed += bad;
        out.files.push(file);
        builder.add_table(table);
    }
    if options.board_commands {
        builder.add_table(BOARD_COMMANDS.iter().filter_map(|(outline, entry)| {
            Some((layout.parse_strokes(outline)?, (*entry).to_string()))
        }));
    }
    if let Some(words) = out
        .words
        .clone()
        .or_else(|| find_in_folders(roots, WORDLIST_FILE))
    {
        let text = std::fs::read_to_string(&words).map_err(|e| fail(&words, &e))?;
        builder.set_words(steno_engine::orthography::parse_wordlist(&text));
        out.words = Some(words);
    }
    if let Some(path) = find_in_folders(roots, NOTATION_FILE) {
        let file = std::fs::read_to_string(&path).map_err(|e| fail(&path, &e))?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        builder
            .set_notation(
                layout,
                &file,
                texts
                    .iter()
                    .filter(|(p, _)| p.starts_with(&dir))
                    .map(|(_, t)| t.as_str()),
            )
            .map_err(|e| fail(&path, &e))?;
        out.notation = Some(path);
    }
    if let Some((spaces_after, start_attached, start_capitalized)) = options.session {
        builder.set_options(spaces_after, start_attached, start_capitalized);
    }
    out.skipped = builder.skipped;
    out.image = builder.finish(options.version);
    Ok(out)
}
