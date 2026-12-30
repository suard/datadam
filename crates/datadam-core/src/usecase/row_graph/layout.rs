//! Where the blocks and lines go. Two trees grow from the starting block, one to
//! each side. All blocks have one width, and a height that follows from what is
//! in them, so nothing has to be measured.

use std::collections::HashMap;

use super::{Block, BlockId, Content, End, Link, Part, RowGraph, Side};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    /// Of every block.
    pub width: f32,
    pub header: f32,
    /// Of every part of a block, except a message.
    pub line: f32,
    pub message: f32,
    /// Below the last part.
    pub padding: f32,
    /// Between a block and those opened from it; the lines are drawn there.
    pub column_gap: f32,
    /// Between blocks above each other.
    pub row_gap: f32,
    /// Between lines that connect the same two blocks, so that the names on
    /// them fit under each other.
    pub lane: f32,
    /// Around the drawing.
    pub margin: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A Bézier curve: where it starts, two control points and where it ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve {
    pub from: Point,
    pub control: [Point; 2],
    pub to: Point,
    /// The middle of the curve, for the names of the columns.
    pub middle: Point,
}

impl Curve {
    /// A point on the curve, from 0 where it starts to 1 where it ends.
    pub fn at(&self, t: f32) -> Point {
        let mix = |a: f32, b: f32, c: f32, d: f32| {
            let s = 1.0 - t;
            s * s * s * a + 3.0 * s * s * t * b + 3.0 * s * t * t * c + t * t * t * d
        };
        let [b, c] = self.control;
        Point {
            x: mix(self.from.x, b.x, c.x, self.to.x),
            y: mix(self.from.y, b.y, c.y, self.to.y),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Of each of [`RowGraph::blocks`], in the same order.
    pub blocks: Vec<Rect>,
    /// Of each of [`RowGraph::links`], in the same order.
    pub links: Vec<Curve>,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }
}

impl Sizes {
    pub fn part(&self, part: Part) -> f32 {
        match part {
            Part::Message => self.message,
            _ => self.line,
        }
    }

    pub fn block(&self, block: &Block) -> f32 {
        let parts: f32 = block.parts().into_iter().map(|p| self.part(p)).sum();
        self.header + parts + self.padding
    }

    /// The middle of a line of a list, from the top of its block. The lines
    /// are the first parts below the header.
    fn line_middle(&self, line: usize) -> f32 {
        self.header + (line as f32 + 0.5) * self.line
    }
}

/// How far a block and everything beyond it reach, from the middle of the block.
#[derive(Clone, Copy, Default)]
struct Reach {
    up: f32,
    down: f32,
}

struct Tree<'a> {
    sizes: &'a Sizes,
    blocks: &'a [Block],
    children: HashMap<BlockId, Vec<usize>>,
    heights: Vec<f32>,
    reach: Vec<Reach>,
}

impl Tree<'_> {
    fn children(&self, i: usize, side: Side) -> Vec<usize> {
        let children = self.children.get(&self.blocks[i].id);
        let on_side = |c: &&usize| self.blocks[**c].side == side;
        let children = children.into_iter().flatten();
        children.filter(on_side).copied().collect()
    }

    /// The middle of each of `children` from the middle of their parent, which
    /// is halfway between the top of the first and the bottom of the last.
    fn middles(&self, children: &[usize]) -> Vec<f32> {
        let mut middles = Vec::new();
        let mut next = 0.0;
        for &child in children {
            let middle = next + self.reach[child].up;
            middles.push(middle);
            next = middle + self.reach[child].down + self.sizes.row_gap;
        }
        if let ([first, .., last], [top, .., bottom]) = (children, middles.as_slice()) {
            let top = top - self.heights[*first] / 2.0;
            let bottom = bottom + self.heights[*last] / 2.0;
            let center = (top + bottom) / 2.0;
            middles.iter_mut().for_each(|m| *m -= center);
        } else {
            middles.fill(0.0);
        }
        middles
    }

    fn find_reach(&mut self, i: usize) {
        let children = self.children(i, self.blocks[i].side);
        let middles = self.middles(&children);
        let half = self.heights[i] / 2.0;
        let mut reach = Reach {
            up: half,
            down: half,
        };
        for (&child, middle) in children.iter().zip(middles) {
            reach.up = reach.up.max(self.reach[child].up - middle);
            reach.down = reach.down.max(self.reach[child].down + middle);
        }
        self.reach[i] = reach;
    }

    fn place(&self, rects: &mut [Rect], i: usize, side: Side) {
        let children = self.children(i, side);
        let parent = rects[i];
        let step = self.sizes.width + self.sizes.column_gap;
        for (&child, middle) in children.iter().zip(self.middles(&children)) {
            let height = self.heights[child];
            rects[child] = Rect {
                x: parent.x + if side == Side::Left { -step } else { step },
                y: parent.center().y + middle - height / 2.0,
                width: self.sizes.width,
                height,
            };
        }
    }
}

