//! Platform-specific gateway exports.
//!
//! Native builds expose the stable C ABI implemented by `native`. WebAssembly
//! builds use the console adapter and are driven by the JavaScript event loop.

#[cfg(target_arch = "wasm32")]
pub mod console;

#[cfg(not(target_arch = "wasm32"))]
pub mod native;
