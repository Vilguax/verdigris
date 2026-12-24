use super::block::{BlockInput, BlockTest};
use super::item::{ItemInput, ItemTest};
use super::message::Message;
use super::numbers::Bounds;
use super::path::Path;
use super::position::{Coordinate, Coordinates, Turn};
use super::selector::Selector;
use crate::gamemode::GameMode;
use crate::nbtfile::Tag;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub tag: bool,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Holder {
    Everyone,
    Name(String),
    Chosen(Selector),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Flag(bool),
    Integer(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Text(String),
    Ticks(i32),
    Targets(Selector),
    Holder(Holder),
    Position(Coordinates),
    Rotation(Turn),
    Angle(Coordinate),
    Block(BlockInput),
    BlockTest(BlockTest),
    Item(ItemInput),
    ItemTest(ItemTest),
    Resource(Named),
    Component(Tag),
    Message(Message),
    Nbt(Tag),
    Path(Path),
    Eyes(bool),
    Axes([bool; 3]),
    Mode(GameMode),
    Slots(Vec<i32>),
    Whole(Bounds<i32>),
    Decimal(Bounds<f64>),
    Uuid(u128),
    Color(i32),
    Opaque(String),
}
