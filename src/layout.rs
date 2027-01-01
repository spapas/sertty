//! Pure geometry and layout state: pane trees, pane rectangles, tab strip.

use std::mem;

pub type PaneId = u64;

pub const DIVIDER_WIDTH: f32 = 1.0;
pub const MIN_RATIO: f32 = 0.08;
pub const MAX_RATIO: f32 = 0.92;
pub const TAB_BAR_HEIGHT: f32 = 34.0;
pub const TAB_PAD_X: f32 = 10.0;
pub const TAB_MAX_WIDTH: f32 = 190.0;
pub const TAB_CLOSE_ZONE: f32 = 22.0;
pub const TAB_PLUS_WIDTH: f32 = 34.0;
pub const TAB_FONT_SCALE: f32 = 0.84;
pub const SEARCH_BAR_HEIGHT: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    LeftRight,
    TopBottom,
}

#[derive(Clone, Debug)]
pub enum PaneNode {
    Leaf(PaneId),
    Split {
        axis: SplitAxis,
        ratio: f32,
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
}

impl PaneNode {
    pub fn leaf(id: PaneId) -> Self {
        Self::Leaf(id)
    }

    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Self::Leaf(leaf) => *leaf == id,
            Self::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { first, second, .. } => {
                first.collect_leaves(out);
                second.collect_leaves(out);
            }
        }
    }

    pub fn first_leaf(&self) -> PaneId {
        match self {
            Self::Leaf(id) => *id,
            Self::Split { first, .. } => first.first_leaf(),
        }
    }

    /// Split the leaf `target` in two, putting the new pane second.
    pub fn split_leaf(&mut self, target: PaneId, axis: SplitAxis, new_id: PaneId) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                let old = Self::Leaf(*id);
                *self = Self::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(old),
                    second: Box::new(Self::Leaf(new_id)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_leaf(target, axis, new_id) || second.split_leaf(target, axis, new_id)
            }
        }
    }

    /// Remove leaf `target`. `Ok(None)` means the tree became empty (it was the
    /// only leaf); `Err(self)` means `target` was not found.
    pub fn without_leaf(self, target: PaneId) -> Result<Option<PaneNode>, PaneNode> {
        match self {
            Self::Leaf(id) if id == target => Ok(None),
            Self::Leaf(id) => Err(Self::Leaf(id)),
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => match first.without_leaf(target) {
                Ok(None) => Ok(Some(*second)),
                Ok(Some(new_first)) => Ok(Some(Self::Split {
                    axis,
                    ratio,
                    first: Box::new(new_first),
                    second,
                })),
                Err(old_first) => match second.without_leaf(target) {
                    Ok(None) => Ok(Some(old_first)),
                    Ok(Some(new_second)) => Ok(Some(Self::Split {
                        axis,
                        ratio,
                        first: Box::new(old_first),
                        second: Box::new(new_second),
                    })),
                    Err(old_second) => Err(Self::Split {
                        axis,
                        ratio,
                        first: Box::new(old_first),
                        second: Box::new(old_second),
                    }),
                },
            },
        }
    }

    /// Replace the leaf's own node with `Leaf(first_leaf)`; used to take the root
    /// out of a tab while removing a leaf.
    pub fn take_root(root: &mut PaneNode) -> PaneNode {
        mem::replace(root, PaneNode::Leaf(u64::MAX))
    }

    /// Set the split ratio of the first split node found at `path`
    /// (`0` = first child, `1` = second child).
    pub fn set_ratio(&mut self, path: &[u8], ratio: f32) -> bool {
        let mut node = self;
        for &step in path {
            let PaneNode::Split { first, second, .. } = node else {
                return false;
            };
            node = if step == 0 { first } else { second };
        }
        match node {
            PaneNode::Split { ratio: current, .. } => {
                *current = ratio.clamp(MIN_RATIO, MAX_RATIO);
                true
            }
            PaneNode::Leaf(_) => false,
        }
    }

    /// Grow or shrink the pane `pane` one split boundary toward `dir`.
    /// Deeper splits win; otherwise the nearest ancestor split on that axis.
    pub fn resize_pane(&mut self, pane: PaneId, dir: Direction, delta: f32) -> bool {
        let PaneNode::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return false;
        };
        let in_first = first.contains(pane);
        let in_second = second.contains(pane);
        if !in_first && !in_second {
            return false;
        }
        let handled = if in_first {
            first.resize_pane(pane, dir, delta)
        } else {
            second.resize_pane(pane, dir, delta)
        };
        if handled {
            return true;
        }

        let axis_match = (*axis == SplitAxis::LeftRight
            && matches!(dir, Direction::Left | Direction::Right))
            || (*axis == SplitAxis::TopBottom && matches!(dir, Direction::Up | Direction::Down));
        if !axis_match {
            return false;
        }
        let positive = matches!(dir, Direction::Right | Direction::Down);
        if in_first && positive {
            *ratio = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
            return true;
        }
        if in_second && !positive {
            *ratio = (*ratio - delta).clamp(MIN_RATIO, MAX_RATIO);
            return true;
        }
        false
    }
}

