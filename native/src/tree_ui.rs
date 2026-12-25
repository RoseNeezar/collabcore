//! The canvas: draws the tree of tree.rs with its wires, and takes the clicks, drags and drops on it.
use crate::app::*;
use crate::board::*;
use crate::nav_ui::Drawer;
use crate::screens::{ScreenFrame, status_color};
use crate::tree::{self, Edge, FOOT_H, IMAGE_H, IMAGE_PAD, LABEL_H, LINE_H, MAX_ENDPOINTS, NODE_W, Node, PAD, PORT_Y, ROW_H, Tree, What};
use crate::ui::*;
use crate::{context_flow, store, t3};
use gpui_kit::TestSupportExt;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The wires of threads nobody started, and of nodes with no thread.
const WIRE: u32 = 0x59627a;
const EDGE: u32 = 0x4b5366;
/// The part that several wires of one node share.
const TRUNK: u32 = 0x3a4152;
/// How far from its node a trunk runs, and how round it turns.
const TRUNK_X: f32 = 16.;
const BEND: f32 = 10.;
/// Under this zoom a node shows its title, status and image only.
const FAR: f32 = 0.55;
/// Below this zoom there is no room for words: a thread shows the shape of its status and a screen its picture.
const TINY: f32 = 0.3;
/// Space kept free around a fitted tree. The box sits at the bottom.
const FIT: Edges<f32> = Edges { top: 60., right: 28., bottom: 104., left: 28. };
const OFFSETS: &str = "tree-offsets.json";

/// How far each person moved a node on this machine: board id, node id, x and y.
type Offsets = BTreeMap<String, BTreeMap<String, [f32; 2]>>;

pub enum Gesture {
    Pan { last: Point<Pixels>, moved: bool },
    Node { id: String, start: Point<Pixels>, from: [f32; 2], moved: bool },
    /// A wire pulled out of a node's right port.
    Link { from: String, at: Point<Pixels> },
}

pub struct TreeUi {
    /// The tree as last painted.
    pub shown: Rc<Tree>,
    pub canvas: Rc<Cell<Bounds<Pixels>>>,
    pub pan: Point<f32>,
    pub zoom: f32,
    hand_moved: bool,
    /// The canvas made room for the drawer; it goes back when the drawer closes.
    nudged: bool,
    offsets: Offsets,
    /// Maps that show all their screens.
    pub expanded: HashSet<String>,
    /// The open right-click menu: its node (None on empty canvas) and where.
    pub menu: Option<(Option<String>, Point<Pixels>)>,
    /// The selected node when it is not a thread.
    pub picked: Option<String>,
    /// The person whose threads are lit.
    pub person: Option<String>,
    gesture: Option<Gesture>,
    /// A node to bring into view at the next paint.
    pub reveal: Option<String>,
    thumbs: HashMap<PathBuf, Option<PathBuf>>,
}

impl TreeUi {
    pub fn load(dir: &Path) -> Self {
        TreeUi {
            shown: Rc::default(),
            canvas: Rc::default(),
            pan: point(0., 0.),
            zoom: 1.,
            hand_moved: false,
            nudged: false,
            offsets: store::read(dir, OFFSETS),
            expanded: HashSet::new(),
            menu: None,
            picked: None,
            person: None,
            gesture: None,
            reveal: None,
            thumbs: HashMap::new(),
        }
    }

    /// Back to a fitted, untouched canvas, for another board.
    pub fn reset(&mut self) {
        let offsets = std::mem::take(&mut self.offsets);
        *self = TreeUi { offsets, canvas: self.canvas.clone(), ..TreeUi::load(Path::new("")) };
    }

    fn view(&self) -> Size<f32> {
        self.canvas.get().size.map(f32::from)
    }

    /// Frames the tree. Without `all`, text stays readable and a big tree runs off the right and the bottom.
    fn fit(&mut self, all: bool) {
        let Some((l, t, r, b)) = self.shown.extent() else { return };
        let (w, h) = (self.view().width - FIT.left - FIT.right, self.view().height - FIT.top - FIT.bottom);
        let zoom = (w / (r - l)).min(h / (b - t)).clamp(if all { 0.15 } else { 0.8 }, 1.);
        let spare = |room: f32, len: f32, part: f32| ((room - len * zoom) * part).max(0.);
        self.zoom = zoom;
        self.pan = point(FIT.left - l * zoom + spare(w, r - l, 0.5), FIT.top - t * zoom + spare(h, b - t, 0.3));
    }

