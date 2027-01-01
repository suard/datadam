//! The tab that draws a row and the rows related to it: its lookups, what a
//! click or a key does in it, and which part of the drawing is in view.

use std::collections::HashMap;

use datadam_core::usecase::row_graph::{
    Answer, Block, BlockId, Content, Layout, Lookup, LookupError, Part, Rect, RowGraph, Side,
    Status, Wanted, layout,
};

use super::*;
use crate::ui::row_graph::{SIZES, name_places, text_height};
use datadam_core::domain::TableRelations;

/// Kept free around what the keyboard moves to.
const REVEAL: f32 = 12.0;
/// A scroll bar covers this much at the edge.
const BAR: f32 = 12.0;
/// Longer keys are cut in the title of the tab.
const TITLE_CHARS: usize = 60;

/// Something in a block that a click or Enter does something with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// The block itself.
    Block,
    /// "Open table" in the header.
    OpenTable,
    Part(Part),
}

#[derive(Clone, Debug)]
pub enum RelationsMessage {
    /// The room the tab has for the drawing.
    Resized(iced::Size),
    /// The part in view starts here in the drawing. With `moved` as it was
    /// when that was drawn.
    Scrolled(u64, Point),
    Press(BlockId, Spot),
    /// Right-click on a value: of a column, or the nth one of a line.
    ValueMenu(BlockId, Part, usize),
}

pub struct RelationsTab {
    pub graph: RowGraph,
    pub layout: Layout,
    /// Where the name of the key is, for each line that has one.
    pub names: Vec<Option<Rect>>,
    /// The part of the drawing that is in view, in its own coordinates. It has
    /// no size before the first frame.
    pub view: Rect,
    /// What can be scrolled to: the drawing, and more where the view is beyond
    /// its edge. Without that a clicked block could not stay where it is.
    pub canvas: Rect,
    /// Goes up when the scrolling has to follow `view`.
    pub moved: u64,
    /// Where the keyboard is.
    pub focus: Option<(BlockId, Spot)>,
    /// The block that stays where it is on the screen: the last one clicked.
    anchor: BlockId,
    places: HashMap<BlockId, Rect>,
    /// Lookups that were not answered yet.
    out: Vec<Lookup>,
    /// [`App::settings_number`] when the row that it starts with was asked for.
    pub(super) loaded_with: u64,
}

impl RelationsTab {
    fn new(graph: RowGraph, loaded_with: u64) -> Self {
        let start = graph.blocks()[0].id;
        let mut tab = Self {
            layout: layout(&graph, &SIZES, text_height),
            names: Vec::new(),
            graph,
            view: Rect::default(),
            canvas: Rect::default(),
            moved: 0,
            focus: None,
            anchor: start,
            places: HashMap::new(),
            out: Vec::new(),
            loaded_with,
        };
        tab.place();
        tab.center_on(start);
        tab
    }

    pub fn is_loading(&self) -> bool {
        let mut blocks = self.graph.blocks().iter();
        blocks.any(|b| b.status == Status::Loading)
    }

    fn start(&self) -> BlockId {
        self.graph.blocks()[0].id
    }

    /// Works out the places again after a change. The anchor stays in place.
    fn place(&mut self) {
        self.layout = layout(&self.graph, &SIZES, text_height);
        // Whole points, or borders and text get blurred.
        for rect in &mut self.layout.blocks {
            rect.x = rect.x.round();
            rect.y = rect.y.round();
        }
        self.names = name_places(&self.graph, &self.layout);
        let ids = self.graph.blocks().iter().map(|b| b.id);
        let places = ids.zip(self.layout.blocks.iter().copied()).collect();
        let before = std::mem::replace(&mut self.places, places);
        if !self.places.contains_key(&self.anchor) {
            self.anchor = self.start();
        }
        if let (Some(old), Some(new)) = (before.get(&self.anchor), self.places.get(&self.anchor)) {
            self.view.x += new.x - old.x;
            self.view.y += new.y - old.y;
        }
        self.follow();
    }

