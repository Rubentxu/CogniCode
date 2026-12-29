#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(i32[@x], i32[@l]) -> i32{v: v == x + 1}
    requires x < l)]
pub fn inc_bounded(x: i32, l: i32) -> i32 {
    x + 1
}
#[flux::sig(fn(i32[@u], i32[@l]) -> i32{v: v == u + 1}
    requires 1 <= l && l <= 255)]
pub fn advance(used: i32, limit: i32) -> i32 {
    inc_bounded(used, limit)
}