    /// Moves the canvas as little as possible to show a whole node left of the open drawer.
    fn show(&mut self, id: &str, drawer: f32) {
        let Some(n) = self.shown.node(id) else { return };
        let z = self.zoom;
        let (x, y) = (n.x * z + self.pan.x, n.y * z + self.pan.y);
        let (right, bottom) = (self.view().width - drawer - FIT.right, self.view().height - FIT.bottom);
        let by = |at: f32, len: f32, low: f32, high: f32| if at < low || len > high - low { low - at } else { (high - at - len).min(0.) };
        let d = point(by(x, n.w * z, FIT.left, right), by(y, n.h * z, FIT.top, bottom));
        if d != point(0., 0.) {
            self.nudged = drawer > 0. && !self.hand_moved;
            self.hand_moved |= !self.nudged;
            self.pan = point(self.pan.x + d.x, self.pan.y + d.y);
        }
    }

    fn zoom_at(&mut self, pos: Point<Pixels>, factor: f32) {
        self.hand_moved = true;
        let p = (pos - self.canvas.get().origin).map(f32::from);
        let zoom = (self.zoom * factor).clamp(0.15, 2.);
        let k = zoom / self.zoom;
        self.pan = point(p.x - (p.x - self.pan.x) * k, p.y - (p.y - self.pan.y) * k);
        self.zoom = zoom;
    }

    fn node_at(&self, pos: Point<Pixels>) -> Option<&Node> {
        let p = (pos - self.canvas.get().origin).map(f32::from);
        let (x, y) = ((p.x - self.pan.x) / self.zoom, (p.y - self.pan.y) / self.zoom);
        self.shown.nodes.iter().rev().find(|n| x >= n.x && x <= n.x + n.w && y >= n.y && y <= n.y + n.h)
    }
}

/// A wire on the canvas: two points make a curve, more make a line with round corners.
struct Wire {
    points: Vec<Point<f32>>,
    dash: bool,
    color: Hsla,
}

impl Wire {
    fn paint(&self, zoom: f32, at: impl Fn(Point<f32>) -> Point<Pixels>, window: &mut Window) {
        let width = (1.75 * zoom).max(1.);
        let mut p = PathBuilder::stroke(px(width));
        if self.dash {
            p = p.dash_array(&[px(4. * width), px(3. * width)]);
        }
        let ends = &self.points;
        p.move_to(at(ends[0]));
        if let [a, b] = ends[..] {
            let bend = ((b.x - a.x).abs() * 0.5).max(20.);
            p.cubic_bezier_to(at(b), at(point(a.x + bend, a.y)), at(point(b.x - bend, b.y)));
        } else {
            for w in ends.windows(3) {
                let toward = |to: Point<f32>| {
                    let (dx, dy) = (to.x - w[1].x, to.y - w[1].y);
                    let k = (BEND / dx.hypot(dy).max(0.01)).min(1.);
                    point(w[1].x + dx * k, w[1].y + dy * k)
                };
                p.line_to(at(toward(w[0])));
                p.curve_to(at(toward(w[2])), at(w[1]));
            }
            p.line_to(at(ends[ends.len() - 1]));
        }
        if let Ok(p) = p.build() {
            window.paint_path(p, self.color);
        }
    }
}

/// The wires of a tree. Wires that leave one node, or that end at one node, share a quiet trunk: only the part that is a
/// wire's own has the colour of its thread.
fn route(tree: &Tree, look: impl Fn(&Edge) -> (bool, Hsla)) -> Vec<Wire> {
    let (mut outs, mut ins): (HashMap<usize, usize>, HashMap<usize, usize>) = Default::default();
    for e in &tree.edges {
        *outs.entry(e.from).or_default() += 1;
        *ins.entry(e.to).or_default() += 1;
    }
    let mut wires = vec![];
    // The longest trunk that goes up and down from each node.
    let mut trunks: HashMap<(usize, bool), Wire> = HashMap::new();
    for e in &tree.edges {
        let (from, to) = (&tree.nodes[e.from], &tree.nodes[e.to]);
        let (a, b) = (point(from.x + from.w, from.y + PORT_Y), point(to.x, to.y + PORT_Y));
        let (dash, color) = look(e);
        let (split, join) = (outs[&e.from] > 1, ins[&e.to] > 1);
        if !(split || join) || b.x - a.x < TRUNK_X + BEND {
            wires.push(Wire { points: vec![a, b], dash, color });
            continue;
        }
        let x = if split { a.x + TRUNK_X } else { b.x - TRUNK_X };
        let dy = b.y - a.y;
        let turn = point(x, b.y - dy.signum() * BEND.min(dy.abs()));
        let trunk = Wire { points: vec![a, point(x, a.y), turn], dash: false, color: c(TRUNK).opacity(if color.a < 0.3 { 0.4 } else { 1. }) };
        if split {
            let old = trunks.get(&(e.from, dy < 0.)).map_or(-1., |w| (w.points[2].y - a.y).abs());
            if (turn.y - a.y).abs() > old {
                trunks.insert((e.from, dy < 0.), trunk);
            }
        } else {
            wires.insert(0, trunk);
        }
        wires.push(Wire { points: if dy == 0. { vec![point(x, b.y), b] } else { vec![turn, point(x, b.y), b] }, dash, color });
    }
    trunks.into_values().chain(wires).collect()
}

