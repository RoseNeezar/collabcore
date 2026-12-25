//! The tree: a pure function from the board to nodes with positions and the wires between them. Columns go left to
//! right: sources, main thread, screens, APIs, threads. The result is the same for everybody on the board.
use crate::board::{Board, HISTORY_CAP, HistoryEvent, LedgerItem, MapItem, MapItemKind, PrState, Region, Status, ThreadCard, status_of};
use crate::{figma, ledger};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const NODE_W: f32 = 212.;
pub const MAIN_W: f32 = 236.;
/// Space between two columns; the wires run in it.
const GAP_X: f32 = 44.;
const GAP_Y: f32 = 20.;
/// Space above a group of nodes for its label, and between two root threads.
pub const LABEL_H: f32 = 26.;
const ROOT_GAP: f32 = 72.;
/// The ports sit on a node's title line, this far under its top.
pub const PORT_Y: f32 = 21.;
pub const PAD: f32 = 12.;
pub const LINE_H: f32 = 18.;
/// The picture of a screen, and the space around it.
pub const IMAGE_H: f32 = 136.;
pub const IMAGE_PAD: f32 = 8.;
pub const ROW_H: f32 = 20.;
pub const FOOT_H: f32 = 36.;
const MAX_SCREENS: usize = 8;
pub const MAX_ENDPOINTS: usize = 6;

const SOURCES: usize = 0;
const MAIN: usize = 1;
const SCREENS: usize = 2;
const APIS: usize = 3;
const THREADS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// A context item.
    Source(String),
    /// A context map: a page tree or a design file.
    Map(String),
    Thread { id: String, main: bool, text: String, title_lines: usize, text_lines: usize, pr: bool },
    Screen { map: String, frame: String, questions: usize, start: bool, picture: bool },
    Api { map: String, frame: String, endpoints: Vec<String> },
    /// The screens of a map that are not shown yet.
    More { map: String, count: usize },
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: String,
    pub what: What,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct Edge {
    pub from: usize,
    pub to: usize,
    /// The thread whose status colours the wire.
    pub thread: Option<String>,
}

#[derive(Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// What each group of nodes is, above its first node.
    pub labels: Vec<(f32, f32, &'static str)>,
    pub cards: HashMap<String, ThreadCard>,
    pub main: Option<String>,
    /// Context items each thread gets: its own, its parents' and the project's.
    pub context: HashMap<String, usize>,
}

impl Tree {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// How many of the main thread's threads are done, and how many there are. Dropped ones do not count.
    pub fn progress(&self) -> (usize, usize) {
        let under_main = |c: &ThreadCard| {
            let mut next = c.parent_id.as_ref();
            for _ in 0..self.cards.len() {
                if next.is_none() || next == self.main.as_ref() {
                    break;
                }
                next = next.and_then(|p| self.cards.get(p)).and_then(|p| p.parent_id.as_ref());
            }
            next.is_some() && next == self.main.as_ref()
        };
        let counted = self.cards.values().filter(|c| under_main(c)).map(status_of).filter(|s| *s != Status::Dropped);
        counted.fold((0, 0), |(done, all), s| (done + usize::from(s == Status::Done), all + 1))
    }

    /// Left, top, right and bottom of all nodes.
    pub fn extent(&self) -> Option<(f32, f32, f32, f32)> {
        self.nodes.iter().fold(None, |e, n| {
            let (l, t, r, b) = e.unwrap_or((n.x, n.y, n.x + n.w, n.y + n.h));
            Some((l.min(n.x), t.min(n.y), r.max(n.x + n.w), b.max(n.y + n.h)))
        })
    }
}

pub fn thread_node(card_id: &str) -> String {
    format!("card-{card_id}")
}

pub fn screen_node(map: &str, frame: &str) -> String {
    format!("screen-frame-{map}-{frame}")
}

pub fn api_node(map: &str, frame: &str) -> String {
    format!("node-api-{map}-{frame}")
}

fn column_x(col: usize) -> f32 {
    match col {
        SOURCES => 0.,
        MAIN => NODE_W + GAP_X,
        n => NODE_W + GAP_X + MAIN_W + GAP_X + (n - SCREENS) as f32 * (NODE_W + GAP_X),
    }
}