    /// Makes room for the view, and lets the scrolling follow it.
    fn follow(&mut self) {
        let view = self.view;
        let wide = |bar| reach(view.x, view.width, self.layout.width, bar);
        let high = |bar| reach(view.y, view.height, self.layout.height, bar);
        // The bar of one direction takes room from the other.
        let bar = |(_, length): (f32, f32), view: f32| if length > view { BAR } else { 0.0 };
        let (x, width) = wide(bar(high(0.0), view.height));
        let (y, height) = high(bar((x, width), view.width));
        self.canvas = Rect {
            x,
            y,
            width,
            height,
        };
        self.moved += 1;
    }

    /// Around the same middle, which is the starting block at first.
    fn resize(&mut self, size: iced::Size) {
        let middle = self.view.center();
        self.view = Rect {
            x: (middle.x - size.width / 2.0).round(),
            y: (middle.y - size.height / 2.0).round(),
            width: size.width,
            height: size.height,
        };
        self.follow();
    }

    fn center_on(&mut self, block: BlockId) {
        if let Some(rect) = self.places.get(&block) {
            let middle = rect.center();
            self.view.x = (middle.x - self.view.width / 2.0).round();
            self.view.y = (middle.y - self.view.height / 2.0).round();
            self.follow();
        }
    }

    /// Goes to a block that is somewhere else in the drawing.
    fn show_block(&mut self, block: BlockId) {
        let (Some(rect), Some(shown)) = (self.places.get(&block), self.graph.block(block)) else {
            return;
        };
        self.anchor = block;
        self.focus = spots(shown).first().map(|spot| (block, *spot));
        let view = self.view;
        let inside = rect.x >= view.x
            && rect.y >= view.y
            && rect.right() <= view.right()
            && rect.bottom() <= view.bottom();
        if !inside {
            self.center_on(block);
        }
    }

    /// Scrolls as little as needed to have what the keyboard is at in view.
    fn reveal(&mut self) {
        let Some((block, spot)) = self.current() else {
            return;
        };
        let Some(rect) = self.spot_rect(block, spot) else {
            return;
        };
        let into = |at: f32, length: f32, start: f32, end: f32| {
            let (start, end) = (start - REVEAL, end + REVEAL);
            if start < at || end - start > length {
                start
            } else if end > at + length {
                end - length
            } else {
                at
            }
        };
        let (view, canvas) = (self.view, self.canvas);
        let (mut x, mut y) = (view.x, view.y);
        // Where everything is in view there is nothing to scroll.
        if canvas.width > view.width {
            x = into(x, view.width, rect.x, rect.right());
        }
        if canvas.height > view.height {
            y = into(y, view.height, rect.y, rect.bottom());
        }
        if (x, y) != (view.x, view.y) {
            (self.view.x, self.view.y) = (x.round(), y.round());
            self.follow();
        }
    }

    /// Where a spot is; for a block that fits in view, all of it.
    fn spot_rect(&self, block: BlockId, spot: Spot) -> Option<Rect> {
        let rect = *self.places.get(&block)?;
        let (top, height) = match spot {
            Spot::Block if rect.height + 2.0 * REVEAL <= self.view.height => (0.0, rect.height),
            Spot::Block | Spot::OpenTable => (0.0, SIZES.header),
            Spot::Part(part) => {
                let parts = self.graph.block(block)?.parts();
                let above = parts.iter().take_while(|p| **p != part);
                let above: f32 = above.map(|p| SIZES.part(*p)).sum();
                (SIZES.header + above, SIZES.part(part))
            }
        };
        Some(Rect {
            y: rect.y + top,
            height,
            ..rect
        })
    }

    /// Where the keyboard is. What it was at can be gone: the last thing in
    /// the block then, or the starting block.
    pub fn current(&self) -> Option<(BlockId, Spot)> {
        let (id, spot) = self.focus?;
        let Some(block) = self.graph.block(id) else {
            return Some((self.start(), Spot::Block));
        };
        let spots = spots(block);
        if spots.contains(&spot) {
            return Some((id, spot));
        }
        Some((id, *spots.last()?))
    }