/// Split `bounds` along `axis`; returns the two child rectangles and the divider.
pub fn split_rect(bounds: Rect, axis: SplitAxis, ratio: f32, divider: f32) -> (Rect, Rect, Rect) {
    let ratio = ratio.clamp(0.05, 0.95);
    match axis {
        SplitAxis::LeftRight => {
            let usable = (bounds.w - divider).max(0.0);
            let first_w = (usable * ratio).round().clamp(1.0, usable.max(1.0));
            let first = Rect::new(bounds.x, bounds.y, first_w, bounds.h);
            let second = Rect::new(
                bounds.x + first_w + divider,
                bounds.y,
                (usable - first_w).max(0.0),
                bounds.h,
            );
            let line = Rect::new(bounds.x + first_w, bounds.y, divider, bounds.h);
            (first, second, line)
        }
        SplitAxis::TopBottom => {
            let usable = (bounds.h - divider).max(0.0);
            let first_h = (usable * ratio).round().clamp(1.0, usable.max(1.0));
            let first = Rect::new(bounds.x, bounds.y, bounds.w, first_h);
            let second = Rect::new(
                bounds.x,
                bounds.y + first_h + divider,
                bounds.w,
                (usable - first_h).max(0.0),
            );
            let line = Rect::new(bounds.x, bounds.y + first_h, bounds.w, divider);
            (first, second, line)
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PaneRect {
    pub id: PaneId,
    pub rect: Rect,
}

/// A draggable split divider with the path of its split node and the node's full bounds.
#[derive(Clone, Debug)]
pub struct Divider {
    pub rect: Rect,
    pub axis: SplitAxis,
    pub bounds: Rect,
    pub path: Vec<u8>,
}

impl Divider {
    pub fn hit(&self, x: f32, y: f32, slop: f32) -> bool {
        let expanded = Rect::new(
            self.rect.x - slop,
            self.rect.y - slop,
            self.rect.w + slop * 2.0,
            self.rect.h + slop * 2.0,
        );
        expanded.contains(x, y)
    }

    /// Ratio for a drag at (x, y) within the split node's bounds.
    pub fn ratio_at(&self, x: f32, y: f32, divider: f32) -> f32 {
        let (pos, origin, size) = match self.axis {
            SplitAxis::LeftRight => (x, self.bounds.x, self.bounds.w),
            SplitAxis::TopBottom => (y, self.bounds.y, self.bounds.h),
        };
        let usable = (size - divider).max(1.0);
        ((pos - origin) / usable).clamp(MIN_RATIO, MAX_RATIO)
    }
}

pub fn layout_tree(
    root: &PaneNode,
    bounds: Rect,
    divider: f32,
    panes: &mut Vec<PaneRect>,
    dividers: &mut Vec<Divider>,
) {
    layout_node(root, bounds, divider, &mut Vec::new(), panes, dividers);
}

fn layout_node(
    node: &PaneNode,
    bounds: Rect,
    divider: f32,
    path: &mut Vec<u8>,
    panes: &mut Vec<PaneRect>,
    dividers: &mut Vec<Divider>,
) {
    match node {
        PaneNode::Leaf(id) => panes.push(PaneRect {
            id: *id,
            rect: bounds,
        }),
        PaneNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let (first_rect, second_rect, line) = split_rect(bounds, *axis, *ratio, divider);
            dividers.push(Divider {
                rect: line,
                axis: *axis,
                bounds,
                path: path.clone(),
            });
            path.push(0);
            layout_node(first, first_rect, divider, path, panes, dividers);
            path.pop();
            path.push(1);
            layout_node(second, second_rect, divider, path, panes, dividers);
            path.pop();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Pick the spatially nearest pane in `dir` from `current`.
/// Panes must sit beyond the corresponding edge; ties break by center alignment.
pub fn neighbor(panes: &[PaneRect], current: PaneId, dir: Direction) -> Option<PaneId> {
    let cur = panes.iter().find(|pane| pane.id == current)?.rect;
    let (cx, cy) = cur.center();
    const EDGE_EPS: f32 = 0.5;
    let mut best: Option<(f32, PaneId)> = None;

    for pane in panes {
        if pane.id == current {
            continue;
        }
        let rect = pane.rect;
        let (px, py) = rect.center();
        let (primary, secondary) = match dir {
            Direction::Left if rect.right() <= cur.x + EDGE_EPS => {
                (cur.x - rect.right(), (py - cy).abs())
            }
            Direction::Right if rect.x >= cur.right() - EDGE_EPS => {
                (rect.x - cur.right(), (py - cy).abs())
            }
            Direction::Up if rect.bottom() <= cur.y + EDGE_EPS => {
                (cur.y - rect.bottom(), (px - cx).abs())
            }
            Direction::Down if rect.y >= cur.bottom() - EDGE_EPS => {
                (rect.y - cur.bottom(), (px - cx).abs())
            }
            _ => continue,
        };
        let score = primary + secondary * 2.0;
        if best.is_none_or(|(best_score, _)| score < best_score) {
            best = Some((score, pane.id));
        }
    }

    best.map(|(_, id)| id)
}

#[derive(Clone, Debug)]
pub struct TabSlot {
    pub rect: Rect,
    pub close: Rect,
    pub label: Rect,
    pub max_chars: usize,
}

#[derive(Clone, Debug)]
pub struct ChromeLayout {
    pub bar: Rect,
    pub tabs: Vec<TabSlot>,
    pub plus: Rect,
    pub active: usize,
    pub scale: f32,
}

impl ChromeLayout {
    pub fn compute(
        window_w: f32,
        window_h: f32,
        titles: &[String],
        active: usize,
        scale: f32,
        char_w: f32,
    ) -> Self {
        let bar_h = (TAB_BAR_HEIGHT * scale).clamp(0.0, window_h);
        let bar = Rect::new(0.0, 0.0, window_w, bar_h);
        let count = titles.len();
        let plus_w = TAB_PLUS_WIDTH * scale;
        let usable = (window_w - plus_w).max(1.0);
        let slot_w = if count == 0 {
            0.0
        } else {
            (usable / count as f32).min(TAB_MAX_WIDTH * scale).max(1.0)
        };
        let pad = TAB_PAD_X * scale;
        let close_w = TAB_CLOSE_ZONE * scale;
        let char_w = char_w.max(1.0);

        let mut tabs = Vec::with_capacity(count);
        for index in 0..count {
            let x = index as f32 * slot_w;
            let rect = Rect::new(x, 0.0, slot_w, bar_h);
            let close = Rect::new(
                (rect.right() - pad - close_w).max(x),
                (bar_h - close_w) * 0.5,
                close_w,
                close_w,
            );
            let label_w = (close.x - (x + pad) - 2.0 * scale).max(1.0);
            let label = Rect::new(x + pad, 0.0, label_w, bar_h);
            let max_chars = ((label_w / char_w).floor() as usize).max(1);
            tabs.push(TabSlot {
                rect,
                close,
                label,
                max_chars,
            });
        }

        let plus = Rect::new((count as f32 * slot_w).min(window_w), 0.0, plus_w, bar_h);
        let active = active.min(count.saturating_sub(1));

        Self {
            bar,
            tabs,
            plus,
            active,
            scale,
        }
    }

    pub fn tab_at(&self, x: f32, y: f32) -> Option<usize> {
        self.tabs.iter().position(|slot| slot.rect.contains(x, y))
    }

    pub fn close_at(&self, x: f32, y: f32) -> Option<usize> {
        self.tabs.iter().position(|slot| slot.close.contains(x, y))
    }

    pub fn plus_hit(&self, x: f32, y: f32) -> bool {
        self.plus.contains(x, y)
    }
}

pub fn truncate_title(title: &str, max_chars: usize) -> String {
    let count = title.chars().count();
    if count <= max_chars {
        return title.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let mut out: String = title.chars().take(max_chars - 1).collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_removes_leaves() {
        let mut root = PaneNode::leaf(1);
        assert!(root.split_leaf(1, SplitAxis::LeftRight, 2));
        assert!(root.split_leaf(2, SplitAxis::TopBottom, 3));
        assert_eq!(root.leaves(), vec![1, 2, 3]);

        let root = root.without_leaf(3).expect("leaf exists");
        assert_eq!(root.as_ref().unwrap().leaves(), vec![1, 2]);
        let root = root.unwrap().without_leaf(1).expect("leaf exists");
        assert_eq!(root.as_ref().unwrap().leaves(), vec![2]);
        let empty = root.unwrap().without_leaf(2).expect("leaf exists");
        assert!(empty.is_none());
    }

    #[test]
    fn layout_splits_content_area() {
        let mut root = PaneNode::leaf(1);
        root.split_leaf(1, SplitAxis::LeftRight, 2);
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        layout_tree(
            &root,
            Rect::new(0.0, 34.0, 801.0, 600.0),
            1.0,
            &mut panes,
            &mut dividers,
        );
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].rect, Rect::new(0.0, 34.0, 400.0, 600.0));
        assert_eq!(panes[1].rect, Rect::new(401.0, 34.0, 400.0, 600.0));
        assert_eq!(dividers[0].rect, Rect::new(400.0, 34.0, 1.0, 600.0));
        assert_eq!(dividers[0].axis, SplitAxis::LeftRight);
        assert!(dividers[0].path.is_empty());
        assert_eq!(dividers[0].bounds, Rect::new(0.0, 34.0, 801.0, 600.0));
    }

    #[test]
    fn set_ratio_and_divider_drag() {
        let mut root = PaneNode::leaf(1);
        root.split_leaf(1, SplitAxis::LeftRight, 2);
        root.split_leaf(2, SplitAxis::TopBottom, 3);

        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        layout_tree(
            &root,
            Rect::new(0.0, 0.0, 801.0, 601.0),
            1.0,
            &mut panes,
            &mut dividers,
        );
        // Root divider is index 0, nested right-column divider path [1].
        assert_eq!(dividers[0].path, Vec::<u8>::new());
        assert_eq!(dividers[1].path, vec![1]);
        assert_eq!(dividers[1].axis, SplitAxis::TopBottom);

        assert!(root.set_ratio(&[1], 0.25));
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        layout_tree(
            &root,
            Rect::new(0.0, 0.0, 801.0, 601.0),
            1.0,
            &mut panes,
            &mut dividers,
        );
        assert_eq!(panes[1].rect.h, 150.0);
        assert_eq!(panes[2].rect.y, 151.0);
        assert_eq!(panes[2].rect.h, 450.0);

        let divider = &dividers[1];
        assert!(divider.hit(401.0 + 400.0, 152.0, 4.0));
        assert!(!divider.hit(100.0, 152.0, 4.0));
        let ratio = divider.ratio_at(700.0, 151.0 + 150.0, 1.0);
        assert!((ratio - 0.5).abs() < 0.01);
    }

    #[test]
    fn keyboard_resize_pane_moves_adjacent_boundary() {
        let mut root = PaneNode::leaf(1);
        root.split_leaf(1, SplitAxis::LeftRight, 2);
        root.split_leaf(2, SplitAxis::TopBottom, 3);

        // Pane 1 (left, first child) grows right -> root ratio increases.
        assert!(root.resize_pane(1, Direction::Right, 0.1));
        assert!(!root.resize_pane(1, Direction::Left, 0.1));
        // Pane 3 (bottom-right, second child of nested split) grows up -> ratio decreases.
        assert!(root.resize_pane(3, Direction::Up, 0.1));
        assert!(!root.resize_pane(3, Direction::Down, 0.1));
        // Pane 2 (top-right) grows right via root split? It is in second child,
        // direction Right cannot grow it inside the root; no deeper split -> false.
        assert!(!root.resize_pane(2, Direction::Right, 0.1));
    }

    #[test]
    fn neighbor_picks_directional_pane() {
        let mut root = PaneNode::leaf(1);
        root.split_leaf(1, SplitAxis::LeftRight, 2);
        root.split_leaf(2, SplitAxis::TopBottom, 3);
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        layout_tree(
            &root,
            Rect::new(0.0, 0.0, 801.0, 601.0),
            1.0,
            &mut panes,
            &mut dividers,
        );
        assert_eq!(neighbor(&panes, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&panes, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&panes, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&panes, 1, Direction::Up), None);
    }

    #[test]
    fn chrome_layout_fits_tabs_and_plus() {
        let titles = vec!["sertty".to_string(), "pwsh".to_string()];
        let layout = ChromeLayout::compute(1000.0, 640.0, &titles, 1, 1.0, 7.0);
        assert_eq!(layout.tabs.len(), 2);
        assert_eq!(layout.active, 1);
        assert!(layout.tabs[1].rect.x > layout.tabs[0].rect.x);
        assert!(layout.plus_hit(layout.plus.x + 1.0, 1.0));
        assert_eq!(layout.tab_at(layout.tabs[1].rect.x + 1.0, 5.0), Some(1));
        assert_eq!(
            layout.close_at(layout.tabs[0].close.x + 1.0, layout.tabs[0].close.y + 1.0),
            Some(0)
        );
    }

    #[test]
    fn title_truncation_adds_ellipsis() {
        assert_eq!(truncate_title("sertty", 10), "sertty");
        assert_eq!(truncate_title("sertty terminal", 8), "sertty…");
    }
}
