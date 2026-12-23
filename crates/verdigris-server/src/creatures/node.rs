use super::footing::Footing;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Node {
    pub(crate) at: [i32; 3],
    pub(crate) footing: Footing,
    pub(crate) malus: f32,
    pub(crate) closed: bool,
    pub(crate) from: Option<usize>,
    pub(crate) walked: f32,
    pub(crate) cost: f32,
    pub(crate) guess: f32,
    pub(crate) total: f32,
    pub(crate) rank: Option<usize>,
}

impl Node {
    pub(crate) fn new(at: [i32; 3]) -> Self {
        Node {
            at,
            footing: Footing::Blocked,
            malus: 0.0,
            closed: false,
            from: None,
            walked: 0.0,
            cost: 0.0,
            guess: 0.0,
            total: 0.0,
            rank: None,
        }
    }
}
