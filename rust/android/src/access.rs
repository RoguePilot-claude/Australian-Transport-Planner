//! TalkBack for the app's own screens. Slint draws every screen itself, and its Android
//! backend tells Android nothing about what's on them, so TalkBack found nothing to read. This
//! walks Slint's elements for the accessible roles and labels app.slint gives its buttons,
//! tabs, boxes and text, and writes them as a list ([encode]) that AccessBridge.java turns
//! into virtual views for TalkBack. A double tap or a scroll there comes back to [act].
//!
//! It has nothing Android-only in it, so the UI tests (rust/ui-test) run it on the screens too.

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use std::collections::HashSet;
use std::ops::ControlFlow;

/// Set as `accessible-id` on an overlay that covers the screen (a dialog): what's under it
/// isn't listed while it shows, as TalkBack would read it otherwise.
pub const MODAL: &str = "modal";
/// The accessible-id that marks a section's title as a heading.
pub const HEADING: &str = "heading";

/// Set as `accessible-id` on the map: TalkBack reads its buttons but not what's drawn on it.
pub const MAP: &str = "map";

/// One thing TalkBack can read or act on.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// What it is, for Android's class name: button, tab, combo, check, switch, edit, text,
    /// image, progress, list, or scroll (a scrolling part of the screen holding others).
    pub kind: &'static str,
    pub label: String,
    /// A box's choice or what's typed in it; for a scrolling part, "f" when it can scroll on
    /// and "b" when it can scroll back; empty for most.
    pub value: String,
    /// x, y, width and height in the window's logical pixels.
    pub rect: [f32; 4],
    /// Ticked or not, for a check box or switch.
    pub checked: Option<bool>,
    pub enabled: bool,
    /// The one picked of a set (Today, Tomorrow).
    pub selected: bool,
    /// A section's title (accessible-id "heading"), for TalkBack's moving by headings.
    pub heading: bool,
    /// A title that says the same as the box under it ("City" over the City box): kept in the
    /// list, so it doesn't come and go as the box scrolls into view, but TalkBack skips it.
    pub quiet: bool,
    /// The scroll node it's in, by its place in the list.
    pub parent: Option<usize>,
}

impl Node {
    fn acts(&self) -> bool {
        matches!(self.kind, "button" | "tab" | "combo" | "check" | "switch" | "edit")
    }
}

fn kind(role: AccessibleRole) -> Option<&'static str> {
    Some(match role {
        AccessibleRole::Button | AccessibleRole::RadioButton => "button",
        AccessibleRole::Tab => "tab",
        AccessibleRole::Combobox | AccessibleRole::Spinbox => "combo",
        AccessibleRole::Checkbox => "check",
        AccessibleRole::Switch => "switch",
        AccessibleRole::TextInput => "edit",
        AccessibleRole::Text => "text",
        AccessibleRole::Image => "image",
        AccessibleRole::ProgressIndicator | AccessibleRole::Slider => "progress",
        AccessibleRole::ListItem => "text",
        _ => return None,
    })
}

fn rect_of(e: &ElementHandle) -> [f32; 4] {
    let (p, s) = (e.absolute_position(), e.size());
    [p.x, p.y, s.width, s.height]
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

fn inside(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] >= b[0] - 0.5 && a[1] >= b[1] - 0.5 && a[0] + a[2] <= b[0] + b[2] + 0.5 && a[1] + a[3] <= b[1] + b[3] + 0.5
}

/// What tells one element from another across two walks of the same screen.
type Print = (String, String, [i32; 4]);

fn print(e: &ElementHandle) -> Print {
    let r = rect_of(e);
    (
        e.type_name().unwrap_or_default().to_string(),
        e.accessible_label().unwrap_or_default().to_string(),
        [r[0].round() as i32, r[1].round() as i32, r[2].round() as i32, r[3].round() as i32],
    )
}

