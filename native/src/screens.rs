// Screens: a Figma frame as the canvas, with regions that tie a part of the screen to a branch and its endpoints.
use crate::app::CollabCore;
use crate::board::{Board, ContextMap, Ingested, MapItem, MapItemKind, MapSource, Op, Region, SharingMode, Status, ThreadCard, apply_op, status_of};
use crate::figma::{self, HAND_PREFIX};
use crate::maps::{content_id, cut, upload_raws};
use crate::store;
use crate::t3;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MAX_ENDPOINTS: usize = 100;
const MAX_ENDPOINT: usize = 160;
/// Space kept around the frame image when it is fitted to the canvas.
const FIT_MARGIN: f32 = 72.;

pub enum ScreenGesture {
    Pan { last: Point<Pixels>, moved: bool },
    Draw { start: Point<Pixels>, cur: Point<Pixels> },
    /// Move (or resize, from the corner handle) a region. Rects are [x, y, w, h] fractions of the image.
    Region { id: String, start: Point<Pixels>, orig: [f64; 4], cur: [f64; 4], resize: bool, moved: bool },
}

/// The open region editor: what changes on Save.
pub struct RegionDraft {
    pub id: String,
    pub card_id: Option<String>,
    pub endpoints: Vec<String>,
    pub picking: bool,
}

pub struct ScreensUi {
    /// (map id, frame id) on the canvas.
    pub frame: Option<(String, String)>,
    pub zoom: f32,
    pub pan: Point<f32>,
    pub gesture: Option<ScreenGesture>,
    /// Bounds of the canvas in the window, from the last paint.
    pub geom: Rc<RefCell<Bounds<Pixels>>>,
    pub region: Option<String>,
    pub draft: Option<RegionDraft>,
    /// "map/frame/hash" keys whose image download was tried.
    pub tried: HashSet<String>,
    /// "map/frame" -> title, so a removed frame keeps its name.
    pub titles: RefCell<HashMap<String, String>>,
    pub sending: bool,
    pub last_sent: Option<String>,
}

impl Default for ScreensUi {
    fn default() -> Self {
        ScreensUi {
            frame: None,
            zoom: 1.,
            pan: point(0., 0.),
            gesture: None,
            geom: Rc::new(RefCell::new(Bounds::default())),
            region: None,
            draft: None,
            tried: HashSet::new(),
            titles: RefCell::new(HashMap::new()),
            sending: false,
            last_sent: None,
        }
    }
}

/// A frame as the Screens view lists it.
#[derive(Clone)]
pub struct ScreenFrame {
    pub map_id: String,
    pub id: String,
    pub title: String,
    pub url: String,
    pub summary: String,
    pub hash: Option<String>,
    pub removed: bool,
    pub map_title: String,
}

impl ScreenFrame {
    pub fn key(&self) -> String {
        format!("{}/{}", self.map_id, self.id)
    }
}

/// A region with what the view shows for it.
pub struct RegionView {
    pub region: Region,
    pub status: Option<Status>,
    pub word: &'static str,
    pub color: u32,
    pub assignee: Option<String>,
    pub card_title: Option<String>,
}

/// Region colour by the branch's status. The word and the shape say the same, for anyone who can't tell the colours apart.
pub fn status_color(s: Option<Status>) -> u32 {
    match s {
        None => 0xd5d9e0,
        Some(Status::NotStarted) => 0xa3abb9,
        Some(Status::Working) => 0x5aa2ff,
        Some(Status::NeedsSomeone) => 0xf0a845,
        Some(Status::InReview) => 0xb892ff,
        Some(Status::ReadyToFinish) => 0x35c9b4,
        Some(Status::Idle) => 0x8fa3c7,
        Some(Status::Done) => 0x5fcc72,
        Some(Status::Dropped) => 0xe86a66,
    }
}

/// True for a region that covers the whole frame: a thread builds all of it.
pub fn whole(r: &Region) -> bool {
    r.x <= 0.01 && r.y <= 0.01 && r.w >= 0.98 && r.h >= 0.98
}

pub fn png_dims(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = [0u8; 25];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    figma::png_size(&head)
}

fn thread_cards(board: &Board) -> Vec<ThreadCard> {
    let mut v: Vec<ThreadCard> = board.cards.values().filter_map(ThreadCard::from_json).collect();
    v.sort_by(|a, b| a.title.cmp(&b.title));
    v
}

/// The regions a card's thread works on: those in its scope and those linked to it.
pub fn regions_for(board: &Board, card: &ThreadCard) -> Vec<Region> {
    board.regions.values().filter(|r| card.scope.regions.contains(&r.id) || r.card_id.as_deref() == Some(card.id.as_str())).cloned().collect()
}

