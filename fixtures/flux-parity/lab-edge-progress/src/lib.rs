#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(i32[@u], i32[@l]) -> i32{v: ((u < l && v == u + 1) || (u == l && v == u))}
    requires 1 <= l && l <= 255 && 0 <= u && u <= l)]
pub fn step(used: i32, limit: i32) -> i32 {
    if used <= limit { used + 1 } else { used }
}
