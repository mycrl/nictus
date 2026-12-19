//! Windows hardware interop for Nictus video components.
//!
//! [`Graphics`] owns the D3D11 device shared by capture, decoding, rendering,
//! conversion, and encoding. [`Texture`] is a producer-independent lease whose
//! concrete storage is implemented by the component that supplies it.

pub mod adapter;
pub mod d3d11;
pub(crate) mod texture;

pub use d3d11::{Graphics, GraphicsError};
pub use texture::{FrameBuffer, Texture, TextureFormat};
pub(crate) use texture::{TextureDesc, TextureStorage};
