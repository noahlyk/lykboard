//! keymux's own engine-control metas, reduced to what the translator and the formatter need: each makes an engine
//! command string (the host runs it; on the board it goes to keymux) and the checks that make a stroke transparent.
//! Ported from `keymux/src/steno/{engine,overlay,outline,run}_control.rs`.

use crate::action::Action;
use crate::formatter::{Context, atom_regex, get_meta, unescape_atom};
use crate::meta::parse_meta;
use alloc::format;

pub mod engine_control {
    use super::{Action, Context};

    pub const COMMAND: &str = "engine_control";
    pub const NAME: &str = "engine";

    pub fn is_in(text: &str) -> bool {
        text.to_ascii_lowercase().contains("{:engine:")
    }

    pub fn is_transparent(text: &str) -> bool {
        text.to_ascii_lowercase().contains("{:engine:unload")
    }

    pub fn meta_action(ctx: &Context, param: &str) -> Action {
        let verb = param.trim().to_ascii_lowercase();
        let command = match verb.as_str() {
            "unload" => alloc::format!("{COMMAND}:{NAME}:unload"),
            "suspend" | "toggle" => verb,
            _ => return ctx.new_action(),
        };
        let mut action = ctx.copy_last_action();
        action.command = Some(command);
        action
    }
}

pub mod overlay_control {
    use super::{Action, Context, format};

    pub const COMMAND: &str = "overlay_control";
    pub const NAMES: [&str; 4] = ["overlay", "tape", "keyboard", "lookup"];

    pub fn is_in(text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        lower.contains("{:lookup}")
            || lower.contains("{:add_translation}")
            || NAMES
                .iter()
                .any(|name| lower.contains(&format!("{{:{name}:")))
    }

    fn known(name: &str, param: &str) -> bool {
        let param = param.trim().to_ascii_lowercase();
        let view = matches!(param.as_str(), "show" | "hide" | "toggle");
        match name.trim().to_ascii_lowercase().as_str() {
            "overlay" | "keyboard" => view,
            // `peek` shows the tape while the stroke is held: keymux acts on it at press time, so it does nothing here
            "tape" => view || param == "clear" || param == "peek",
            "lookup" => matches!(param.as_str(), "open" | "close" | "toggle"),
            _ => false,
        }
    }

    pub fn meta_action(ctx: &Context, name: &str, param: &str) -> Action {
        if !known(name, param) {
            return ctx.new_action();
        }
        let mut action = ctx.copy_last_action();
        action.command = Some(format!("{COMMAND}:{}:{}", name.trim(), param.trim()));
        action
    }
}

pub mod outline_control {
    use super::{Action, Context, format};

    pub const COMMAND: &str = "outline_control";
    pub const NAME: &str = "outline";

    pub fn is_in(text: &str) -> bool {
        text.to_ascii_lowercase().contains("{:outline:")
    }

    /// The verb, `:keys` and `:each` of `{:outline:param}`, normalised; `None` for anything else.
    fn parse_each(param: &str) -> Option<(&'static str, bool, bool)> {
        let lower = param.trim().to_ascii_lowercase();
        let mut parts = lower.split(':').map(str::trim);
        let verb = parts.next()?;
        let (mut keys, mut each) = (false, false);
        for flag in parts {
            match flag {
                "keys" if !keys => keys = true,
                "each" if !each => each = true,
                _ => return None,
            }
        }
        let verb = match verb {
            "last" => "last",
            "next" => "next",
            "explain" => "explain",
            "raw" => "raw",
            _ => return None,
        };
        if each && !matches!(verb, "next" | "explain") {
            return None;
        }
        Some((verb, keys, each))
    }

    pub fn meta_action(ctx: &Context, param: &str) -> Action {
        let Some((verb, keys, each)) = parse_each(param) else {
            return ctx.new_action();
        };
        let mut action = ctx.copy_last_action();
        action.command = Some(format!(
            "{COMMAND}:{NAME}:{verb}{}{}",
            if keys { ":keys" } else { "" },
            if each { ":each" } else { "" }
        ));
        action
    }
}

/// The board's own commands (not keymux's): `{:board:unicode:auto|linux|windows|mac|ascii}` picks how the keyboard types
/// characters US QWERTY lacks on a PC without keymux. The command goes to the F723 as `board:unicode:NAME`.
pub mod board_control {
    use super::{Action, Context, format};

    pub const NAME: &str = "board";

    pub fn is_in(text: &str) -> bool {
        text.to_ascii_lowercase().contains("{:board:")
    }

    pub fn meta_action(ctx: &Context, param: &str) -> Action {
        let mut action = ctx.copy_last_action();
        action.command = Some(format!("{NAME}:{}", param.trim().to_ascii_lowercase()));
        action
    }
}

pub mod run_control {
    use super::{Action, Context, format};

    pub const RUN: &str = "run";
    pub const SHELL: &str = "shell";

    /// Whether `{name:param}` is a run or shell command.
    pub fn classify(name: &str, param: &str) -> bool {
        let kind_of = |word: &str| matches!(word.trim().to_lowercase().as_str(), RUN | SHELL);
        if name.eq_ignore_ascii_case("command") {
            let (head, _) = param.split_once(':').unwrap_or((param, ""));
            kind_of(head)
        } else {
            name.eq_ignore_ascii_case(RUN) || name.eq_ignore_ascii_case(SHELL)
        }
    }

    pub fn is_in(text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        lower.contains("{:run:") || lower.contains("{:shell:")
    }

    fn meta(kind: &str, ctx: &Context, param: &str) -> Action {
        let mut action = ctx.copy_last_action();
        action.command = Some(format!("{kind}:{param}"));
        action
    }

    pub fn meta_run(ctx: &Context, param: &str) -> Action {
        if param.trim().is_empty() {
            return ctx.new_action();
        }
        meta(RUN, ctx, param.trim())
    }

    pub fn meta_shell(ctx: &Context, param: &str) -> Action {
        if param.trim().is_empty() {
            return ctx.new_action();
        }
        meta(SHELL, ctx, param)
    }
}

/// Whether the entry is nothing but run and shell commands (and `{:firstup}` / `{:transparent}` markers).
pub fn is_only_commands(text: &str) -> bool {
    let mut commands = 0;
    for atom in atom_regex().find_iter(text) {
        let atom = atom.trim_matches(' ');
        if atom.is_empty() {
            continue;
        }
        let Some(meta) = get_meta(atom).map(unescape_atom) else {
            return false;
        };
        let Some(parsed) = parse_meta(&meta) else {
            return false;
        };
        if run_control::classify(&parsed.name, parsed.param) {
            commands += 1;
        } else if !["firstup", "transparent"]
            .iter()
            .any(|marker| parsed.name.eq_ignore_ascii_case(marker))
        {
            return false;
        }
    }
    commands > 0
}
