// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

mod abi;
mod plan;
mod primitive;
mod scene;
mod transformation;
mod types;

#[doc(hidden)]
pub use abi::{SCENE_BUFFER_LAYOUTS, SceneBufferLayout};
pub use plan::*;
pub use primitive::*;
pub use scene::*;
pub use transformation::*;
pub use types::*;

pub(crate) const DEFAULT_BORDER_DASHED_LENGTH: f32 = 2.0;
pub(crate) const DEFAULT_BORDER_DASHED_GAP: f32 = 1.0;