/// "POST /quotes" in two parts; a name with no method keeps the whole line.
fn method_of(endpoint: &str) -> (&str, &str) {
    match endpoint.split_once(' ') {
        Some((m, path)) if m.len() <= 7 && m.chars().all(|c| c.is_ascii_uppercase()) => (m, path.trim()),
        _ => ("", endpoint),
    }
}

/// A small copy of a frame image in the shape of a screen node: a wide frame fills it from its top, a tall one fits in.
fn make_thumb(from: &Path, to: &Path) -> Option<()> {
    let img = image::ImageReader::open(from).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let (w, h) = ((NODE_W - 2. * IMAGE_PAD) as u32 * 3, IMAGE_H as u32 * 3);
    let cut = (img.width() as f32 * h as f32 / w as f32) as u32;
    let wide = img.height() as f32 <= img.width() as f32 * 1.2;
    let img = if wide && img.height() > cut { img.crop_imm(0, 0, img.width(), cut) } else { img };
    std::fs::create_dir_all(to.parent()?).ok()?;
    img.resize(w, h, image::imageops::FilterType::CatmullRom).save_with_format(to, image::ImageFormat::Png).ok()
}

impl CollabCore {
    fn board_key(&self) -> String {
        self.room.as_ref().map(|r| r.id.clone()).unwrap_or_default()
    }

    /// The layout with what this person moved.
    fn placed_tree(&self) -> Tree {
        let Some(b) = self.board.as_ref() else { return Tree::default() };
        let mut tree = tree::layout(b, &self.tree.expanded);
        if let Some(moved) = self.tree.offsets.get(&self.board_key()) {
            for n in &mut tree.nodes {
                if let Some([x, y]) = moved.get(&n.id) {
                    (n.x, n.y) = (n.x + x, n.y + y);
                }
            }
        }
        tree
    }

    /// The small picture of a frame, made once in the background.
    fn thumb(&mut self, f: &ScreenFrame, cx: &mut Context<Self>) -> Option<PathBuf> {
        let png = self.frame_png(f)?;
        if let Some(done) = self.tree.thumbs.get(&png) {
            return done.clone();
        }
        let name = png.strip_prefix(&self.cfg.data_dir).unwrap_or(&png).to_string_lossy().replace(['/', ':'], "-");
        let to = self.cfg.data_dir.join("thumbs").join(name);
        if to.exists() {
            self.tree.thumbs.insert(png, Some(to.clone()));
            return Some(to);
        }
        self.tree.thumbs.insert(png.clone(), None);
        let (from, out) = (png.clone(), to.clone());
        let task = cx.background_executor().spawn(async move { make_thumb(&from, &out) });
        cx.spawn(async move |this, cx| {
            let made = task.await.is_some();
            let _ = this.update(cx, |s, cx| {
                s.tree.thumbs.insert(png.clone(), Some(if made { to } else { png }));
                cx.notify();
            });
        })
        .detach();
        None
    }