/// How many lines `text` takes at this size, from average letter widths. The nodes clip at the same count, so a wrong
/// guess costs at most one empty line.
fn lines(text: &str, width: f32, size: f32, max: usize) -> usize {
    let word = |w: &str| {
        w.chars()
            .map(|c| match c {
                'i' | 'j' | 'l' | 't' | 'f' | 'r' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '(' | ')' => 0.34,
                'm' | 'w' | 'M' | 'W' => 0.88,
                c if c.is_uppercase() => 0.68,
                _ => 0.57,
            })
            .sum::<f32>()
            * size
    };
    let (mut n, mut x) = (1, 0.);
    for w in text.split_whitespace() {
        let w = word(w);
        if x > 0. && x + w > width {
            n += 1;
            x = 0.;
        }
        x += w + size * 0.28;
    }
    n.min(max)
}

/// The endpoints a frame needs: its regions' own, else the names found when the frame was read.
pub fn frame_endpoints(board: &Board, map: &str, frame: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut regions: Vec<&Region> = regions_on(board, map, frame).collect();
    regions.sort_by(|a, b| (b.w * b.h).total_cmp(&(a.w * a.h)));
    for e in regions.into_iter().flat_map(|r| &r.endpoints) {
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    if out.is_empty() {
        out = board.maps.get(map).and_then(|m| m.items.get(frame)).map(|i| i.contracts.clone()).unwrap_or_default();
    }
    out
}

fn regions_on<'a>(board: &'a Board, map: &'a str, frame: &'a str) -> impl Iterator<Item = &'a Region> {
    board.regions.values().filter(move |r| r.map_id == map && r.frame_id == frame)
}

/// The threads that work on a frame, by title.
pub fn frame_threads(board: &Board, map: &str, frame: &str) -> Vec<ThreadCard> {
    let key = format!("{map}/{frame}");
    let regions: Vec<&Region> = regions_on(board, map, frame).collect();
    let on = |c: &ThreadCard| c.scope.sources.contains(&key) || regions.iter().any(|r| r.card_id.as_deref() == Some(&c.id) || c.scope.regions.contains(&r.id));
    let mut out: Vec<ThreadCard> = board.cards.values().filter_map(ThreadCard::from_json).filter(on).collect();
    out.sort_by(|a, b| a.title.cmp(&b.title));
    out
}

/// Open questions about a frame.
pub fn frame_questions<'a>(board: &'a Board, map: &str, frame: &str) -> Vec<&'a LedgerItem> {
    let on = |i: &LedgerItem| match i.region_id.as_ref().and_then(|r| board.regions.get(r)) {
        Some(r) => r.map_id == map && r.frame_id == frame,
        None => i.ask.frame_id.as_deref() == Some(frame),
    };
    ledger::listed(board).into_iter().filter(|i| ledger::is_open(i) && on(i)).collect()
}

/// "1:9" before "1:10"; images added by hand come last, oldest first.
fn frame_order(i: &MapItem) -> (bool, String, Vec<u64>, String) {
    let hand = i.id.starts_with(figma::HAND_PREFIX);
    let numbers = i.id.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    (hand, if hand { i.edited_at.clone() } else { String::new() }, if hand { vec![] } else { numbers }, i.id.clone())
}

struct Builder<'a> {
    board: &'a Board,
    tree: Tree,
    kids: HashMap<String, Vec<String>>,
    /// Threads that sit under a screen instead of under their parent.
    placed: HashSet<String>,
    own: HashMap<&'a str, usize>,
}

