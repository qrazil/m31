//! Middle end: monomorphisation, lowering to IR, and the IR itself.

pub mod bounded;
pub mod classes;
pub mod facts;
pub mod flat;
pub mod hoist;
pub mod invert;
pub mod ir;
pub mod keeps;
pub mod kept;
pub mod locks;
pub mod loops;
pub mod lower;
pub mod map_loops;
pub mod mono;
pub mod ordered;
pub mod pieces;
pub mod probe;
pub mod promote;
pub mod prove;
pub mod reach;
pub mod stack;
pub mod stack_calls;
pub mod type_loops;
pub mod unswitch;
pub mod views;
pub mod world;