/// Everything on screen TalkBack should know about, `width` by `height` logical pixels, in
/// reading order (top to bottom, then left to right; what's in a scrolling part follows it),
/// with the element each came from.
pub fn walk(root: &impl ElementRoot, width: f32, height: f32) -> (Vec<Node>, Vec<ElementHandle>) {
    let window = [0.0, 0.0, width, height];
    let mut all = Vec::new();
    root.root_element().visit_descendants(|e| {
        all.push(e);
        ControlFlow::<()>::Continue(())
    });
    let mut found: Vec<(Node, Option<ElementHandle>)> = Vec::new();
    // The scrolling parts so far: their place in `found` and what's inside them.
    let mut scrolls: Vec<(usize, HashSet<Print>)> = Vec::new();
    // What's drawn on the map, which TalkBack doesn't read.
    let mut hidden: Vec<HashSet<Print>> = Vec::new();
    // The name of the last text box, for its clear button.
    let mut last_box = String::new();
    for e in all {
        let ty = e.type_name().unwrap_or_default();
        if e.accessible_id().is_some_and(|id| id == MODAL) || ty.contains("PopupWindow") || e.bases().is_some_and(|mut b| b.any(|t| t.contains("PopupWindow"))) {
            // A dialog over the screen: only what's on it counts now.
            found.clear();
            scrolls.clear();
            continue;
        }
        if e.accessible_id().is_some_and(|id| id == MAP) {
            hidden.push(e.query_descendants().match_descendants().find_all().iter().map(print).collect());
            continue;
        }
        let r = rect_of(&e);
        if r[2] < 1.0 || r[3] < 1.0 || !overlaps(r, window) || e.computed_opacity() < 0.05 {
            continue;
        }
        let parent = scrolls.iter().rev().find(|(_, inner)| inner.contains(&print(&e))).map(|&(i, _)| i);
        if let Some(p) = parent {
            // Scrolled out of its part of the screen.
            if !overlaps(r, found[p].0.rect) {
                continue;
            }
        }
        if ty == "Flickable" {
            let inner: HashSet<Print> = e.query_descendants().match_descendants().find_all().iter().map(print).collect();
            // Whether there's more above or below what shows.
            let top = inner.iter().map(|p| p.2[1]).min().unwrap_or(0) as f32;
            let bottom = inner.iter().map(|p| p.2[1] + p.2[3]).max().unwrap_or(0) as f32;
            let mut value = String::new();
            if bottom > r[1] + r[3] + 2.0 {
                value.push('f');
            }
            if top < r[1] - 2.0 {
                value.push('b');
            }
            let node = Node { kind: "scroll", label: String::new(), value, rect: r, checked: None, enabled: true, selected: false, heading: false, quiet: false, parent };
            scrolls.push((found.len(), inner));
            found.push((node, Some(e)));
            continue;
        }
        // A text box's clear button (the ×) is a picture with no role or name of its own.
        if ty == "LineEditClearIcon" {
            let label = if last_box.is_empty() { "Clear".to_string() } else { format!("Clear {last_box}") };
            found.push((Node { kind: "button", label, value: String::new(), rect: r, checked: None, enabled: true, selected: false, heading: false, quiet: false, parent }, Some(e)));
            continue;
        }
        let Some(kind) = e.accessible_role().and_then(kind) else { continue };
        if matches!(kind, "text" | "image") && hidden.iter().any(|h| h.contains(&print(&e))) {
            continue;
        }
        let mut label = offset_words(&speakable(&e.accessible_label().unwrap_or_default()));
        let value = e.accessible_value().unwrap_or_default().trim().to_string();
        if kind == "edit" && label.is_empty() {
            // A box with no name of its own says what it's for, from its grey hint.
            label = match e.accessible_placeholder_text().unwrap_or_default().trim() {
                "HH:MM" => "Time, as four digits".to_string(),
                hint => speakable(hint),
            };
        }
        if label.is_empty() && value.is_empty() && kind != "edit" {
            continue;
        }
        if kind == "edit" {
            last_box = label.clone();
        }
        let checked = if matches!(kind, "check" | "switch") { e.accessible_checked() } else { None };
        let enabled = e.accessible_enabled().unwrap_or(true);
        let selected = e.accessible_item_selected().unwrap_or(false);
        let heading = kind == "text" && e.accessible_id().is_some_and(|id| id == HEADING);
        found.push((Node { kind, label, value, rect: r, checked, enabled, selected, heading, quiet: false, parent }, Some(e)));
    }
    tidy(&mut found);
    order(found)
}

/// The words of a label TalkBack can say: symbols ("⇅", "☆", "›") left out.
pub fn speakable(label: &str) -> String {
    let kept: String = label
        .chars()
        .map(|c| match c {
            '·' => ',',
            c if c.is_alphanumeric() || c.is_whitespace() || ".,:;'\"!?()-/&+%$@#°–—’".contains(c) => c,
            _ => ' ',
        })
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",").trim_matches(',').trim().to_string()
}

