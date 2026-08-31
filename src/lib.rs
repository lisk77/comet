#![doc(
    html_logo_url = "https://raw.githubusercontent.com/lisk77/comet/refs/heads/main/res/textures/comet-1024.png",
    html_favicon_url = "https://raw.githubusercontent.com/lisk77/comet/refs/heads/main/res/textures/comet-1024.png"
)]

//! Comet is an open source game engine which provides a modular interface to customize and extend its functionality.
//!
//! # Simple example
//!
//! ```rust
//!// main.rs example
//!use comet::prelude::*;
//!
//!fn setup(app: &mut App) {}
//!fn update(app: &mut App, dt: f32) {}
//!
//!fn main() {
//!    App::with_preset(App2D)
//!        .with_title("Comet App")
//!        .with_size(dp(1920.0), dp(1080.0))
//!        .run(setup, update)
//!}
//!```
//! # Subcrates
//!
//! The Comet crate is structured into several subcrates:
//!
//! | Subcrate | Description |
//! |----------|-------------|
//! | `comet_app` | Provides the core application and module system. |
//! | `comet_window` | Winit window creation, event loop, and `Renderer`/`RendererHandle` traits. |
//! | `comet_colors` | Offers a variety of color representations and utilities. |
//! | `comet_ecs` | Implements an Entity-Component-System (ECS) architecture for game development. |
//! | `comet_input` | Handles input events via `WinitInputModule`. |
//! | `comet_log` | Provides logging functionality for debugging and error reporting. |
//! | `comet_math` | Includes mathematical utilities and data structures. |
//! | `comet_renderer` | Implements a simple 2D renderer for drawing graphics and text. |
//! | `comet_assets` | Manages resources such as textures, shaders and fonts. |
pub use comet_app as app;
pub use comet_assets as assets;
pub use comet_colors as colors;
pub use comet_ecs as ecs;
pub use comet_gizmos as gizmos;
pub use comet_input as input;
pub use comet_log as log;
pub use comet_math as math;
pub use comet_renderer as renderer;
pub use comet_window as window;

use comet_app::App;
use comet_assets::AssetModule;
use comet_audio::AudioModule;
use comet_ecs::EcsModule;
use comet_input::InputModule;
use comet_renderer::Renderer2DModule;

pub trait AppPreset {
    fn apply(self, app: App) -> App;
}

pub trait AppPresets {
    fn with_preset(preset: impl AppPreset) -> Self;
}

impl AppPresets for App {
    fn with_preset(preset: impl AppPreset) -> Self {
        preset.apply(App::new())
    }
}

pub struct Headless;
pub struct App2D;
pub struct App3D;

impl AppPreset for Headless {
    fn apply(self, app: App) -> App {
        app.with_modules((AssetModule::new(), EcsModule::new()))
    }
}

impl AppPreset for App2D {
    fn apply(self, app: App) -> App {
        app.with_modules((
            AssetModule::new(),
            InputModule::new(),
            EcsModule::preset_2d(),
            Renderer2DModule::new(),
            AudioModule::new(),
        ))
    }
}

impl AppPreset for App3D {
    fn apply(self, app: App) -> App {
        app.with_modules((
            AssetModule::new(),
            InputModule::new(),
            EcsModule::preset_3d(),
            AudioModule::new(),
        ))
    }
}

/// Everything you normally need to get started with Comet.
pub mod prelude {
    pub use crate::{App2D, App3D, AppPreset, AppPresets, Headless};
    pub use comet_app::{App, Module};
    pub use comet_assets::{
        Asset, AssetModule, AssetModuleExt, AssetPath, AssetSource, AtlasRef, AudioClip, Font,
        Image, ImageFormat, ImageRef, LoadState, TextureAtlas,
    };
    pub use comet_audio::{
        AudioModule, AudioModuleExt, AudioSource, Playback, PlaybackSettings, PlaybackState,
    };
    pub use comet_colors::{
        sRgba, Color as CometColor, Hsla, Hsva, Hwba, Laba, Lcha, LinearRgba, Oklaba, Oklcha, Xyza,
    };
    pub use comet_ecs::{
        bundle, register_prefab, spawn_prefab, Added, AddedAll, AddedAny, AddedAtLeast,
        AddedAtLeastOf, AddedAtMost, AddedAtMostOf, AddedExactly, AddedExactlyOf, Amount, Anchor,
        AtLeast, AtLeastOf, AtMost, AtMostOf, Bundle, Camera, Camera2d, Camera3d, CameraViewport,
        Changed, ChangedAll, ChangedAny, ChangedAtLeast, ChangedAtLeastOf, ChangedAtMost,
        ChangedAtMostOf, ChangedExactly, ChangedExactlyOf, Collider, Component, Count, CountOf,
        EcsError, EcsModule, EcsModuleExt, Entity, Exactly, ExactlyOf, First, Last, Mesh, MeshData,
        ModelVertex, Modified, ModifiedAll, ModifiedAny, ModifiedAtLeast, ModifiedAtLeastOf,
        ModifiedAtMost, ModifiedAtMostOf, ModifiedExactly, ModifiedExactlyOf, NeededComponents,
        Not, Or, OrthographicProjection, PerspectiveProjection, Projection, Query, QueryTargets,
        Range, RenderAsset, RequiredComponents, ResolutionScaling, Scene, Screen, ScreenPosition,
        Skip, Spawned, Sprite, Take, Text, TextJustification, TextLayout, TextSize, Timer,
        Transform, Vertex, VertexAttribute, VertexDescriptor, VertexFormat, VertexSemantic,
        VertexValue, With, WithAll, WithAny, Without, WithoutAll, WithoutAny,
    };
    pub use comet_gizmos::{Gizmo, GizmoBuffer};
    pub use comet_input::{
        input_module::{AxisBinding, AxisDirection, GamepadAxis, GamepadButton, GamepadId},
        keyboard::Key,
        mouse::Button,
        Action, InputModule, InputModuleExt,
    };
    pub use comet_log::{cassert, debug, error, fatal, info, trace, warn};
    pub use comet_math::*;
    pub use comet_renderer::{
        EncodedUniform, Material, MaterialDescriptor, MaterialEncoder, RenderHandle2D,
        RenderHandle2DExt, Renderer2DModule, ShaderData, ShaderDataSchema, UniformDescriptor,
    };
    pub use comet_window::{WinitModule, WinitModuleExt};
}
