//! v3core: own Tetris battle AI core. Written from scratch (no Cold Clear code).
pub mod cfg;
pub mod piece;
pub mod board;
pub mod movegen;
pub mod movegen_fast;
pub mod rules;
pub mod game;
pub mod eval;
pub mod search;
pub mod features;
pub mod nn;
pub mod nnbot;
pub mod cceval;
pub mod ccsearch;
pub mod ren;
pub mod encode;
pub mod vnet;