/// A live delay printed as a bare number ("+3", "-8", "+0"), in words: TalkBack would say
/// "minus eight". Each comma-separated part of a label that is one is changed.
pub fn offset_words(label: &str) -> String {
    let words = |part: &str| -> Option<String> {
        let (sign, digits) = part.split_at(part.find(|c: char| c.is_ascii_digit())?);
        if !matches!(sign, "+" | "-") || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u32 = digits.parse().ok()?;
        Some(match (sign, n) {
            (_, 0) => "on time".to_string(),
            ("+", 1) => "1 min late".to_string(),
            ("+", n) => format!("{n} min late"),
            (_, 1) => "1 min early".to_string(),
            (_, n) => format!("{n} min early"),
        })
    };
    label.split(", ").map(|p| words(p.trim()).unwrap_or_else(|| p.to_string())).collect::<Vec<_>>().join(", ")
}

/// Writing inside a button (or tab, box…) is read as part of it, so it goes, and so does a
/// title just above a box that says the same as the box ("City" over the City box); a text
/// box with no label of its own takes the writing just above it ("From"), which goes too.
fn tidy(found: &mut Vec<(Node, Option<ElementHandle>)>) {
    let mut gone = vec![false; found.len()];
    let mut quiet = Vec::new();
    for i in 0..found.len() {
        let n = &found[i].0;
        if n.kind != "text" {
            continue;
        }
        let said = |a: &Node| {
            let (t, l) = (n.label.to_lowercase(), a.label.to_lowercase());
            l == t || l.starts_with(&format!("{t},"))
        };
        let in_it = |a: &Node| inside(n.rect, a.rect);
        let over_it = |a: &Node| {
            let gap = a.rect[1] - (n.rect[1] + n.rect[3]);
            (-1.0..40.0).contains(&gap)
        };
        if found.iter().any(|(a, _)| a.acts() && !a.label.is_empty() && in_it(a)) {
            gone[i] = true;
        }
        if found.iter().any(|(a, _)| a.acts() && !a.label.is_empty() && over_it(a) && said(a)) {
            quiet.push(i);
        }
        // A row read as one ("Frankston, 4 min, 08:12, platform 2") has its parts read in it.
        let bigger = |a: &Node| a.rect[2] * a.rect[3] > n.rect[2] * n.rect[3] + 1.0;
        if found.iter().any(|(a, _)| a.kind == "text" && !a.label.is_empty() && bigger(a) && in_it(a)) {
            gone[i] = true;
        }
    }
    for i in 0..found.len() {
        if found[i].0.kind != "edit" || !found[i].0.label.is_empty() {
            continue;
        }
        let r = found[i].0.rect;
        let above = (0..found.len())
            .filter(|&j| !gone[j] && found[j].0.kind == "text" && found[j].0.parent == found[i].0.parent)
            .filter(|&j| {
                let t = found[j].0.rect;
                let gap = r[1] - (t[1] + t[3]);
                (-1.0..30.0).contains(&gap) && t[0] < r[0] + r[2] && r[0] < t[0] + t[2]
            })
            .min_by(|&a, &b| (r[1] - found[a].0.rect[1]).total_cmp(&(r[1] - found[b].0.rect[1])));
        if let Some(j) = above {
            found[i].0.label = found[j].0.label.clone();
            gone[j] = true;
        }
    }
    for i in quiet {
        found[i].0.quiet = true;
    }
    // Remove from the end, numbering the parents again for what's left.
    let mut new_index = vec![None; found.len()];
    let mut kept = 0;
    for i in 0..found.len() {
        if !gone[i] {
            new_index[i] = Some(kept);
            kept += 1;
        }
    }
    let old = std::mem::take(found);
    for (i, (mut n, e)) in old.into_iter().enumerate() {
        if gone[i] {
            continue;
        }
        n.parent = n.parent.and_then(|p| new_index[p]);
        found.push((n, e));
    }
}