/// Positions from numbers of lines only. The block with the tables without rows
/// is just a text, without a header: `text_height` says how high it is.
pub fn layout(graph: &RowGraph, sizes: &Sizes, text_height: impl Fn(&Block) -> f32) -> Layout {
    let blocks = graph.blocks();
    let mut children: HashMap<BlockId, Vec<usize>> = HashMap::new();
    for (i, block) in blocks.iter().enumerate() {
        if let Some(parent) = block.parent {
            children.entry(parent).or_default().push(i);
        }
    }
    let mut tree = Tree {
        sizes,
        blocks,
        children,
        heights: blocks
            .iter()
            .map(|block| match block.content {
                Content::Empty(_) => text_height(block),
                Content::Row(_) | Content::List(_) => sizes.block(block),
            })
            .collect(),
        reach: vec![Reach::default(); blocks.len()],
    };
    // A block comes after the one it was opened from.
    for i in (0..blocks.len()).rev() {
        tree.find_reach(i);
    }
    let mut rects = vec![Rect::default(); blocks.len()];
    for (i, block) in blocks.iter().enumerate() {
        if block.side == Side::Start {
            rects[i].width = sizes.width;
            rects[i].height = tree.heights[i];
            tree.place(&mut rects, i, Side::Left);
            tree.place(&mut rects, i, Side::Right);
        } else {
            tree.place(&mut rects, i, block.side);
        }
    }

    let left = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
    let top = rects.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
    for rect in &mut rects {
        rect.x += sizes.margin - left;
        rect.y += sizes.margin - top;
    }
    let right = rects.iter().map(Rect::right).fold(0.0, f32::max);
    let bottom = rects.iter().map(Rect::bottom).fold(0.0, f32::max);

    let place: HashMap<BlockId, Rect> = blocks.iter().map(|b| b.id).zip(rects.clone()).collect();
    let lanes = lanes(graph.links());
    let links = graph.links().iter().zip(lanes);
    let links: Vec<Curve> = links
        .map(|(link, lane)| curve(&place, link, lane, sizes))
        .collect();
    // A line within the last column goes around on the right, with its names.
    let names = |c: &Curve| c.middle.x + sizes.column_gap / 2.0;
    let around = links.iter().filter(|c| c.middle.x > right);
    let right = around.map(names).fold(right, f32::max);
    Layout {
        blocks: rects,
        links,
        width: right + sizes.margin,
        height: bottom + sizes.margin,
    }
}

/// The place of a line among those that connect the same two blocks.
#[derive(Clone, Copy)]
struct Lane {
    at: usize,
    of: usize,
}

impl Lane {
    /// How far it is below the middle of them all.
    fn below(&self, apart: f32) -> f32 {
        (self.at as f32 - (self.of as f32 - 1.0) / 2.0) * apart
    }
}

/// In the order of the names of the keys, whichever answer came first.
fn lanes(links: &[Link]) -> Vec<Lane> {
    let mut between: HashMap<(BlockId, BlockId), Vec<usize>> = HashMap::new();
    for (i, link) in links.iter().enumerate() {
        let (a, b) = (link.from.block, link.to.block);
        between.entry((a.min(b), a.max(b))).or_default().push(i);
    }
    let mut lanes = vec![Lane { at: 0, of: 1 }; links.len()];
    for mut same in between.into_values() {
        same.sort_by_key(|&i| (&links[i].columns, i));
        let of = same.len();
        for (at, i) in same.into_iter().enumerate() {
            lanes[i] = Lane { at, of };
        }
    }
    lanes
}

/// From the side of one block to the side of the other that faces it. Within a
/// column it goes out and back on the right.
fn curve(place: &HashMap<BlockId, Rect>, link: &Link, lane: Lane, sizes: &Sizes) -> Curve {
    let (from, to) = (link.from, link.to);
    let rect = |end: End| place.get(&end.block).copied().unwrap_or_default();
    let (a, b) = (rect(from), rect(to));
    // Many lines are closer together, to stay on the side of the block.
    let room = a.height.min(b.height) - sizes.lane;
    let apart = sizes.lane.min(room / (lane.of as f32 - 1.0).max(1.0));
    let y = |end: End, rect: Rect| match end.line {
        Some(line) => rect.y + sizes.line_middle(line),
        None => rect.center().y + lane.below(apart),
    };
    let (mut from_y, mut to_y) = (y(from, a), y(to, b));
    if from == to {
        // A row that refers to itself. Several of those are below each other,
        // each with most of its own part of the height: the names need that.
        let part = a.height / lane.of as f32;
        let middle = a.center().y + lane.below(part);
        let half = part * if lane.of == 1 { 0.25 } else { 0.42 };
        from_y = middle - half;
        to_y = middle + half;
    }
    let bend = sizes.column_gap / 2.0;
    // The start of the line, the end, and which way each of them leaves.
    let (from_x, to_x, out, back) = if a.right() <= b.x {
        (a.right(), b.x, bend, -bend)
    } else if b.right() <= a.x {
        (a.x, b.right(), -bend, bend)
    } else {
        (a.right(), b.right(), bend, bend)
    };
    let point = |x, y| Point { x, y };
    let (start, end) = (point(from_x, from_y), point(to_x, to_y));
    let control = [point(from_x + out, from_y), point(to_x + back, to_y)];
    let mut curve = Curve {
        from: start,
        control,
        to: end,
        middle: start,
    };
    curve.middle = curve.at(0.5);
    curve
}