    /// An arrow: up and down through a block and on to the next one in its
    /// column, left and right to another column.
    fn step(&mut self, key: key::Named) {
        let Some((id, spot)) = self.current() else {
            self.focus = Some((self.start(), Spot::Block));
            return;
        };
        let next = match key {
            key::Named::ArrowUp | key::Named::ArrowDown => {
                let down = key == key::Named::ArrowDown;
                let spots = self.graph.block(id).map(spots).unwrap_or_default();
                let at = spots.iter().position(|s| *s == spot).unwrap_or(0);
                let inside = if down {
                    spots.get(at + 1)
                } else {
                    at.checked_sub(1).and_then(|i| spots.get(i))
                };
                match inside {
                    Some(spot) => Some((id, *spot)),
                    None => self.above_or_below(id, down),
                }
            }
            key::Named::ArrowLeft => self.beside(id, spot, Side::Left),
            key::Named::ArrowRight => self.beside(id, spot, Side::Right),
            _ => None,
        };
        self.focus = next.or(Some((id, spot)));
    }

    fn above_or_below(&self, from: BlockId, down: bool) -> Option<(BlockId, Spot)> {
        let place = self.places.get(&from)?;
        let away = |rect: &Rect| {
            let distance = rect.y - place.y;
            if down { distance } else { -distance }
        };
        let column = self.graph.blocks().iter().filter_map(|b| {
            let rect = self.places.get(&b.id)?;
            (rect.x == place.x && away(rect) > 0.0).then(|| (b, away(rect)))
        });
        let (block, _) = column.min_by(|a, b| a.1.total_cmp(&b.1))?;
        let spots = spots(block);
        let spot = if down { spots.first() } else { spots.last() };
        spot.map(|spot| (block.id, *spot))
    }

    /// In the next column to that side: a block this one is connected with, if
    /// there is one, and of those the nearest.
    fn beside(&self, from: BlockId, spot: Spot, side: Side) -> Option<(BlockId, Spot)> {
        let place = self.spot_rect(from, spot)?;
        let away = |rect: &Rect| match side {
            Side::Left => place.x - rect.x,
            _ => rect.x - place.x,
        };
        let parent = self.graph.block(from)?.parent;
        let beside = self.graph.blocks().iter().filter_map(|b| {
            let rect = self.places.get(&b.id)?;
            let other = b.parent != Some(from) && parent != Some(b.id);
            let height = (rect.center().y - place.center().y).abs();
            (away(rect) > 0.0).then(|| (b, (away(rect), other, height)))
        });
        let (block, _) = beside.min_by(|(_, a), (_, b)| {
            let by_column = a.0.total_cmp(&b.0);
            by_column.then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2))
        })?;
        spots(block).first().map(|spot| (block.id, *spot))
    }

    fn value(&self, block: BlockId, part: Part, n: usize) -> Option<String> {
        let cell = match (&self.graph.block(block)?.content, part) {
            (Content::Row(row), Part::Field(i)) => row.field(i)?.cell,
            (Content::List(list), Part::Line(i)) => list.line(i).nth(n)?.1,
            _ => return None,
        };
        Some(cell.to_clipboard())
    }
}

/// What can be scrolled to in one direction, from where and how far: nothing
/// more than the view when all blocks are in it, up to the scroll bar. The
/// margin around them is only for a drawing that has to scroll anyway.
fn reach(view: f32, length: f32, drawing: f32, bar: f32) -> (f32, f32) {
    let end = view + length;
    // Places are rounded.
    let blocks = (SIZES.margin + 1.0, drawing - SIZES.margin - 1.0);
    if blocks.0 >= view && blocks.1 + bar <= end {
        return (view, length);
    }
    let start = view.min(0.0);
    (start, end.max(drawing) - start)
}

/// What the keyboard can go to in a block, from top to bottom. A list does
/// nothing by itself, so there it starts at the button.
pub fn spots(block: &Block) -> Vec<Spot> {
    let mut spots = match block.content {
        Content::Row(_) => vec![Spot::Block, Spot::OpenTable],
        Content::List(_) => vec![Spot::OpenTable],
        Content::Empty(_) => vec![Spot::Block],
    };
    let parts = block.parts().into_iter();
    let parts = parts.filter(|p| !matches!(p, Part::Field(_) | Part::Spinner | Part::Message));
    spots.extend(parts.map(Spot::Part));
    spots
}

fn failed(wanted: &Wanted, reason: &str) -> Answer {
    let error = LookupError::Failed(reason.into());
    match wanted {
        Wanted::Relations { .. } => Answer::Relations(Err(error)),
        Wanted::Row { .. } => Answer::Row(Err(error)),
        Wanted::Referring { .. } => Answer::Referring(Err(error)),
    }
}

