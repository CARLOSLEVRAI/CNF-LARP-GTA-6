#[cfg(all(windows, feature = "host"))]
#[path = "page_boundaries/dispatch.rs"]
mod dispatch;

#[path = "page_boundaries/dxil.rs"]
mod dxil;

#[path = "page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