pub fn layout(board: &Board, expanded: &HashSet<String>) -> Tree {
    // The room keeps a limited history: with a full one, a thread with no "created" entry is older than all that have
    // one. Otherwise it was made a moment ago and its entry is on its way.
    let created: HashMap<&str, &str> = board.history.iter().rev().filter(|e| e.event == HistoryEvent::Created).map(|e| (e.card_id.as_str(), e.at.as_str())).collect();
    let full = board.history.len() >= HISTORY_CAP;
    let age = |c: &ThreadCard| created.get(c.id.as_str()).map_or((if full { 0 } else { 2 }, ""), |at| (1, *at));
    let mut cards: Vec<ThreadCard> = board.cards.values().filter_map(ThreadCard::from_json).collect();
    cards.sort_by(|a, b| age(a).cmp(&age(b)).then_with(|| a.id.cmp(&b.id)));
    let known: HashSet<String> = cards.iter().map(|c| c.id.clone()).collect();
    let mut kids: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots: Vec<String> = vec![];
    for c in &cards {
        match c.parent_id.as_ref().filter(|p| known.contains(*p)) {
            Some(p) => kids.entry(p.clone()).or_default().push(c.id.clone()),
            None => roots.push(c.id.clone()),
        }
    }
    let mut own: HashMap<&str, usize> = HashMap::new();
    for item in board.contexts.values() {
        *own.entry(item.thread_card_id().unwrap_or("")).or_default() += 1;
    }
    let order: Vec<String> = cards.iter().map(|c| c.id.clone()).collect();
    let main = roots.first().cloned();
    let mut b = Builder {
        board,
        tree: Tree { cards: cards.into_iter().map(|c| (c.id.clone(), c)).collect(), main: main.clone(), ..Default::default() },
        kids,
        placed: HashSet::new(),
        own,
    };
    let mut y = b.main_tree(main.as_deref(), &order, expanded);
    for root in roots.iter().skip(1).filter(|r| !b.placed.contains(*r)).cloned().collect::<Vec<_>>() {
        y += ROOT_GAP;
        let height = b.thread(&root, MAIN, y, None).max(b.sources(&root, y));
        y += height;
    }
    b.count_context(&order);
    b.tree
}

