// The agent skill: a SKILL.md that tells Claude Code and Codex how to use a CollabCore board, offered once
// T3 Code connects. Written to ~/.claude/skills/collabcore and ~/.agents/skills/collabcore (Codex's skills
// folder). The last line records the version and a hash of the text, so an update replaces only a file the
// person has not edited. COLLABCORE_AGENT_HOME stands in for the home folder (the e2e uses a temp folder).
use crate::app::CollabCore;
use crate::ui::{Kind, LINE, MUTED, PANEL, button, c};
use gpui_kit::TestSupportExt;
use gpui_kit::*;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const BODY: &str = "---
name: collabcore
description: Use when the thread is a card on a CollabCore board, or the task mentions the board, its spec, context pages, screens, questions or decisions. Reads the board through the collabcore MCP server.
---

# CollabCore board

This thread is one branch of a CollabCore board. The board's `collabcore` MCP server is read-only except for proposals.

- Before you build, call `get_spec` for the card and follow it. Call `list_context` and read the pages that matter with `get_page`.
- For a screen, call `get_frame` and build to its regions and endpoints.
- Call `list_notices` at the start and after long steps; a must-review notice comes before Mark done.
- Call `list_open_items` to see questions in your scope, and `get_item` for the proof of one.
- Call `list_decisions` before you change something a decision covers.
- To change the parent's spec, page, region or contract, call `send_proposal`; never edit the parent's work yourself.
";

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn full_text() -> String {
    format!("{BODY}\n<!-- collabcore-version: {VERSION} · sha256: {} -->\n", hash(BODY))
}

pub fn agent_home() -> PathBuf {
    std::env::var_os("COLLABCORE_AGENT_HOME").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default()
}

pub fn skill_paths() -> [PathBuf; 2] {
    let home = agent_home();
    [home.join(".claude/skills/collabcore/SKILL.md"), home.join(".agents/skills/collabcore/SKILL.md")]
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FileState {
    Missing,
    Current,
    /// Written by an older CollabCore and not edited since: safe to replace.
    Outdated,
    /// Edited by the person (or not ours): never overwritten.
    Edited,
}

fn file_state(path: &Path) -> FileState {
    let Ok(text) = std::fs::read_to_string(path) else { return FileState::Missing };
    if text == full_text() {
        return FileState::Current;
    }
    let Some(idx) = text.rfind("\n<!-- collabcore-version: ") else { return FileState::Edited };
    let (body, tail) = text.split_at(idx);
    match tail.split("sha256: ").nth(1).map(|s| s.trim_end().trim_end_matches("-->").trim()) {
        Some(h) if h == hash(body) => FileState::Outdated,
        _ => FileState::Edited,
    }
}

#[derive(Default)]
pub struct SkillUi {
    pub not_now: bool,
    pub added: bool,
}

fn not_now_marker(cx_dir: &Path) -> PathBuf {
    cx_dir.join("skill-not-now")
}

impl CollabCore {
    pub fn skill_states(&self) -> Vec<FileState> {
        skill_paths().iter().map(|p| file_state(p)).collect()
    }

    /// The banner shows when T3 Code is connected, a file is missing or outdated, and the person did not say Not now.
    fn skill_offer(&self) -> Option<bool> {
        if !self.connection.connected() || self.board.is_none() || self.skill.not_now || not_now_marker(&self.cfg.data_dir).exists() {
            return None;
        }
        let states = self.skill_states();
        if states.contains(&FileState::Missing) {
            Some(false)
        } else if states.contains(&FileState::Outdated) {
            Some(true)
        } else {
            None
        }
    }

    pub fn add_skill(&mut self, cx: &mut Context<Self>) {
        let text = full_text();
        let mut wrote = 0;
        for path in skill_paths() {
            if matches!(file_state(&path), FileState::Missing | FileState::Outdated) {
                let ok = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && crate::store::write_bytes_atomic(&path, text.as_bytes()).is_ok();
                if !ok {
                    return self.toast(format!("Couldn't write {}", path.display()), cx);
                }
                wrote += 1;
            }
        }
        self.skill.added = true;
        if wrote > 0 {
            self.toast("Added the CollabCore skill for Claude Code and Codex", cx);
        }
        // The skill reads the board through the pull server, so register it for the board's project too.
        if self.board.as_ref().is_some_and(|b| b.project.is_some()) && !self.maps.registered {
            self.register_pull_server(true, cx);
        }
        cx.notify();
    }

    pub fn skill_not_now(&mut self, cx: &mut Context<Self>) {
        self.skill.not_now = true;
        let _ = std::fs::write(not_now_marker(&self.cfg.data_dir), b"");
        cx.notify();
    }

    pub fn skill_state(&self) -> serde_json::Value {
        serde_json::json!({
            "offer": self.skill_offer().map(|update| if update { "update" } else { "add" }),
            "files": self.skill_states().iter().map(|s| format!("{s:?}")).collect::<Vec<_>>(),
        })
    }

    pub fn render_skill_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let update = self.skill_offer()?;
        let line = if update {
            "Skill update available".to_string()
        } else {
            "Teach Claude Code and Codex to read this board".to_string()
        };
        Some(
            div()
                .id("skill-banner")
                .mx(px(10.))
                .mb(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .text_size(px(12.5))
                .rounded(px(9.))
                .bg(c(PANEL))
                .border_1()
                .border_color(c(LINE))
                .child(div().flex().flex_col().gap(px(2.)).child(line).child(
                    div().text_size(px(11.)).text_color(c(MUTED)).child(format!("Skill {VERSION} · {} · to ~/.claude and ~/.agents", hash(BODY))),
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("skill-add", if update { "Update" } else { "Add skill" }, Kind::Primary, false, cx.listener(|s, _, _, cx| s.add_skill(cx))))
                        .child(button("skill-not-now", "Not now", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.skill_not_now(cx)))),
                )
                .test_support()
                .into_any_element(),
        )
    }
}