    pub(crate) fn render_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_frame_images(cx);
        self.tree.shown = Rc::new(self.placed_tree());
        let tree = self.tree.shown.clone();
        self.tree.nudged &= self.nav.drawer.is_some();
        if !self.tree.hand_moved && !self.tree.nudged && self.tree.view().width > 0. {
            self.tree.fit(false);
        }
        if self.tree.view().width > 0.
            && let Some(id) = self.tree.reveal.take()
        {
            let drawer = self.drawer_width(window);
            self.tree.show(&id, drawer);
        }
        let (z, pan, view) = (self.tree.zoom, self.tree.pan, self.tree.view());
        let on_screen = |x: f32, y: f32, w: f32, h: f32| {
            let (x, y) = (x * z + pan.x, y * z + pan.y);
            x < view.width + 40. && y < view.height + 40. && x + w * z > -40. && y + h * z > -40.
        };
        let picked = self.picked_node();
        let lit = self.lit_nodes(&tree);
        let frames: HashMap<String, ScreenFrame> = self.screen_frames().into_iter().map(|f| (f.key(), f)).collect();
        let (has_in, has_out): (HashSet<usize>, HashSet<usize>) = tree.edges.iter().map(|e| (e.to, e.from)).unzip();
        let mut wires = route(&tree, |e| {
            let status = e.thread.as_ref().and_then(|t| tree.cards.get(t)).map(status_of);
            let color = match status {
                None | Some(Status::NotStarted) => WIRE,
                s => status_color(s),
            };
            let touched = picked.as_ref().is_some_and(|p| *p == tree.nodes[e.from].id || *p == tree.nodes[e.to].id);
            let dim = lit.as_ref().is_some_and(|l| !l.contains(&e.from) || !l.contains(&e.to));
            (status == Some(Status::Dropped), c(color).opacity(if dim { 0.15 } else if touched { 1. } else { 0.7 }))
        });
        wires.retain(|w| {
            let (x, y) = (w.points.iter().map(|p| p.x), w.points.iter().map(|p| p.y));
            let (l, t) = (x.clone().fold(f32::MAX, f32::min), y.clone().fold(f32::MAX, f32::min));
            on_screen(l, t, x.fold(f32::MIN, f32::max) - l, y.fold(f32::MIN, f32::max) - t)
        });
        if let Some(Gesture::Link { from, at }) = &self.tree.gesture
            && let Some(n) = tree.node(from)
        {
            let p = (*at - self.tree.canvas.get().origin).map(f32::from);
            wires.push(Wire { points: vec![point(n.x + n.w, n.y + PORT_Y), point((p.x - pan.x) / z, (p.y - pan.y) / z)], dash: true, color: c(TEXT) });
        }
        let bounds = self.tree.canvas.clone();
        let wire_layer = canvas(
            move |b, window, _| {
                if bounds.replace(b) != b {
                    window.refresh();
                }
            },
            move |b, _, window, _| {
                let at = |p: Point<f32>| b.origin + point(px(p.x * z + pan.x), px(p.y * z + pan.y));
                for w in &wires {
                    w.paint(z, at, window);
                }
            },
        )
        .absolute()
        .size_full();
        let labels = tree.labels.iter().filter(|(x, y, _)| z >= FAR && on_screen(*x, *y, 100., LABEL_H)).map(|(x, y, text)| {
            div().absolute().left(px(x * z + pan.x + 2.)).top(px(y * z + pan.y)).text_size(px(11.5 * z)).font_weight(FontWeight::MEDIUM).text_color(c(MUTED)).whitespace_nowrap().child(*text)
        });
        let order = tree.nodes.iter().enumerate().filter(|(_, n)| on_screen(n.x, n.y, n.w, n.h));
        let (last, first): (Vec<_>, Vec<_>) = order.partition(|(_, n)| picked.as_ref() == Some(&n.id));
        let mut nodes = vec![];
        for (i, n) in first.into_iter().chain(last) {
            let ports = (has_in.contains(&i), has_out.contains(&i));
            let dim = lit.as_ref().is_some_and(|l| !l.contains(&i));
            nodes.push(self.render_node(&tree, n, ports, picked.as_ref() == Some(&n.id), dim, &frames, cx));
        }
        div()
            .id("canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(c(GROUND))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e: &MouseDownEvent, window, cx| {
                // A click on the canvas ends typing, so Cmd+V pastes a link.
                window.blur(cx);
                s.tree.gesture = Some(Gesture::Pan { last: e.position, moved: false });
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|s, e: &MouseDownEvent, _, cx| {
                s.tree.menu = Some((None, e.position));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| s.tree_move(e.position, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|s, e: &MouseUpEvent, window, cx| s.tree_up(e.position, window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, e: &MouseUpEvent, window, cx| s.tree_up(e.position, window, cx)))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| s.tree_scroll(e, cx)))
            .on_pinch(cx.listener(|s, e: &PinchEvent, _, cx| {
                s.tree.zoom_at(e.position, 1. + e.delta);
                cx.notify();
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, window, cx| {
                let at = s.tree.node_at(window.mouse_position()).map(|n| n.id.clone());
                s.drop_files(paths.paths(), at.as_deref(), cx);
            }))
            .child(dots(z, pan))
            .child(wire_layer)
            .children(labels)
            .children(nodes)
            .test_support()
            .into_any_element()
    }

    /// "Fit" once the canvas moved, and "Tidy up" once a node did.
    pub(crate) fn render_tree_links(&self, cx: &mut Context<Self>) -> Option<Div> {
        let dragged = self.tree.offsets.get(&self.board_key()).is_some_and(|o| !o.is_empty());
        (dragged || self.tree.hand_moved).then(|| {
            div()
                .flex()
                .gap(px(14.))
                .child(link("fit", "Fit", cx.listener(|s, _, _, cx| s.fit_all(cx))))
                .when(dragged, |d| d.child(link("tidy-up", "Tidy up", cx.listener(|s, _, _, cx| s.tidy_up(cx)))))
        })
    }

    /// The node that is selected: the thread, or another node.
    pub fn picked_node(&self) -> Option<String> {
        self.selected.as_deref().map(tree::thread_node).or(self.tree.picked.clone())
    }