impl Builder<'_> {
    fn add(&mut self, id: String, what: What, col: usize, y: f32, h: f32) -> usize {
        let w = if col == MAIN { MAIN_W } else { NODE_W };
        self.tree.nodes.push(Node { id, what, x: column_x(col), y, w, h });
        self.tree.nodes.len() - 1
    }

    fn wire(&mut self, from: Option<usize>, to: usize, thread: Option<&str>) {
        if let Some(from) = from {
            self.tree.edges.push(Edge { from, to, thread: thread.map(String::from) });
        }
    }

    fn label(&mut self, col: usize, y: f32, text: &'static str) {
        self.tree.labels.push((column_x(col), y - LABEL_H, text));
    }

    /// The main thread with its sources, the screens, their APIs and the threads that build them. Returns the bottom.
    fn main_tree(&mut self, main: Option<&str>, order: &[String], expanded: &HashSet<String>) -> f32 {
        let board = self.board;
        let main_node = main.map(|id| {
            self.label(MAIN, 0., "Project");
            self.thread_only(id, true, MAIN, 0.)
        });
        let left = self.sources(main.unwrap_or(""), 0.);
        if left > 0. {
            self.label(SOURCES, 0., "Sources");
        }
        let mut frames: Vec<(&str, Vec<&str>)> = vec![];
        let mut maps: Vec<_> = board.maps.values().collect();
        maps.sort_by_key(|m| (m.title.to_lowercase(), &m.id));
        for m in maps {
            let mut items: Vec<&MapItem> = m.items.values().filter(|i| i.kind == MapItemKind::Frame).collect();
            items.sort_by_key(|i| frame_order(i));
            let mut ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
            // A frame that is gone from the file stays while a thread works on it.
            for r in board.regions.values().filter(|r| r.map_id == m.id && r.card_id.is_some()) {
                if !ids.contains(&r.frame_id.as_str()) {
                    ids.push(&r.frame_id);
                }
            }
            frames.push((&m.id, ids));
        }
        // A thread sits under the first screen it works on, when it hangs off the main thread or off nothing.
        let keys: Vec<(&str, &str)> = frames.iter().flat_map(|(m, ids)| ids.iter().map(|f| (*m, *f))).collect();
        let at: HashMap<(&str, &str), usize> = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        let mut works: HashMap<&str, BTreeSet<usize>> = HashMap::new();
        for (id, card) in &self.tree.cards {
            let picked = card.scope.sources.iter().filter_map(|s| at.get(&s.split_once('/')?));
            let drawn = card.scope.regions.iter().filter_map(|r| board.regions.get(r)).filter_map(|r| at.get(&(r.map_id.as_str(), r.frame_id.as_str())));
            works.entry(id).or_default().extend(picked.chain(drawn));
        }
        for r in board.regions.values() {
            if let (Some(card), Some(i)) = (r.card_id.as_deref(), at.get(&(r.map_id.as_str(), r.frame_id.as_str()))) {
                works.entry(card).or_default().insert(*i);
            }
        }
        let mut under: HashMap<usize, Vec<String>> = HashMap::new();
        let mut also: Vec<(usize, String)> = vec![];
        for id in order.iter().filter(|id| Some(id.as_str()) != main) {
            let parent = self.tree.cards[id].parent_id.as_deref();
            let free = parent.is_none_or(|p| Some(p) == main || !self.tree.cards.contains_key(p));
            for i in works.get(id.as_str()).into_iter().flatten() {
                if free && self.placed.insert(id.clone()) {
                    under.entry(*i).or_default().push(id.clone());
                } else if parent.and_then(|p| works.get(p)).is_none_or(|w| !w.contains(i)) {
                    also.push((*i, id.clone()));
                }
            }
        }
        let mut y = 0.;
        let mut feeds: HashMap<usize, usize> = HashMap::new();
        for (map, ids) in &frames {
            let slots: Vec<(usize, &str)> = ids.iter().map(|f| (at[&(*map, *f)], *f)).collect();
            let busy: HashSet<usize> = slots.iter().map(|s| s.0).filter(|i| under.contains_key(i) || also.iter().any(|(k, _)| k == i)).collect();
            let first: HashSet<usize> = slots.iter().map(|s| s.0).filter(|i| !busy.contains(i)).take(MAX_SCREENS.saturating_sub(busy.len())).collect();
            let all = expanded.contains(*map);
            let shown: Vec<(usize, &str)> = slots.into_iter().filter(|(i, _)| all || busy.contains(i) || first.contains(i)).collect();
            let source = main_node.or_else(|| self.tree.nodes.iter().position(|n| n.what == What::Map(map.to_string())));
            for (slot, frame) in &shown {
                if y == 0. {
                    self.label(SCREENS, 0., "Screens");
                }
                let threads = under.remove(slot).unwrap_or_default();
                let lead = threads.iter().find(|t| self.tree.cards[*t].closed.is_none()).or(threads.first()).cloned();
                let endpoints = frame_endpoints(board, map, frame);
                let questions = frame_questions(board, map, frame).len();
                let start = !busy.contains(slot) && main.is_some();
                let picture = board.maps[*map].items.get(*frame).is_some_and(|i| i.hash.is_some());
                let image_h = if picture { IMAGE_PAD + IMAGE_H } else { 0. };
                let mut h = PAD + LINE_H + image_h + if start || questions > 0 { FOOT_H } else if picture { IMAGE_PAD } else { PAD };
                let screen = self.add(screen_node(map, frame), What::Screen { map: map.to_string(), frame: frame.to_string(), questions, start, picture }, SCREENS, y, h);
                self.wire(source, screen, lead.as_deref());
                let mut feed = screen;
                if !endpoints.is_empty() {
                    if !self.tree.labels.iter().any(|l| l.2 == "APIs") {
                        self.label(APIS, y, "APIs");
                    }
                    let rows = endpoints.len().min(MAX_ENDPOINTS) + usize::from(endpoints.len() > MAX_ENDPOINTS);
                    let api_h = PAD + LINE_H + 8. + rows as f32 * ROW_H + 10.;
                    let api = self.add(api_node(map, frame), What::Api { map: map.to_string(), frame: frame.to_string(), endpoints }, APIS, y, api_h);
                    self.wire(Some(screen), api, lead.as_deref());
                    h = h.max(api_h);
                    feed = api;
                }
                feeds.insert(*slot, feed);
                if !threads.is_empty() && !self.tree.labels.iter().any(|l| l.2 == "Threads") {
                    self.label(THREADS, y, "Threads");
                }
                y += h.max(self.stack(&threads, THREADS, y, Some(feed))) + GAP_Y;
            }
            if shown.len() < ids.len() {
                let more = self.add(format!("node-more-{map}"), What::More { map: map.to_string(), count: ids.len() - shown.len() }, SCREENS, y, 42.);
                self.wire(source, more, None);
                y += 42. + GAP_Y;
            }
        }
        // Threads with no screen hang straight off the main thread.
        if let Some(main) = main {
            let rest: Vec<String> = self.kids.get(main).into_iter().flatten().filter(|k| !self.placed.contains(*k)).cloned().collect();
            if !rest.is_empty() {
                if y > 0. {
                    y += LABEL_H;
                }
                self.label(SCREENS, y, "Threads");
                y += self.stack(&rest, SCREENS, y, main_node) + GAP_Y;
            }
        }
        for (key, id) in also {
            let to = self.tree.nodes.iter().position(|n| n.id == thread_node(&id));
            if let (Some(&from), Some(to)) = (feeds.get(&key), to) {
                self.wire(Some(from), to, Some(&id));
            }
        }
        let main_h = main_node.map_or(0., |i| self.tree.nodes[i].h);
        left.max(main_h).max(y - GAP_Y).max(0.)
    }

    /// The sources of a root thread, beside it. The main thread also gets the project's. Returns their height.
    fn sources(&mut self, root: &str, top: f32) -> f32 {
        let board = self.board;
        let is_main = self.tree.main.as_deref().unwrap_or("") == root;
        let target = self.tree.nodes.iter().position(|n| n.id == thread_node(root));
        let mut out: Vec<(String, What)> = vec![];
        if is_main {
            out.extend(board.maps.values().map(|m| (format!("node-map-{}", m.id), What::Map(m.id.clone()))));
        }
        let mut items: Vec<_> = board.contexts.values().filter(|c| c.thread_card_id().map_or(is_main, |t| t == root)).collect();
        items.sort_by(|a, b| a.at().cmp(b.at()).then_with(|| a.id().cmp(b.id())));
        out.extend(items.into_iter().map(|c| (format!("node-source-{}", c.id()), What::Source(c.id().into()))));
        let mut y = top;
        for (id, what) in out {
            let h = 2. * PAD + LINE_H + 18.;
            let node = self.add(id, what, SOURCES, y, h);
            if let Some(target) = target {
                self.wire(Some(node), target, Some(root));
            }
            y += h + GAP_Y;
        }
        (y - GAP_Y - top).max(0.)
    }

    /// Threads under each other. Returns their height.
    fn stack(&mut self, ids: &[String], col: usize, top: f32, from: Option<usize>) -> f32 {
        let mut y = top;
        for id in ids {
            y += self.thread(id, col, y, from) + GAP_Y;
        }
        (y - GAP_Y - top).max(0.)
    }

    /// A thread with its children one column to the right. Returns the height of all of them.
    fn thread(&mut self, id: &str, col: usize, y: f32, from: Option<usize>) -> f32 {
        let node = self.thread_only(id, false, col, y);
        self.wire(from, node, Some(id));
        let kids: Vec<String> = self.kids.get(id).into_iter().flatten().filter(|k| !self.placed.contains(*k)).cloned().collect();
        self.tree.nodes[node].h.max(self.stack(&kids, col + 1, y, Some(node)))
    }

    fn thread_only(&mut self, id: &str, main: bool, col: usize, y: f32) -> usize {
        let card = &self.tree.cards[id];
        let inner = if col == MAIN { MAIN_W } else { NODE_W } - 2. * PAD;
        let latest = card.facts.as_ref().and_then(|f| f.latest.as_ref()).map(|l| l.text.trim());
        let text = latest.filter(|t| !main && !t.is_empty()).unwrap_or(card.goal.trim()).split_whitespace().collect::<Vec<_>>().join(" ");
        let title_lines = lines(&card.title, (inner - 26.) * 0.92, 13.5, 2);
        let text_lines = if text.is_empty() { 0 } else { lines(&text, inner, 12., if main { 3 } else { 2 }) };
        let pr = card.facts.as_ref().is_some_and(|f| f.pull_requests.iter().any(|p| p.state != PrState::Closed));
        let text_h = if text_lines > 0 { text_lines as f32 * 17. + 6. } else { 0. };
        let h = 2. * PAD + title_lines as f32 * LINE_H + text_h + 6. + LINE_H + if pr { 28. } else { 0. };
        self.add(thread_node(id), What::Thread { id: id.into(), main, text, title_lines, text_lines, pr }, col, y, h)
    }

    fn count_context(&mut self, order: &[String]) {
        let project = self.own.get("").copied().unwrap_or(0);
        for id in order {
            let (mut n, mut next) = (project, self.tree.cards.get(id));
            for _ in 0..self.tree.cards.len() {
                let Some(c) = next else { break };
                n += self.own.get(c.id.as_str()).copied().unwrap_or(0);
                next = c.parent_id.as_ref().and_then(|p| self.tree.cards.get(p));
            }
            self.tree.context.insert(id.clone(), n);
        }
    }
}