/// Puts the nodes in reading order, each scrolling part's nodes right after it, drops empty
/// scrolling parts, and numbers the parents again.
fn order(found: Vec<(Node, Option<ElementHandle>)>) -> (Vec<Node>, Vec<ElementHandle>) {
    let kids = |p: Option<usize>| {
        // The order app.slint has them in (which reads as a page does, column by column on the
        // map), with the tabs first: a long page (Pinned, Settings) would otherwise take a
        // hundred swipes to reach them.
        let mut k: Vec<usize> = (0..found.len()).filter(|&i| found[i].0.parent == p).collect();
        k.sort_by_key(|&i| found[i].0.kind != "tab");
        k
    };
    fn has_any(found: &[(Node, Option<ElementHandle>)], i: usize) -> bool {
        found.iter().enumerate().any(|(j, (n, _))| n.parent == Some(i) && (n.kind != "scroll" || has_any(found, j)))
    }
    fn emit(
        found: &[(Node, Option<ElementHandle>)],
        kids: &dyn Fn(Option<usize>) -> Vec<usize>,
        from: Option<usize>,
        new_parent: Option<usize>,
        out: &mut Vec<(Node, ElementHandle)>,
    ) {
        for i in kids(from) {
            if found[i].0.kind == "scroll" && !has_any(found, i) {
                continue;
            }
            let mut n = found[i].0.clone();
            n.parent = new_parent;
            let at = out.len();
            out.push((n, found[i].1.clone().expect("every node has its element")));
            if found[i].0.kind == "scroll" {
                emit(found, kids, Some(i), Some(at), out);
            }
        }
    }
    let mut out: Vec<(Node, ElementHandle)> = Vec::new();
    emit(&found, &kids, None, None, &mut out);
    out.into_iter().unzip()
}

/// The list for AccessBridge.java: a first line `ATP-A11Y <generation>`, then a line for each
/// node with its kind, label, value, x, y, width and height in the phone's pixels (`scale` to
/// a logical pixel), checked (-1 not a check box, 0, 1), enabled (0, 1), parent (-1 none)
/// selected (0, 1), quiet (0, 1) and heading (0, 1), split by tabs.
pub fn encode(generation: u64, nodes: &[Node], scale: f32) -> String {
    encode_scrolled(generation, nodes, scale, None)
}

/// [encode], saying which scrolling part just scrolled (`scrolled=<index>` on the first
/// line), so TalkBack can carry on into what's come into view.
pub fn encode_scrolled(generation: u64, nodes: &[Node], scale: f32, scrolled: Option<usize>) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut out = match scrolled {
        Some(i) => format!("ATP-A11Y {generation} scrolled={i}\n"),
        None => format!("ATP-A11Y {generation}\n"),
    };
    for n in nodes {
        let px = |v: f32| (v * scale).round() as i32;
        out += &format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            n.kind,
            clean(&n.label),
            clean(&n.value),
            px(n.rect[0]),
            px(n.rect[1]),
            px(n.rect[2]),
            px(n.rect[3]),
            n.checked.map(|c| c as i32).unwrap_or(-1),
            n.enabled as i32,
            n.parent.map(|p| p as i32).unwrap_or(-1),
            n.selected as i32,
            n.quiet as i32,
            n.heading as i32,
        );
    }
    out
}

/// What TalkBack asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// A double tap: a tap at the middle of the element.
    Click,
    /// Scroll a scrolling part on by most of its height, or back.
    Forward,
    Backward,
    /// Scroll a scrolling part to its top or its end: TalkBack has come into it from above
    /// or below.
    Top,
    End,
}

impl Action {
    #[allow(dead_code)] // used on Android
    pub fn from_code(code: i32) -> Option<Action> {
        match code {
            0 => Some(Action::Click),
            1 => Some(Action::Forward),
            2 => Some(Action::Backward),
            3 => Some(Action::Top),
            4 => Some(Action::End),
            _ => None,
        }
    }
}

/// Does `action` on `e`, in `window`.
pub fn act(window: &slint::Window, e: &ElementHandle, action: Action) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let r = rect_of(e);
    match action {
        Action::Click => {
            let position = slint::LogicalPosition::new(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
            let button = PointerEventButton::Left;
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            window.dispatch_event(WindowEvent::PointerExited);
        }
        Action::Forward => e.scroll(0.0, -r[3] * 0.8),
        Action::Backward => e.scroll(0.0, r[3] * 0.8),
        Action::Top => e.scroll(0.0, 1.0e6),
        Action::End => e.scroll(0.0, -1.0e6),
    }
}

/// The elements matching `label` and `kind` in `nodes`, for tests.
#[allow(dead_code)] // for the UI tests
pub fn find<'a>(nodes: &'a [Node], kind: &str, label: &str) -> Option<&'a Node> {
    nodes.iter().find(|n| n.kind == kind && n.label == label)
}
