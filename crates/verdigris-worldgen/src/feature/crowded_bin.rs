const NONE: usize = usize::MAX;
const LEFT: usize = 0;
const RIGHT: usize = 1;

#[derive(Clone, Copy, Debug)]
struct Cell {
    node: u32,
    hash: i32,
    parent: usize,
    sides: [usize; 2],
    red: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct CrowdedBin {
    pub(crate) bucket: usize,
    cells: Vec<Cell>,
    root: usize,
}

impl CrowdedBin {
    pub(crate) fn new(bucket: usize) -> Self {
        Self {
            bucket,
            cells: Vec::new(),
            root: NONE,
        }
    }

    pub(crate) fn root(&self) -> Option<u32> {
        self.cells.get(self.root).map(|c| c.node)
    }

    pub(crate) fn insert(&mut self, node: u32, hash: u32) -> Option<u32> {
        let hash = hash as i32;
        let (mut parent, mut side, mut at) = (NONE, LEFT, self.root);
        while let Some(cell) = self.cells.get(at) {
            side = if cell.hash < hash { RIGHT } else { LEFT };
            parent = at;
            at = cell.sides[side];
        }
        let added = self.cells.len();
        self.cells.push(Cell {
            node,
            hash,
            parent,
            sides: [NONE; 2],
            red: true,
        });
        let above = self.cells.get_mut(parent).map(|p| {
            p.sides[side] = added;
            p.node
        });
        if above.is_none() {
            self.root = added;
        }
        self.rebalance(added);
        above
    }

    fn is_red(&self, at: usize) -> bool {
        self.cells.get(at).is_some_and(|c| c.red)
    }

    fn side_of(&self, at: usize) -> usize {
        let parent = self.cells[at].parent;
        usize::from(self.cells[parent].sides[RIGHT] == at)
    }

    fn rebalance(&mut self, mut at: usize) {
        while self.is_red(self.cells[at].parent) {
            let parent = self.cells[at].parent;
            let above = self.cells[parent].parent;
            let side = self.side_of(parent);
            let uncle = self.cells[above].sides[1 - side];
            if self.is_red(uncle) {
                self.cells[parent].red = false;
                self.cells[uncle].red = false;
                self.cells[above].red = true;
                at = above;
                continue;
            }
            let top = if self.side_of(at) == side {
                parent
            } else {
                self.lift(at);
                at
            };
            self.cells[top].red = false;
            self.cells[above].red = true;
            self.lift(top);
            break;
        }
        self.cells[self.root].red = false;
    }

    fn lift(&mut self, at: usize) {
        let side = self.side_of(at);
        let parent = self.cells[at].parent;
        let above = self.cells[parent].parent;
        let moved = self.cells[at].sides[1 - side];
        if above == NONE {
            self.root = at;
        } else {
            let place = self.side_of(parent);
            self.cells[above].sides[place] = at;
        }
        self.cells[at].parent = above;
        self.cells[at].sides[1 - side] = parent;
        self.cells[parent].parent = at;
        self.cells[parent].sides[side] = moved;
        if let Some(child) = self.cells.get_mut(moved) {
            child.parent = parent;
        }
    }
}