/// Launch lines for a card with regions: frames, regions, descriptions, endpoints, and how to get the image.
pub fn launch_lines(board: &Board, card_id: &str) -> Vec<String> {
    let Some(card) = board.cards.get(card_id).and_then(ThreadCard::from_json) else { return vec![] };
    let regions = regions_for(board, &card);
    if regions.is_empty() {
        return vec![];
    }
    let mut lines = vec!["Screens in scope:".to_string()];
    for r in &regions {
        let map = board.maps.get(&r.map_id);
        let item = map.and_then(|m| m.items.get(&r.frame_id));
        let frame = item.map(|i| i.title.clone()).unwrap_or_else(|| format!("{} (removed)", r.frame_id));
        let summary = item.map(|i| i.summary.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "no description yet".into());
        lines.push(format!("- Region \"{}\" on frame \"{}\" [frame {}/{}, region {}]: {}", r.label, frame, r.map_id, r.frame_id, r.id, summary));
        lines.push(format!("  Endpoints: {}", if r.endpoints.is_empty() { "none listed".into() } else { r.endpoints.join("; ") }));
        if let Some(u) = item.map(|i| i.url.clone()).filter(|u| !u.is_empty()) {
            lines.push(format!("  Figma: {u}"));
        }
    }
    lines.push(format!(
        "To see a screen, call the collabcore MCP tool get_frame with {{\"regionId\": \"{}\"}}. It returns the frame image, its description, the region bounds and the endpoints.",
        regions[0].id
    ));
    lines
}

impl CollabCore {
    /// Every frame on the board's maps, then frames that are gone but still carry a region.
    pub fn screen_frames(&self) -> Vec<ScreenFrame> {
        let Some(b) = self.board.as_ref() else { return vec![] };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut titles = self.screens.titles.borrow_mut();
        for m in b.maps.values() {
            for i in m.items.values().filter(|i| i.kind == MapItemKind::Frame) {
                let f = ScreenFrame {
                    map_id: m.id.clone(),
                    id: i.id.clone(),
                    title: i.title.clone(),
                    url: i.url.clone(),
                    summary: i.summary.clone(),
                    hash: i.hash.clone(),
                    removed: false,
                    map_title: m.title.clone(),
                };
                titles.insert(f.key(), f.title.clone());
                seen.insert(f.key());
                out.push(f);
            }
        }
        for r in b.regions.values() {
            let key = format!("{}/{}", r.map_id, r.frame_id);
            if seen.insert(key.clone()) {
                out.push(ScreenFrame {
                    map_id: r.map_id.clone(),
                    id: r.frame_id.clone(),
                    title: titles.get(&key).cloned().unwrap_or_else(|| format!("Frame {}", r.frame_id)),
                    url: String::new(),
                    summary: String::new(),
                    hash: None,
                    removed: true,
                    map_title: b.maps.get(&r.map_id).map(|m| m.title.clone()).unwrap_or_default(),
                });
            }
        }
        out
    }

    pub fn current_frame(&self) -> Option<ScreenFrame> {
        let frames = self.screen_frames();
        let want = self.screens.frame.clone();
        frames.iter().find(|f| want.as_ref().is_some_and(|(m, i)| &f.map_id == m && &f.id == i)).or(frames.first()).cloned()
    }

    /// The image on disk for a frame: this version, or for a removed frame the last one seen.
    pub fn frame_png(&self, f: &ScreenFrame) -> Option<PathBuf> {
        figma::cached_image(&self.cfg.data_dir, &f.map_id, &f.id, if f.removed { None } else { f.hash.as_deref() })
    }

    pub fn pick_frame(&mut self, map_id: String, frame_id: String, cx: &mut Context<Self>) {
        self.screens.frame = Some((map_id, frame_id));
        self.screens.zoom = 1.;
        self.screens.pan = point(0., 0.);
        self.screens.region = None;
        self.screens.draft = None;
        cx.notify();
    }