impl App {
    fn relations_mut(&mut self, tab: TabId) -> Option<&mut RelationsTab> {
        match &mut self.tab_mut(tab)?.kind {
            TabKind::Relations(r) => Some(r),
            _ => None,
        }
    }

    /// Draws the relations of a row of a data tab, or goes to the tab that
    /// does so already.
    pub(super) fn show_relations(&mut self, tab: TabId, row: usize) {
        let Some(t) = self.tab(tab) else { return };
        let TabKind::Data(data) = &t.kind else { return };
        let Some(rs) = data.query.selected_result() else {
            return;
        };
        let Some(cells) = rs.rows.row(row) else {
            return;
        };
        let conn = t.conn;
        let loaded_with = data.query.loaded_with;
        let (database, table) = (&data.database, &data.table);
        let same = |t: &&Tab| {
            t.conn == conn
                && matches!(&t.kind, TabKind::Relations(r)
                    if r.loaded_with == loaded_with
                        && r.graph.starts_with(database, table, &rs.columns, cells))
        };
        if let Some(open) = self.tabs.iter().find(same).map(|t| t.id) {
            self.pane = ActivePane::Drawing;
            self.handle_action(Action::ActivateTab(open));
            return;
        }
        let (columns, cells) = (rs.columns.clone(), cells.to_vec());
        let graph = RowGraph::open(database.clone(), table.clone(), columns, cells);
        let title = graph.title().to_string();
        let relations = TabKind::Relations(Box::new(RelationsTab::new(graph, loaded_with)));
        self.fk_peek = None;
        let id = self.open_tab(conn, title, relations);
        self.pane = ActivePane::Drawing;
        self.relations_changed(id);
    }

    pub(super) fn relations_message(
        &mut self,
        tab: TabId,
        message: RelationsMessage,
    ) -> Task<Message> {
        let Some(relations) = self.relations_mut(tab) else {
            return Task::none();
        };
        match message {
            RelationsMessage::Resized(size) => relations.resize(size),
            // One of before the view was moved says nothing anymore: when the
            // window gets another size it comes together with that size.
            RelationsMessage::Scrolled(moved, at) if moved == relations.moved => {
                (relations.view.x, relations.view.y) = (at.x, at.y);
            }
            RelationsMessage::Scrolled(..) => {}
            RelationsMessage::Press(block, spot) => self.press_spot(tab, block, spot),
            RelationsMessage::ValueMenu(block, part, n) => {
                if let Some(value) = relations.value(block, part, n) {
                    return self.show_menu(Menu::Value(value));
                }
            }
        }
        Task::none()
    }

    fn press_spot(&mut self, tab: TabId, block: BlockId, spot: Spot) {
        let Some(relations) = self.relations_mut(tab) else {
            return;
        };
        relations.focus = Some((block, spot));
        relations.anchor = block;
        let graph = &mut relations.graph;
        match spot {
            Spot::Block => graph.toggle(block),
            Spot::OpenTable | Spot::Part(Part::OpenTable) => {
                return self.open_block_table(tab, block);
            }
            Spot::Part(Part::Line(line)) => {
                if let Some(there) = graph.toggle_line(block, line) {
                    relations.show_block(there);
                    return;
                }
            }
            Spot::Part(Part::Columns) => {
                if let Some(Content::Row(row)) = graph.block(block).map(|b| &b.content) {
                    let all = !row.shows_all();
                    graph.show_columns(block, all);
                }
            }
            Spot::Part(Part::ShowMore) => graph.show_more(block),
            Spot::Part(Part::Retry) => graph.retry(block),
            Spot::Part(Part::MoreRelations) => graph.more_relations(block),
            Spot::Part(Part::Field(_) | Part::Spinner | Part::Message) => {}
        }
        self.relations_changed(tab);
    }

    fn open_block_table(&mut self, tab: TabId, block: BlockId) {
        let Some(t) = self.tab(tab) else { return };
        let TabKind::Relations(relations) = &t.kind else {
            return;
        };
        let Some(block) = relations.graph.block(block) else {
            return;
        };
        let conn = t.conn;
        let filter = block.filter().map(|key| self.dialect(conn).key_filter(key));
        let (database, table) = (block.database.clone(), block.table.clone());
        self.open_data(conn, database, table, filter);
    }

