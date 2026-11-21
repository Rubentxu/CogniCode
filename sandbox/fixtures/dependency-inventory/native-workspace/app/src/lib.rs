//! The member of the native fixture: it declares the dependencies the
//! native resolution is compared against, and it says nothing else.

pub fn app() -> usize {
    *once_cell::sync::Lazy::new(|| 0usize)
}
