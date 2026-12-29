#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(i32[@x]) -> i32{v: v >= 0 && v <= 10})]
pub fn clamp_nonneg(x: i32) -> i32 {
    if x < 0 { 0 } else { x }
}
