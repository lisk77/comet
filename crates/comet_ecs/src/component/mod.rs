mod camera;
mod mesh;
mod render_asset;
mod screen;
mod transform;
mod collider;
mod sprite;
mod text;
mod timer;

use crate::query_target_registry::QueryTargets;
use std::any::TypeId;
use std::collections::HashSet;
use std::sync::Arc;

pub use camera::{
    Camera, Camera2d, Camera3d, OrthographicProjection, PerspectiveProjection, Projection,
};
pub use collider::Collider;
pub use mesh::{
    Mesh, MeshData, MeshId, ModelVertex, Vertex, VertexAttribute, VertexDescriptor, VertexFormat,
    VertexSemantic, VertexValue,
};
pub use render_asset::RenderAsset;
pub use screen::{Anchor, CameraViewport, ResolutionScaling, Screen, ScreenPosition};
pub use sprite::Sprite;
pub use text::{Text, TextJustification, TextLayout, TextSize};
pub use timer::Timer;
pub use transform::Transform;

pub trait Component: Send + Sync + 'static {
    fn component_type_id(&self) -> TypeId {
        TypeId::of::<Self>()
    }

    fn new() -> Self
    where
        Self: Sized + Default,
    {
        Default::default()
    }

    fn register_required_components(_requirements: &mut RequiredComponents)
    where
        Self: Sized,
    {
    }

    fn register_needed_components(_needs: &mut NeededComponents)
    where
        Self: Sized,
    {
    }

    fn register_query_targets(_targets: &mut QueryTargets)
    where
        Self: Sized,
    {
    }
}

#[derive(Clone)]
pub(crate) struct RequiredBundle {
    pub(crate) bundle_type: TypeId,
    pub(crate) component_types: Vec<TypeId>,
    pub(crate) factory: Arc<dyn Fn() -> Vec<crate::ErasedComponent> + Send + Sync>,
}

pub struct RequiredComponents {
    bundles: Vec<RequiredBundle>,
}

#[derive(Clone, Copy)]
pub(crate) struct NeededComponent {
    pub(crate) type_id: TypeId,
    pub(crate) type_name: &'static str,
}

pub struct NeededComponents {
    components: Vec<NeededComponent>,
}

impl NeededComponents {
    pub(crate) fn new() -> Self {
        Self {
            components: Vec::new(),
        }
    }

    pub fn need<C: Component>(&mut self) {
        let type_id = TypeId::of::<C>();
        if self
            .components
            .iter()
            .any(|needed| needed.type_id == type_id)
        {
            return;
        }
        self.components.push(NeededComponent {
            type_id,
            type_name: std::any::type_name::<C>(),
        });
    }

    pub(crate) fn into_components(self) -> Vec<NeededComponent> {
        self.components
    }
}

impl RequiredComponents {
    pub(crate) fn new() -> Self {
        Self {
            bundles: Vec::new(),
        }
    }

    pub fn require<B: crate::__private::BundleInfo + Default>(&mut self) {
        self.require_with(B::default);
    }

    pub fn require_with<B: crate::__private::BundleInfo>(&mut self, factory: fn() -> B) {
        let bundle_type = TypeId::of::<B>();
        if self
            .bundles
            .iter()
            .any(|required| required.bundle_type == bundle_type)
        {
            return;
        }

        let mut component_types = B::component_type_ids();
        let mut seen = HashSet::new();
        component_types.retain(|component_type| seen.insert(*component_type));
        self.bundles.push(RequiredBundle {
            bundle_type,
            component_types,
            factory: Arc::new(move || factory().into_components()),
        });
    }

    pub(crate) fn into_bundles(self) -> Vec<RequiredBundle> {
        self.bundles
    }
}