    /// Downloads (and decrypts) frame images this app does not have yet, once each.
    pub fn ensure_frame_images(&mut self, cx: &mut Context<Self>) {
        let Some(b) = self.board.as_ref() else { return };
        let Some(tr) = self.transport.clone() else { return };
        let mut wanted: Vec<(ContextMap, MapItem)> = Vec::new();
        for m in b.maps.values() {
            for i in m.items.values().filter(|i| i.kind == MapItemKind::Frame && i.content_id.is_some()) {
                let key = format!("{}/{}/{}", m.id, i.id, i.hash.as_deref().unwrap_or(""));
                if self.screens.tried.contains(&key) || figma::cached_image(&self.cfg.data_dir, &m.id, &i.id, i.hash.as_deref()).is_some() {
                    continue;
                }
                self.screens.tried.insert(key);
                let mut m2 = m.clone();
                m2.items.clear();
                wanted.push((m2, i.clone()));
            }
        }
        if wanted.is_empty() {
            return;
        }
        let dir = self.cfg.data_dir.clone();
        let task = cx.background_executor().spawn(async move {
            let mut got = 0;
            for (m, i) in wanted {
                // The owner uploads after the room has the item; give it a few tries.
                for _ in 0..10 {
                    if figma::frame_image(&dir, Some(&tr), &m, &i).is_some() {
                        got += 1;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(700));
                }
            }
            got
        });
        cx.spawn(async move |this, cx| {
            if task.await > 0 {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn root_owner(&self, card: &ThreadCard) -> String {
        let mut c = card.clone();
        for _ in 0..64 {
            match c.parent_id.clone().and_then(|p| self.card(&p)) {
                Some(p) => c = p,
                None => break,
            }
        }
        c.owner_id
    }

    /// Same rule as the room: the board owner, or the creator of the root card (of the linked card, or of any root when unlinked).
    pub fn may_edit_region(&self, card_id: Option<&str>) -> bool {
        let me = self.my_id().to_string();
        if me.is_empty() {
            return false;
        }
        if self.is_board_owner() {
            return true;
        }
        match card_id.and_then(|id| self.card(id)) {
            Some(c) => self.root_owner(&c) == me,
            None => self.board.as_ref().is_some_and(|b| thread_cards(b).iter().any(|c| c.parent_id.is_none() && c.owner_id == me)),
        }
    }

    pub fn region_view(&self, r: &Region) -> RegionView {
        let card = r.card_id.as_deref().and_then(|id| self.card(id));
        let status = card.as_ref().map(status_of);
        let word = match (&card, status) {
            (Some(c), Some(s)) => crate::ui::status_word(s, c.driver() == self.my_id()),
            _ => "No thread",
        };
        RegionView {
            region: r.clone(),
            status,
            word,
            color: status_color(status),
            assignee: card.as_ref().map(|c| self.member_name(c.driver())),
            card_title: card.map(|c| c.title),
        }
    }

    /// The frame image's place in the window, fitted to the canvas, then zoomed and panned.
    pub fn screen_image_rect(&self, dims: (u32, u32)) -> Option<Bounds<Pixels>> {
        let cb = *self.screens.geom.borrow();
        let (cw, ch) = (f32::from(cb.size.width), f32::from(cb.size.height));
        if cw < 10. || ch < 10. || dims.0 == 0 || dims.1 == 0 {
            return None;
        }
        let (iw, ih) = (dims.0 as f32, dims.1 as f32);
        let s = ((cw - FIT_MARGIN) / iw).min((ch - FIT_MARGIN) / ih).max(0.01) * self.screens.zoom;
        let (w, h) = (iw * s, ih * s);
        let x = f32::from(cb.origin.x) + (cw - w) / 2. + self.screens.pan.x;
        let y = f32::from(cb.origin.y) + (ch - h) / 2. + self.screens.pan.y;
        Some(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
    }

    /// The image size of the frame on the canvas (a phone screen when the image is not here yet).
    pub fn current_dims(&self, f: &ScreenFrame) -> (u32, u32) {
        self.frame_png(f).and_then(|p| png_dims(&p)).unwrap_or((390, 844))
    }

    fn current_rect(&self) -> Option<(ScreenFrame, Bounds<Pixels>)> {
        let f = self.current_frame()?;
        let r = self.screen_image_rect(self.current_dims(&f))?;
        Some((f, r))
    }

    // ---------- gestures ----------

    pub fn screen_mouse_down(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let inside = self.current_rect().is_some_and(|(f, r)| !f.removed && r.contains(&pos));
        self.screens.gesture = Some(if inside && self.may_edit_region(None) { ScreenGesture::Draw { start: pos, cur: pos } } else { ScreenGesture::Pan { last: pos, moved: false } });
        cx.notify();
    }

    pub fn region_mouse_down(&mut self, id: String, pos: Point<Pixels>, resize: bool) {
        let Some(r) = self.board.as_ref().and_then(|b| b.regions.get(&id)) else { return };
        let rect = [r.x, r.y, r.w, r.h];
        self.screens.gesture = Some(ScreenGesture::Region { id, start: pos, orig: rect, cur: rect, resize, moved: false });
    }

    pub fn screen_mouse_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let img = self.current_rect().map(|(_, r)| r);
        let editable = |s: &Self, id: &str| s.board.as_ref().and_then(|b| b.regions.get(id)).is_some_and(|r| s.may_edit_region(r.card_id.as_deref()));
        let can_move = match &self.screens.gesture {
            Some(ScreenGesture::Region { id, .. }) => editable(self, id),
            _ => false,
        };
        match &mut self.screens.gesture {
            Some(ScreenGesture::Pan { last, moved }) => {
                let d = pos - *last;
                if !*moved && f32::from(d.x.abs() + d.y.abs()) < 3. {
                    return;
                }
                *moved = true;
                self.screens.pan.x += f32::from(d.x);
                self.screens.pan.y += f32::from(d.y);
                *last = pos;
            }
            Some(ScreenGesture::Draw { cur, .. }) => *cur = pos,
            Some(ScreenGesture::Region { start, orig, cur, resize, moved, .. }) => {
                let (Some(img), true) = (img, can_move) else { return };
                let d = pos - *start;
                if !*moved && f32::from(d.x.abs() + d.y.abs()) < 3. {
                    return;
                }
                *moved = true;
                let dx = f64::from(f32::from(d.x) / f32::from(img.size.width));
                let dy = f64::from(f32::from(d.y) / f32::from(img.size.height));
                let [x, y, w, h] = *orig;
                *cur = if *resize {
                    [x, y, (w + dx).clamp(0.02, 1. - x), (h + dy).clamp(0.02, 1. - y)]
                } else {
                    [(x + dx).clamp(0., 1. - w), (y + dy).clamp(0., 1. - h), w, h]
                };
            }
            None => return,
        }
        cx.notify();
    }

    pub fn screen_mouse_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.screens.gesture.take() {
            Some(ScreenGesture::Pan { moved: false, .. }) => {
                self.screens.region = None;
                self.screens.draft = None;
            }
            Some(ScreenGesture::Draw { start, cur }) => self.finish_draw(start, cur, window, cx),
            Some(ScreenGesture::Region { id, moved: false, .. }) => self.click_region(id, window, cx),
            Some(ScreenGesture::Region { id, cur, moved: true, .. }) => {
                if let Some(mut r) = self.board.as_ref().and_then(|b| b.regions.get(&id)).cloned() {
                    [r.x, r.y, r.w, r.h] = cur.map(|v| (v * 10_000.).round() / 10_000.);
                    r.by = self.my_id().into();
                    self.put_region(r, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn screen_scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let d = match e.delta {
            ScrollDelta::Pixels(p) => point(f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => point(l.x * 20., l.y * 20.),
        };
        if e.modifiers.platform || e.modifiers.control {
            self.screen_zoom((1. + d.y * 0.01).clamp(0.5, 1.5), cx);
        } else {
            self.screens.pan.x += d.x;
            self.screens.pan.y += d.y;
            cx.notify();
        }
    }

    pub fn screen_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        let z = (self.screens.zoom * factor).clamp(0.25, 6.);
        let k = z / self.screens.zoom;
        self.screens.pan = point(self.screens.pan.x * k, self.screens.pan.y * k);
        self.screens.zoom = z;
        cx.notify();
    }

    pub fn screen_fit(&mut self, cx: &mut Context<Self>) {
        self.screens.zoom = 1.;
        self.screens.pan = point(0., 0.);
        cx.notify();
    }

    // ---------- regions ----------

    fn put_region(&mut self, region: Region, cx: &mut Context<Self>) {
        let op = Op::RegionPut { region };
        if self.send(op.clone(), cx)
            && let Some(b) = self.board.as_mut()
        {
            apply_op(b, &op);
        }
    }

    fn finish_draw(&mut self, a: Point<Pixels>, b: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((f, img)) = self.current_rect() else { return };
        let fx = |p: Pixels| f64::from((f32::from(p - img.origin.x) / f32::from(img.size.width)).clamp(0., 1.));
        let fy = |p: Pixels| f64::from((f32::from(p - img.origin.y) / f32::from(img.size.height)).clamp(0., 1.));
        let (x0, x1) = (fx(a.x.min(b.x)), fx(a.x.max(b.x)));
        let (y0, y1) = (fy(a.y.min(b.y)), fy(a.y.max(b.y)));
        if x1 - x0 < 0.02 || y1 - y0 < 0.02 {
            self.screens.region = None;
            self.screens.draft = None;
            return;
        }
        let n = self.board.as_ref().map_or(0, |b| b.regions.values().filter(|r| r.map_id == f.map_id && r.frame_id == f.id).count()) + 1;
        let round = |v: f64| (v * 10_000.).round() / 10_000.;
        let region = Region {
            id: uuid::Uuid::new_v4().to_string(),
            map_id: f.map_id.clone(),
            frame_id: f.id.clone(),
            x: round(x0),
            y: round(y0),
            w: round(x1 - x0),
            h: round(y1 - y0),
            label: format!("Region {n}"),
            card_id: None,
            endpoints: vec![],
            by: self.my_id().into(),
        };
        let id = region.id.clone();
        self.put_region(region, cx);
        self.open_region_editor(id, window, cx);
        // A new region starts with an empty label field; Save keeps "Region n" when nothing is typed.
        self.inputs.region_label.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn open_region_editor(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.board.as_ref().and_then(|b| b.regions.get(&id)).cloned() else { return };
        self.screens.region = Some(id.clone());
        self.screens.draft = Some(RegionDraft { id, card_id: r.card_id.clone(), endpoints: r.endpoints.clone(), picking: false });
        let label = r.label.clone();
        self.inputs.region_label.update(cx, |s, cx| s.set_value(label, window, cx));
        self.inputs.region_endpoint.update(cx, |s, cx| s.set_value("", window, cx));
    }

    /// Selects the region and its thread, and opens the region's editor.
    pub fn click_region(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.board.as_ref().and_then(|b| b.regions.get(&id)).cloned() else { return };
        if let Some(card) = r.card_id.clone().filter(|c| self.card(c).is_some()) {
            self.select(Some(card), cx);
        }
        self.open_region_editor(id, window, cx);
        cx.notify();
    }

    pub fn close_region(&mut self, cx: &mut Context<Self>) {
        self.screens.region = None;
        self.screens.draft = None;
        cx.notify();
    }

    pub fn pick_region_card(&mut self, card: Option<String>, cx: &mut Context<Self>) {
        if let Some(d) = self.screens.draft.as_mut() {
            d.card_id = card;
            d.picking = false;
        }
        cx.notify();
    }

    pub fn toggle_region_cards(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.screens.draft.as_mut() {
            d.picking = !d.picking;
        }
        cx.notify();
    }

    pub fn add_region_endpoint(&mut self, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = text.is_none();
        let text = text.unwrap_or_else(|| self.inputs.region_endpoint.read(cx).value().to_string());
        let name = cut(&text, MAX_ENDPOINT);
        let Some(d) = self.screens.draft.as_mut() else { return };
        if !name.is_empty() && !d.endpoints.contains(&name) && d.endpoints.len() < MAX_ENDPOINTS {
            d.endpoints.push(name);
        }
        if typed {
            self.inputs.region_endpoint.update(cx, |s, cx| s.set_value("", window, cx));
        }
        cx.notify();
    }

    pub fn remove_region_endpoint(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(d) = self.screens.draft.as_mut()
            && i < d.endpoints.len()
        {
            d.endpoints.remove(i);
        }
        cx.notify();
    }

    /// Contract names found on the board's maps, for endpoint suggestions.
    pub fn endpoint_suggestions(&self, typed: &str) -> Vec<String> {
        let Some(b) = self.board.as_ref() else { return vec![] };
        let have: HashSet<&String> = self.screens.draft.as_ref().map(|d| d.endpoints.iter().collect()).unwrap_or_default();
        let typed = typed.trim().to_lowercase();
        // Names on the region's own frame first, then the rest of the board.
        let own: Vec<&String> = self
            .screens
            .region
            .as_ref()
            .and_then(|id| b.regions.get(id))
            .and_then(|r| b.maps.get(&r.map_id).and_then(|m| m.items.get(&r.frame_id)))
            .map(|i| i.contracts.iter().collect())
            .unwrap_or_default();
        let all: BTreeSet<&String> = b.maps.values().flat_map(|m| m.items.values()).flat_map(|i| i.contracts.iter()).collect();
        let mut seen = HashSet::new();
        own.into_iter()
            .chain(all)
            .filter(|n| seen.insert(*n) && !have.contains(n) && (typed.is_empty() || n.to_lowercase().contains(&typed)))
            .take(8)
            .cloned()
            .collect()
    }

    pub fn save_region(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.screens.draft.as_ref() else { return };
        let Some(mut r) = self.board.as_ref().and_then(|b| b.regions.get(&d.id)).cloned() else { return };
        let old_card = r.card_id.clone();
        if !self.may_edit_region(old_card.as_deref()) || !self.may_edit_region(d.card_id.as_deref()) {
            return self.toast("Only the board owner or the main thread's creator can change regions", cx);
        }
        let label = cut(&self.inputs.region_label.read(cx).value(), 200);
        if !label.is_empty() {
            r.label = label;
        }
        r.card_id = d.card_id.clone();
        r.endpoints = d.endpoints.clone();
        r.by = self.my_id().into();
        self.put_region(r.clone(), cx);
        if old_card != r.card_id {
            if let Some(o) = old_card {
                self.unlink_region_scope(&o, &r, cx);
            }
            if let Some(n) = r.card_id.clone() {
                self.link_region_scope(&n, &r, cx);
            }
        }
        self.toast("Region saved", cx);
    }

    /// The region and its frame go into the branch's scope, so proposals and must-review notices reach it.
    fn link_region_scope(&mut self, card_id: &str, r: &Region, cx: &mut Context<Self>) {
        let Some(card) = self.card(card_id) else { return };
        if !self.can_plan(&card) {
            return self.toast("Ask the thread's creator to add this region", cx);
        }
        let mut scope = card.scope.clone();
        if !scope.regions.contains(&r.id) {
            scope.regions.push(r.id.clone());
        }
        let src = format!("{}/{}", r.map_id, r.frame_id);
        if !scope.sources.iter().any(|s| s == &r.map_id || s == &src) {
            scope.sources.push(src);
        }
        self.patch(card_id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
    }

    fn unlink_region_scope(&mut self, card_id: &str, r: &Region, cx: &mut Context<Self>) {
        let Some(card) = self.card(card_id) else { return };
        if !self.can_plan(&card) {
            return;
        }
        let mut scope = card.scope.clone();
        scope.regions.retain(|x| x != &r.id);
        let others = self.board.as_ref().is_some_and(|b| b.regions.values().any(|o| o.id != r.id && o.card_id.as_deref() == Some(card_id) && o.map_id == r.map_id && o.frame_id == r.frame_id));
        if !others {
            let src = format!("{}/{}", r.map_id, r.frame_id);
            scope.sources.retain(|s| s != &src);
        }
        self.patch(card_id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
    }

    /// A thread works on this screen: a region that covers the whole frame links them, and the frame and its endpoints
    /// go into the thread's scope.
    pub fn link_frame(&mut self, map: &str, frame: &str, card_id: &str, cx: &mut Context<Self>) {
        let (Some(b), Some(card)) = (self.board.as_ref(), self.card(card_id)) else { return };
        let here: Vec<&Region> = b.regions.values().filter(|r| r.map_id == map && r.frame_id == frame).collect();
        if here.iter().any(|r| r.card_id.as_deref() == Some(card_id)) {
            return self.toast("This thread already works on that screen", cx);
        }
        if !self.can_plan(&card) {
            return self.toast(format!("Only {} can change what this thread covers", self.name_of(&card.owner_id)), cx);
        }
        let endpoints: Vec<String> = crate::tree::frame_endpoints(b, map, frame).into_iter().take(MAX_ENDPOINTS).collect();
        let title = b.maps.get(map).and_then(|m| m.items.get(frame)).map_or("Screen".to_string(), |i| cut(&i.title, 200));
        let region = here.into_iter().find(|r| r.card_id.is_none() && whole(r)).cloned().unwrap_or(Region {
            id: uuid::Uuid::new_v4().to_string(),
            map_id: map.into(),
            frame_id: frame.into(),
            x: 0.,
            y: 0.,
            w: 1.,
            h: 1.,
            label: title,
            card_id: None,
            endpoints: vec![],
            by: String::new(),
        });
        let mut scope = card.scope.clone();
        let source = format!("{map}/{frame}");
        if !scope.sources.iter().any(|s| s == map || *s == source) {
            scope.sources.push(source);
        }
        for e in &endpoints {
            if !scope.endpoints.contains(e) && scope.endpoints.len() < MAX_ENDPOINTS {
                scope.endpoints.push(e.clone());
            }
        }
        // The room lets only the board owner and the main thread's creator change regions. The scope alone still puts
        // this thread under its screen.
        if self.may_edit_region(Some(card_id)) {
            scope.regions.push(region.id.clone());
            self.put_region(Region { card_id: Some(card_id.into()), endpoints, by: self.my_id().into(), ..region }, cx);
        }
        if scope != card.scope {
            self.patch_now(card_id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
        }
    }

    /// Adds the region's endpoints to its thread's scope.
    pub fn region_endpoints_to_scope(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.screens.region.clone().and_then(|id| self.board.as_ref().and_then(|b| b.regions.get(&id)).cloned()) else { return };
        let Some(card) = r.card_id.as_deref().and_then(|id| self.card(id)) else { return };
        if !self.can_plan(&card) {
            return self.toast("Only the thread's creator or the board owner can change what it covers", cx);
        }
        let mut scope = card.scope.clone();
        for e in &r.endpoints {
            if !scope.endpoints.contains(e) && scope.endpoints.len() < MAX_ENDPOINTS {
                scope.endpoints.push(e.clone());
            }
        }
        self.patch(&card.id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
        self.toast("The thread has these APIs now", cx);
    }

    pub fn delete_region(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.screens.region.clone().and_then(|id| self.board.as_ref().and_then(|b| b.regions.get(&id)).cloned()) else { return };
        if !self.may_edit_region(r.card_id.as_deref()) {
            return;
        }
        let op = Op::RegionDel { id: r.id.clone() };
        if self.send(op.clone(), cx)
            && let Some(b) = self.board.as_mut()
        {
            apply_op(b, &op);
        }
        if let Some(c) = r.card_id.clone() {
            self.unlink_region_scope(&c, &r, cx);
        }
        self.close_region(cx);
    }

    /// Driver only, on click: sends the frame image with the description and endpoints into the branch's own thread.
    pub fn send_region_to_thread(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.screens.region.clone().and_then(|id| self.board.as_ref().and_then(|b| b.regions.get(&id)).cloned()) else { return };
        let Some(card) = r.card_id.as_deref().and_then(|id| self.card(id)) else { return };
        let Some(thread) = card.t3.as_ref().map(|t| t.thread_id.clone()) else { return };
        if !self.drives(&card) || self.screens.sending {
            return;
        }
        let Some(b) = self.board.as_ref() else { return };
        let map = b.maps.get(&r.map_id).cloned();
        let item = map.as_ref().and_then(|m| m.items.get(&r.frame_id).cloned());
        let title = item.as_ref().map(|i| i.title.clone()).unwrap_or_else(|| r.frame_id.clone());
        let mut text = format!(
            "Screen \"{title}\", region \"{}\" (left {:.0}%, top {:.0}%, width {:.0}%, height {:.0}% of the image).",
            r.label,
            r.x * 100.,
            r.y * 100.,
            r.w * 100.,
            r.h * 100.
        );
        if let Some(i) = &item {
            if !i.summary.is_empty() {
                text.push_str(&format!("\nDescription: {}", i.summary));
            }
            if !i.url.is_empty() {
                text.push_str(&format!("\nFigma: {}", i.url));
            }
        }
        text.push_str(&format!("\nEndpoints: {}", if r.endpoints.is_empty() { "none listed".into() } else { r.endpoints.join("; ") }));
        self.screens.sending = true;
        cx.notify();
        let (t3, dir, tr) = (self.t3.clone(), self.cfg.data_dir.clone(), self.transport.clone());
        let (map_id, frame_id) = (r.map_id.clone(), r.frame_id.clone());
        let message = text.clone();
        let task = cx.background_executor().spawn(async move {
            let png = match (&map, &item) {
                (Some(m), Some(i)) => figma::frame_image(&dir, tr.as_ref(), m, i),
                _ => figma::cached_image(&dir, &map_id, &frame_id, None).and_then(|p| std::fs::read(p).ok()),
            };
            let Some(png) = png else { return Err("The frame image is not on this computer yet.".to_string()) };
            let name = format!("frame-{}.png", frame_id.replace(':', "-"));
            t3::send_images(&t3, &thread, &message, &[(name, figma::downscale(&png, 2000))]).map_err(|e| format!("{e:?}"))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.screens.sending = false;
                match res {
                    Ok(()) => {
                        s.screens.last_sent = Some(text);
                        s.toast("Sent the screen to the thread", cx);
                    }
                    Err(e) => s.toast(format!("Couldn't send the screen: {e}"), cx),
                }
            });
        })
        .detach();
    }

    // ---------- screen images added by hand ----------

    /// Opens the file picker for a PNG or JPEG screen image.
    pub fn pick_screen_image(&mut self, map_id: Option<String>, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Add".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |s, cx| {
                    for p in paths {
                        if let Err(e) = s.add_screen_image(p, map_id.clone(), cx) {
                            s.toast(e, cx);
                        }
                    }
                });
            }
        })
        .detach();
    }

    /// Adds a dropped or picked image as a frame: onto the given map, else the open frame's map, else my Figma map,
    /// else a new "Screen images" map. Returns "mapId/frameId".
    pub fn add_screen_image(&mut self, path: PathBuf, map_id: Option<String>, cx: &mut Context<Self>) -> Result<String, String> {
        let me = self.my_id().to_string();
        let Some(board) = self.board.as_ref() else { return Err("Open a board first".into()) };
        let meta = std::fs::metadata(&path).map_err(|_| "That file is not readable".to_string())?;
        if meta.len() as usize > figma::MAX_IMAGE {
            return Err("That image is over 10 MB".into());
        }
        let bytes = std::fs::read(&path).map_err(|_| "That file is not readable".to_string())?;
        let png = figma::as_png(bytes).ok_or_else(|| "That file is not a PNG or JPEG image".to_string())?;
        let usable = |m: &ContextMap| m.by == me && matches!(m.source, MapSource::Figma | MapSource::File);
        let target = map_id
            .and_then(|id| board.maps.get(&id).filter(|m| usable(m)).map(|m| m.id.clone()))
            .or_else(|| self.screens.frame.as_ref().and_then(|(m, _)| board.maps.get(m)).filter(|m| usable(m)).map(|m| m.id.clone()))
            .or_else(|| board.maps.values().find(|m| m.by == me && m.source == MapSource::Figma).map(|m| m.id.clone()))
            .or_else(|| board.maps.values().find(|m| m.by == me && m.source == MapSource::File).map(|m| m.id.clone()));
        let stored = board.sharing_mode == SharingMode::Stored;
        let map_id = match target {
            Some(id) => id,
            None => {
                let map = ContextMap {
                    id: uuid::Uuid::new_v4().to_string(),
                    by: me.clone(),
                    source: MapSource::File,
                    title: "Screen images".into(),
                    url: String::new(),
                    refreshed_at: None,
                    version: None,
                    canonical_of: None,
                    items: Default::default(),
                };
                let id = map.id.clone();
                let op = Op::MapPut { map };
                if self.send(op.clone(), cx)
                    && let Some(b) = self.board.as_mut()
                {
                    apply_op(b, &op);
                }
                id
            }
        };
        let frame_id = format!("{HAND_PREFIX}{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let hash = figma::save_image(&self.cfg.data_dir, &map_id, &frame_id, &png);
        let title = path.file_stem().and_then(|s| s.to_str()).map(|s| cut(s, 200)).filter(|s| !s.is_empty()).unwrap_or_else(|| "Screen".into());
        let cid = stored.then(|| content_id(&map_id, &frame_id));
        let now = t3::now_iso();
        let item = MapItem {
            id: frame_id.clone(),
            parent_id: None,
            title,
            url: String::new(),
            kind: MapItemKind::Frame,
            summary: "Screen image added by hand.".into(),
            edited_at: now.clone(),
            contracts: vec![],
            content_id: cid.clone(),
            hash: Some(hash),
            duplicate_of: None,
            ingested: Ingested { by: me, model: "by hand".into(), at: now.clone() },
            changed: None,
            node_content_id: None,
            node_hash: None,
        };
        let op = Op::MapItems { map_id: map_id.clone(), upsert: vec![item], remove: vec![], refreshed_at: Some(Some(now)), version: None };
        if self.send(op.clone(), cx)
            && let Some(b) = self.board.as_mut()
        {
            apply_op(b, &op);
        }
        if let (Some(cid), Some(tr)) = (cid, self.transport.clone()) {
            let (done, errors) = (self.maps.uploads.clone(), self.maps.upload_errors.clone());
            cx.background_executor().spawn(async move { upload_raws(tr, vec![(cid, png)], done, errors) }).detach();
        }
        self.screens.frame = Some((map_id.clone(), frame_id.clone()));
        self.screens.region = None;
        self.screens.draft = None;
        self.toast("Screen image added", cx);
        Ok(format!("{map_id}/{frame_id}"))
    }

    // ---------- automation ----------

    pub fn screens_state(&self) -> Value {
        let frames = self.screen_frames();
        let current = self.current_frame();
        let regions: Vec<Value> = self
            .board
            .as_ref()
            .map(|b| {
                b.regions
                    .values()
                    .map(|r| {
                        let v = self.region_view(r);
                        let removed = !b.maps.get(&r.map_id).is_some_and(|m| m.items.contains_key(&r.frame_id));
                        json!({
                            "id": r.id, "mapId": r.map_id, "frameId": r.frame_id, "label": r.label, "cardId": r.card_id,
                            "endpoints": r.endpoints, "x": r.x, "y": r.y, "w": r.w, "h": r.h, "by": r.by,
                            "status": v.status.map(|s| s.label()), "statusWord": v.word, "color": format!("#{:06x}", v.color),
                            "assignee": v.assignee, "cardTitle": v.card_title, "frameRemoved": removed,
                            "canEdit": self.may_edit_region(r.card_id.as_deref()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rect = current.as_ref().and_then(|f| self.screen_image_rect(self.current_dims(f)));
        json!({
            "frame": current.as_ref().map(|f| f.key()),
            "frames": frames.iter().map(|f| {
                let png = self.frame_png(f);
                json!({
                    "mapId": f.map_id, "id": f.id, "title": f.title, "removed": f.removed, "summary": f.summary,
                    "hash": f.hash, "hasImage": png.is_some(),
                    "imageSha": png.and_then(|p| std::fs::read(p).ok()).map(|b| store::sha256_hex(&b)),
                })
            }).collect::<Vec<_>>(),
            "regions": regions,
            "selectedRegion": self.screens.region,
            "editor": self.screens.draft.as_ref().map(|d| json!({ "id": d.id, "cardId": d.card_id, "endpoints": d.endpoints, "picking": d.picking })),
            "imageRect": rect.map(|r| [f32::from(r.origin.x), f32::from(r.origin.y), f32::from(r.size.width), f32::from(r.size.height)]),
            "zoom": self.screens.zoom,
            "canDraw": self.may_edit_region(None),
            "sending": self.screens.sending,
            "lastSent": self.screens.last_sent,
        })
    }
}