    /// The nodes that belong to the highlighted person: his threads and what feeds them.
    fn lit_nodes(&self, tree: &Tree) -> Option<HashSet<usize>> {
        let person = self.tree.person.as_deref()?;
        let his = |id: &str| tree.cards.get(id).is_some_and(|c| c.driver() == person);
        let mut lit: HashSet<usize> = tree.nodes.iter().enumerate().filter(|(_, n)| matches!(&n.what, What::Thread { id, .. } if his(id))).map(|(i, _)| i).collect();
        for e in tree.edges.iter().filter(|e| e.thread.as_deref().is_some_and(his)) {
            lit.extend([e.from, e.to]);
        }
        Some(lit)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_node(&mut self, tree: &Tree, n: &Node, ports: (bool, bool), picked: bool, dim: bool, frames: &HashMap<String, ScreenFrame>, cx: &mut Context<Self>) -> AnyElement {
        let z = self.tree.zoom;
        let s = |v: f32| px(v * z);
        let (down, menu, port) = (n.id.clone(), n.id.clone(), n.id.clone());
        let group = SharedString::from(n.id.clone());
        let target = matches!(&self.tree.gesture, Some(Gesture::Link { from, at }) if *from != n.id && matches!(n.what, What::Thread { .. }) && self.tree.node_at(*at).is_some_and(|x| x.id == n.id));
        let dot = |left: f32| div().absolute().left(s(left - 4.)).top(s(PORT_Y - 4.)).size(s(8.)).rounded_full().bg(c(EDGE)).border_1().border_color(c(GROUND));
        let body = self.node_body(tree, n, frames, cx);
        let more = matches!(n.what, What::More { .. });
        div()
            .id(ElementId::Name(n.id.clone().into()))
            .group(group.clone())
            .absolute()
            .left(px(n.x * z + self.tree.pan.x))
            .top(px(n.y * z + self.tree.pan.y))
            .w(s(n.w))
            .h(s(n.h))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(if picked || target { TEXT } else { LINE }))
            .when(picked, |d| d.shadow(ring(c(TEXT))))
            .when(!picked && !target, |d| d.hover(|h| h.border_color(c(EDGE)).bg(c(0x1f232b))))
            .rounded(s(10.))
            .when(dim, |d| d.opacity(0.3))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                window.blur(cx);
                let from = s.tree.offsets.get(&s.board_key()).and_then(|o| o.get(&down)).copied().unwrap_or_default();
                s.tree.gesture = Some(Gesture::Node { id: down.clone(), start: e.position, from, moved: false });
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                s.tree.menu = Some((Some(menu.clone()), e.position));
                cx.stop_propagation();
                cx.notify();
            }))
            .child(body)
            .when(ports.0, |d| d.child(dot(0.)))
            .when(!more, |d| {
                let p = dot(n.w).when(!ports.1, |p| p.opacity(0.).group_hover(group.clone(), |h| h.opacity(1.)));
                d.child(p).child(
                    div()
                        .id(ElementId::Name(format!("port-{}", n.id).into()))
                        .absolute()
                        .left(s(n.w - 8.))
                        .top(s(PORT_Y - 11.))
                        .w(s(20.))
                        .h(s(22.))
                        .cursor(CursorStyle::Crosshair)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            s.tree.gesture = Some(Gesture::Link { from: port.clone(), at: e.position });
                            cx.stop_propagation();
                        }))
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element()
    }

    fn node_body(&mut self, tree: &Tree, n: &Node, frames: &HashMap<String, ScreenFrame>, cx: &mut Context<Self>) -> Div {
        let z = self.tree.zoom;
        let s = |v: f32| px(v * z);
        if z < TINY {
            return match &n.what {
                What::Thread { id, .. } => {
                    let status = tree.cards.get(id).map(status_of);
                    div().size_full().flex().items_center().justify_center().children(status.map(|s| glyph(shape_of(s), 7., c(status_color(Some(s))))))
                }
                What::Screen { map, frame, .. } => {
                    let thumb = frames.get(&format!("{map}/{frame}")).cloned().and_then(|f| self.thumb(&f, cx));
                    div().size_full().p(px(2.)).children(thumb.map(|p| img(p).size_full().object_fit(ObjectFit::Contain)))
                }
                _ => div(),
            };
        }
        let far = z < FAR;
        let col = || div().size_full().flex().flex_col().overflow_hidden().line_height(s(LINE_H));
        // Far out a title is drawn bigger than its place in the layout, so it can still be read.
        let title = |mark: AnyElement, text: String, lines: usize| {
            let row = div().flex().flex_none();
            if far {
                return row.px(s(PAD)).pt(s(8.)).child(div().flex_1().min_w_0().line_clamp(if s(n.h) < px(38.) { 1 } else { lines }).text_ellipsis().text_size(px((17. * z).max(8.))).line_height(px((21. * z).max(10.))).child(text));
            }
            row.gap(s(8.)).px(s(PAD)).pt(s(PAD)).child(mark).child(div().flex_1().min_w_0().line_clamp(lines).text_ellipsis().text_size(s(13.5)).font_weight(FontWeight::SEMIBOLD).child(text))
        };
        let mark = |icon: IconName| div().flex().items_center().h(s(LINE_H)).child(Icon::new(icon).size(s(13.)).text_color(c(MUTED))).into_any_element();
        let small = |text: String| div().text_size(s(11.5)).text_color(c(MUTED)).child(text);
        match &n.what {
            What::Thread { id, main, text, title_lines, text_lines, pr } => {
                let Some(card) = tree.cards.get(id) else { return div() };
                let (status, mine) = (status_of(card), self.drives(card));
                let color = c(status_color(Some(status)));
                let who = avatar(self.member(card.driver()), 18. * z).into_any_element();
                let word = div()
                    .flex()
                    .items_center()
                    .gap(s(7.))
                    .text_size(if far { px((14. * z).max(8.)) } else { s(12.) })
                    .text_color(status_ink(status))
                    .child(glyph(shape_of(status), if far { (12. * z).max(6.) } else { 9. * z }, color))
                    .child(div().min_w_0().truncate().child(status_word(status, mine)));
                let head = title(who, card.title.clone(), if far { 2 } else { *title_lines });
                if far {
                    return col().child(head).child(div().px(s(PAD)).pt(s(6.)).child(word.line_height(px(10.))));
                }
                let (done, all) = if *main { tree.progress() } else { (0, 0) };
                let context = tree.context.get(id).copied().unwrap_or(0);
                col()
                    .child(head)
                    .when(*text_lines > 0, |d| {
                        d.child(div().flex_none().mx(s(PAD)).mt(s(6.)).text_size(s(12.)).line_height(s(17.)).text_color(c(MUTED)).line_clamp(*text_lines).text_ellipsis().child(text.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(s(8.))
                            .px(s(PAD))
                            .pt(s(6.))
                            .child(word)
                            .child(div().flex_1())
                            .when(all > 0, |d| d.child(small(format!("{done} of {all} done"))))
                            .when(context > 0 && !*main, |d| {
                                d.child(div().flex().items_center().gap(s(3.)).child(Icon::new(IconName::FileText).size(s(12.)).text_color(c(MUTED))).child(small(context.to_string())))
                            }),
                    )
                    .when(*pr, |d| d.children(pr_chip(card).map(|t| div().flex().px(s(PAD)).pt(s(8.)).child(chip(t, z).line_height(s(15.))))))
            }
            What::Screen { map, frame, questions, start, picture } => {
                let f = frames.get(&format!("{map}/{frame}"));
                let name = f.map_or("Screen".into(), |f| f.title.clone());
                let thumb = f.cloned().and_then(|f| self.thumb(&f, cx));
                let image = picture.then(|| {
                    div().flex_none().mx(s(IMAGE_PAD)).mt(s(IMAGE_PAD)).h(s(IMAGE_H)).rounded(s(6.)).bg(c(GROUND)).children(thumb.map(|p| img(p).size_full().rounded(s(6.)).object_fit(ObjectFit::Contain)))
                });
                let (m, fr) = (map.clone(), frame.clone());
                col().child(title(mark(IconName::Frame), name, 1)).children(image).when(!far && (*start || *questions > 0), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .h(s(FOOT_H))
                            .px(s(IMAGE_PAD))
                            .when(*questions > 0, |d| {
                                d.child(div().px(s(4.)).text_size(s(12.)).text_color(c(WARN)).child(format!("{questions} {}", if *questions == 1 { "question" } else { "questions" })))
                            })
                            .child(div().flex_1())
                            .when(*start, |d| {
                                d.child(
                                    div()
                                        .id(ElementId::Name(format!("start-{map}-{frame}").into()))
                                        .flex()
                                        .items_center()
                                        .h(s(22.))
                                        .px(s(10.))
                                        .rounded(s(6.))
                                        .bg(c(RAISED))
                                        .text_size(s(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .hover(|h| h.bg(c(TEXT)).text_color(c(GROUND)))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(move |s, _, _, cx| s.start_frame(&m, &fr, cx)))
                                        .child("Start")
                                        .test_support(),
                                )
                            }),
                    )
                })
            }
            What::Api { endpoints, .. } => {
                let count = format!("{} {}", endpoints.len(), if endpoints.len() == 1 { "endpoint" } else { "endpoints" });
                let mono = mono(cx);
                let rows = endpoints.iter().take(MAX_ENDPOINTS).map(|e| {
                    let (method, path) = method_of(e);
                    div()
                        .flex()
                        .items_center()
                        .h(s(ROW_H))
                        .font_family(mono.clone())
                        .text_size(s(11.))
                        .when(!method.is_empty(), |d| d.child(div().flex_none().w(s(48.)).child(method.to_string())))
                        .child(div().flex_1().min_w_0().truncate().text_color(c(MUTED)).child(path.to_string()))
                });
                col().child(title(mark(IconName::SquareTerminal), count, 1)).when(!far, |d| {
                    d.child(div().px(s(PAD)).pt(s(8.)).children(rows).when(endpoints.len() > MAX_ENDPOINTS, |d| d.child(small(format!("+ {} more", endpoints.len() - MAX_ENDPOINTS)).h(s(ROW_H)))))
                })
            }
            What::Source(id) => {
                let Some(item) = self.board.as_ref().and_then(|b| b.contexts.get(id)) else { return div() };
                let line = self.fresh_line(item);
                col().child(title(badge(item.badge(), 18. * z).into_any_element(), item.label().to_string(), 1)).when(!far, |d| d.child(div().px(s(PAD)).truncate().text_size(s(11.5)).text_color(c(MUTED)).child(line)))
            }
            What::Map(id) => {
                let Some(m) = self.board.as_ref().and_then(|b| b.maps.get(id)) else { return div() };
                let (letter, name) = (map_badge(m.source), m.title.clone());
                let (line, wrong) = self.map_line(id);
                col().child(title(badge(letter, 18. * z).into_any_element(), name, 1)).when(!far, |d| d.child(div().px(s(PAD)).truncate().text_size(s(11.5)).text_color(c(if wrong { WARN } else { MUTED })).child(line)))
            }
            What::More { count, .. } => div().size_full().flex().items_center().justify_center().text_size(if far { px((14. * z).max(8.)) } else { s(12.) }).text_color(c(MUTED)).whitespace_nowrap().child(format!("+ {count} more{}", if far { "" } else { " screens" })),
        }
    }

    fn tree_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (zoom, key) = (self.tree.zoom, self.board_key());
        let still = |d: Point<Pixels>, moved: bool| !moved && f32::from(d.x.abs() + d.y.abs()) < 4.;
        match &mut self.tree.gesture {
            Some(Gesture::Pan { last, moved }) => {
                let d = pos - *last;
                if still(d, *moved) {
                    return;
                }
                (*moved, *last) = (true, pos);
                self.tree.hand_moved = true;
                self.tree.pan = point(self.tree.pan.x + f32::from(d.x), self.tree.pan.y + f32::from(d.y));
            }
            Some(Gesture::Node { id, start, from, moved }) => {
                let d = pos - *start;
                if still(d, *moved) {
                    return;
                }
                *moved = true;
                let at = [from[0] + f32::from(d.x) / zoom, from[1] + f32::from(d.y) / zoom];
                self.tree.hand_moved = true;
                self.tree.offsets.entry(key).or_default().insert(id.clone(), at);
            }
            Some(Gesture::Link { at, .. }) => *at = pos,
            None => return,
        }
        cx.notify();
    }

    fn tree_up(&mut self, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match self.tree.gesture.take() {
            Some(Gesture::Pan { moved: false, .. }) => {
                self.tree.picked = None;
                self.tree.person = None;
                self.close_drawer(cx);
            }
            Some(Gesture::Node { id, moved: false, .. }) => self.click_node(&id, cx),
            Some(Gesture::Node { .. }) => self.save_offsets(),
            Some(Gesture::Link { from, .. }) => {
                let to = self.tree.node_at(pos).cloned();
                self.link_nodes(&from, to, window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn tree_scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let d = match e.delta {
            ScrollDelta::Pixels(p) => p.map(f32::from),
            ScrollDelta::Lines(l) => point(l.x * 20., l.y * 20.),
        };
        if e.modifiers.platform || e.modifiers.control {
            self.tree.zoom_at(e.position, (1. + d.y * 0.01).clamp(0.5, 1.5));
        } else {
            self.tree.hand_moved = true;
            self.tree.pan = point(self.tree.pan.x + d.x, self.tree.pan.y + d.y);
        }
        cx.notify();
    }

    fn save_offsets(&self) {
        let _ = store::write(&self.cfg.data_dir, OFFSETS, &self.tree.offsets);
    }

    fn fit_all(&mut self, cx: &mut Context<Self>) {
        self.tree.hand_moved = true;
        self.tree.fit(true);
        cx.notify();
    }

    fn tidy_up(&mut self, cx: &mut Context<Self>) {
        self.tree.offsets.remove(&self.board_key());
        self.save_offsets();
        self.tree.hand_moved = false;
        self.tree.menu = None;
        cx.notify();
    }

    /// Opens what a node stands for.
    fn click_node(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(what) = self.tree.shown.node(id).map(|n| n.what.clone()) else { return };
        match what {
            What::Thread { id, .. } => self.open_card(id, cx),
            What::Screen { map, frame, .. } | What::Api { map, frame, .. } => self.open_frame(map, frame, cx),
            What::Source(id) => self.open_drawer(Drawer::Source(id), cx),
            What::Map(id) => self.open_drawer(Drawer::Map(id), cx),
            What::More { map, .. } => {
                self.tree.expanded.insert(map);
                self.tree.hand_moved = true;
                cx.notify();
            }
        }
    }

    /// A wire was pulled from one node to another, or to empty canvas.
    fn link_nodes(&mut self, from: &str, to: Option<Node>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(what) = self.tree.shown.node(from).map(|n| n.what.clone()) else { return };
        let Some(to) = to else {
            match what {
                What::Thread { id, .. } => self.select(Some(id), cx),
                _ => self.tree.picked = Some(from.to_string()),
            }
            return self.focus_box(window, cx);
        };
        let What::Thread { id: target, .. } = to.what else { return };
        match what {
            What::Thread { id, .. } => self.move_under(&target, &id, cx),
            What::Screen { map, frame, .. } | What::Api { map, frame, .. } => self.link_frame(&map, &frame, &target, cx),
            What::Map(id) => {
                if !self.card(&target).is_some_and(|c| c.scope.sources.contains(&id)) {
                    self.toggle_scope(target, id, cx);
                }
            }
            What::Source(id) => self.link_source(&id, &target, cx),
            What::More { .. } => {}
        }
    }

    /// Puts a thread under another one.
    fn move_under(&mut self, id: &str, parent: &str, cx: &mut Context<Self>) {
        let (Some(card), Some(b)) = (self.card(id), self.board.as_ref()) else { return };
        if id == parent || card.parent_id.as_deref() == Some(parent) {
            return;
        }
        if context_flow::ancestors(b, parent).iter().any(|a| a.id == id) {
            return self.toast("That thread is already above this one", cx);
        }
        if !self.can_plan(&card) {
            return self.toast(format!("Only {} can move this thread", self.name_of(&card.owner_id)), cx);
        }
        self.patch_now(id, json!({ "parentId": parent, "updatedAt": t3::now_iso() }), cx);
    }

    fn link_source(&mut self, item: &str, card: &str, cx: &mut Context<Self>) {
        let Some(b) = self.board.as_ref() else { return };
        if context_flow::for_card(b, card).iter().any(|c| c.item.id() == item) {
            return self.toast("This thread already gets it", cx);
        }
        match b.contexts.get(item).cloned() {
            Some(ContextItem::Link { url, .. }) => self.paste_link(url, Some(card.to_string()), cx),
            _ => self.toast("Drop the file on that thread instead", cx),
        }
    }

    pub(crate) fn render_tree_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (node, at) = self.tree.menu.clone()?;
        let what = node.as_ref().and_then(|id| self.tree.shown.node(id)).map(|n| n.what.clone());
        let row = |id: &'static str, label: &'static str, run: Box<dyn Fn(&mut Self, &mut Context<Self>)>| {
            menu_item(id, label, false, cx.listener(move |s, _, _, cx| {
                s.tree.menu = None;
                run(s, cx);
                cx.notify();
            }))
        };
        let rows: Vec<AnyElement> = match what {
            None if node.is_some() => return None,
            None | Some(What::More { .. }) => vec![
                row("menu-fit", "Fit to window", Box::new(|s, cx| s.fit_all(cx))),
                row("menu-tidy", "Tidy up", Box::new(|s, cx| s.tidy_up(cx))),
            ],
            Some(What::Thread { id, .. }) => self.card_rows(&self.card(&id)?, "menu-", cx),
            Some(What::Screen { map, frame, start, .. }) => {
                let (m, f) = (map.clone(), frame.clone());
                let url = self.screen_frames().into_iter().find(|x| x.map_id == map && x.id == frame).map(|x| x.url).filter(|u| is_https_url(u));
                let mut rows = vec![row("menu-open", "Open", Box::new(move |s, cx| s.open_frame(m.clone(), f.clone(), cx)))];
                if start {
                    rows.push(row("menu-start", "Start", Box::new(move |s, cx| s.start_frame(&map, &frame, cx))));
                }
                rows.extend(url.map(|u| row("menu-figma", "Open in Figma", Box::new(move |s, cx| s.open_https(&u, cx)))));
                rows
            }
            Some(What::Api { map, frame, .. }) => vec![row("menu-open", "Open screen", Box::new(move |s, cx| s.open_frame(map.clone(), frame.clone(), cx)))],
            Some(What::Source(id)) => self.source_rows(&id, cx),
            Some(What::Map(id)) => self.map_rows(&id, cx),
        };
        Some(popup("tree-menu", at, rows, cx.listener(|s, _, _, cx| {
            s.tree.menu = None;
            cx.notify();
        })))
    }

    #[cfg(feature = "automation")]
    pub(crate) fn tree_json(&self) -> serde_json::Value {
        let t = &self.tree.shown;
        let node = |n: &Node| {
            let kind = match &n.what {
                What::Source(_) => "source",
                What::Map(_) => "map",
                What::Thread { main: true, .. } => "main",
                What::Thread { .. } => "thread",
                What::Screen { .. } => "screen",
                What::Api { .. } => "api",
                What::More { .. } => "more",
            };
            json!({ "id": n.id, "kind": kind, "rect": [n.x, n.y, n.w, n.h] })
        };
        json!({
            "nodes": t.nodes.iter().map(node).collect::<Vec<_>>(),
            "wires": t.edges.iter().map(|e| json!([t.nodes[e.from].id, t.nodes[e.to].id, e.thread])).collect::<Vec<_>>(),
            "main": t.main, "progress": t.progress(), "context": t.context, "picked": self.picked_node(), "person": self.tree.person,
        })
    }
}