    /// An arrow or Enter while the keyboard works in the drawing.
    pub(super) fn drawing_key(&mut self, key: key::Named) -> Task<Message> {
        let Some(tab) = self.active_tab else {
            return Task::none();
        };
        let Some(relations) = self.relations_mut(tab) else {
            return Task::none();
        };
        if key == key::Named::Enter {
            if let Some((block, spot)) = relations.current() {
                self.press_spot(tab, block, spot);
            }
        } else {
            relations.step(key);
        }
        if let Some(relations) = self.relations_mut(tab) {
            relations.reveal();
        }
        Task::none()
    }

    /// Forgets where the keyboard is in the drawing.
    pub(super) fn leave_drawing(&mut self) {
        if let Some(relations) = self.active_tab.and_then(|tab| self.relations_mut(tab)) {
            relations.focus = None;
        }
    }

    /// Starts the lookups the drawing wants, and draws it again.
    fn relations_changed(&mut self, tab: TabId) {
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return;
        };
        let round = self.conns.get(&conn).map_or(0, |state| state.round);
        loop {
            let Some(relations) = self.relations_mut(tab) else {
                return;
            };
            let lookups = relations.graph.next_lookups();
            if lookups.is_empty() {
                break;
            }
            for lookup in lookups {
                if let Some(known) = self.known_relations(conn, &lookup.wanted) {
                    if let Some(relations) = self.relations_mut(tab) {
                        let answer = Answer::Relations(Ok(known));
                        relations.graph.answer(lookup.id, answer);
                    }
                    continue;
                }
                if let Some(relations) = self.relations_mut(tab) {
                    relations.out.push(lookup.clone());
                }
                self.dispatch(
                    conn,
                    Request::RowLookup {
                        conn,
                        tab,
                        round,
                        lookup,
                    },
                );
            }
        }
        self.draw_relations(tab);
    }

    fn known_relations(&self, conn: ConnId, wanted: &Wanted) -> Option<TableRelations> {
        let Wanted::Relations { database, table } = wanted else {
            return None;
        };
        let known = &self.conns.get(&conn)?.relations;
        known.get(&(database.clone(), table.clone())).cloned()
    }

    fn draw_relations(&mut self, tab: TabId) {
        let hidden = self.active_tab != Some(tab);
        let Some(t) = self.tab_mut(tab) else { return };
        if let TabKind::Relations(relations) = &mut t.kind {
            relations.place();
            t.title = one_line(relations.graph.title(), TITLE_CHARS);
            t.unseen = hidden && !relations.is_loading();
        }
    }

    pub(super) fn row_lookup_answered(
        &mut self,
        conn: ConnId,
        tab: TabId,
        round: u64,
        lookup: Lookup,
        answer: Answer,
    ) {
        if let (Wanted::Relations { database, table }, Answer::Relations(Ok(found))) =
            (&lookup.wanted, &answer)
            && let Some(state) = self.conns.get_mut(&conn)
            && state.round == round
        {
            let name = (database.clone(), table.clone());
            state.relations.insert(name, found.clone());
        }
        // It can be closed by now.
        if let Some(relations) = self.relations_mut(tab) {
            relations.out.retain(|l| l.id != lookup.id);
            relations.graph.answer(lookup.id, answer);
            self.relations_changed(tab);
        }
    }

    /// There is no connection: fails what the drawings on it wait for, also
    /// what was not asked yet, as each of those would connect again.
    pub(super) fn fail_row_lookups(&mut self, conn: ConnId, reason: &str) {
        let tabs = self.tabs.iter().filter(|t| t.conn == conn);
        let tabs: Vec<TabId> = tabs.map(|t| t.id).collect();
        for tab in tabs {
            let Some(relations) = self.relations_mut(tab) else {
                continue;
            };
            let mut waiting = std::mem::take(&mut relations.out);
            waiting.extend(relations.graph.next_lookups());
            if waiting.is_empty() {
                continue;
            }
            while !waiting.is_empty() {
                for lookup in waiting {
                    let answer = failed(&lookup.wanted, reason);
                    relations.graph.answer(lookup.id, answer);
                }
                waiting = relations.graph.next_lookups();
            }
            self.draw_relations(tab);
        }
    }
}
