//! A bevy plugin that adds a simple smooth pixel camera.
//!
//! It works by rendering the main camera to a small viewport which is then rendered by a second camera spawned by the plugin.
//! This allows for hybrid rendering of both a pixelated world and high resolution assets on top.
//!
//! This plugin has a [smoothing] feature, which makes the camera's movement appear smooth while keeping the world itself locked
//! to a pixel grid. It works by moving the canvas in the opposite direction of the world camera's subpixel position. See the
//! [`how_smoothing_works`] example for a demonstration of how it works behind the scenes.
//!
//! | Smoothing OFF                                                                   | Smoothing ON                                                                                    |
//! | :-----------------------------------------------------------------------------: | :---------------------------------------------------------------------------------------------: |
//! | ![The camera is locked to the pixel grid, causing jagged motion][smoothing_off] | ![The camera moves smoothly while the world itself stays locked to a pixel grid.][smoothing_on] |
//!
//! ## Usage
//!
//! 1. Add the `bevy_smooth_pixel_camera` crate to your project.
//!
//!     ```sh
//!     cargo add bevy_smooth_pixel_camera
//!     ```
//!
//! 2. Add the [`PixelCameraPlugin`] and set [`ImagePlugin`] to [`default_nearest`].
//!
//!     ```no_run
//!     use bevy::prelude::*;
//!     use bevy_smooth_pixel_camera::prelude::*;
//!     
//!     App::new()
//!         .add_plugins((
//!             DefaultPlugins.set(ImagePlugin::default_nearest()),
//!             PixelCameraPlugin,
//!         ))
//!         .run();
//!     ```
//!
//! 3. Add a [`PixelCamera`](crate::components::PixelCamera) to your world.
//!
//!     ```
//!     use bevy::prelude::*;
//!     use bevy_smooth_pixel_camera::prelude::*;
//!
//!     fn setup(mut commands: Commands) {
//!         commands.spawn(PixelCamera::from_size(ViewportScalingMode::PixelSize(4.0)));
//!     }
//!     ```
//!
//! 4. That's it!
//!
//! ## Features
//!
//! `picking` **(default)** - Enables [picking] through the viewport.
//! Pointer events keep the original pointer ID and logical window coordinates, so dragging
//! a sprite works the same at any pixel size and in high resolution.
//!
//! ## Bevy Compatibility
//!
//! | bevy   | bevy_smooth_pixel_camera |
//! | ------ | ------------------------ |
//! | 0.20.* | 0.6.x - [`main`]         |
//! | 0.19.* | 0.5.x                    |
//! | 0.18.* | 0.4.x                    |
//! | 0.13.* | 0.3.0                    |
//! | 0.12.* | 0.1.0 - 0.2.1            |
//!
//! ## License
//!
//! All code in this repository is dual-licensed under either:
//!
//! * MIT License ([LICENSE-MIT](LICENSE-MIT) or [http://opensource.org/licenses/MIT](http://opensource.org/licenses/MIT))
//! * Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or [http://www.apache.org/licenses/LICENSE-2.0](http://www.apache.org/licenses/LICENSE-2.0))
//!
//! at your option.
//!
//! [smoothing_off]: https://raw.githubusercontent.com/doonv/bevy_smooth_pixel_camera/main/assets/smoothing_off.avif
//! [smoothing_on]: https://raw.githubusercontent.com/doonv/bevy_smooth_pixel_camera/main/assets/smoothing_on.avif
//! [`how_smoothing_works`]: https://github.com/doonv/bevy_smooth_pixel_camera/blob/main/examples/how_smoothing_works.rs
//! [`main`]: https://github.com/doonv/bevy_smooth_pixel_camera
//!
//! [`default_nearest`]: ImagePlugin::default_nearest
//! [smoothing]: components::PixelCamera::smoothing
//! [picking]: bevy::picking

use bevy::prelude::*;

pub mod components;
pub mod prelude;
mod systems;
pub mod viewport;

/// A [`SystemSet`] for [`PixelCameraPlugin`]'s systems.
#[derive(SystemSet, Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum CameraSystems {
    /// The system that snaps the [`PixelCamera`](components::PixelCamera)'s position to the grid after every frame.
    UpdatePosition,
    /// Other systems that update the properties of the camera.
    Update,
}

/// A tiny offset applied to the [`PixelCamera`](components::PixelCamera)'s final position every frame.
///
/// This prevents the GPU from getting confused on certain pixel sizes and not rendering some pixels, causing artifacts.
///
/// This is exposed to you in the case it messes up the rendering of high resolution assets.
pub const CAMERA_POSITION_OFFSET: Vec2 = Vec2::splat(0.01);

/// Updates the [`PixelCamera`](components::PixelCamera), allowing for [smoothing](components::PixelCamera::smoothing),
/// the viewport resizing with the window, and picking.
pub struct PixelCameraPlugin;
impl Plugin for PixelCameraPlugin {
    fn build(&self, app: &mut App) {
        use systems::*;

        #[cfg(feature = "picking")]
        {
            use bevy::picking::PickingSystems;
            use bevy::picking::backend::ray::RayMap;
            use bevy::picking::hover::{generate_hovermap, update_interactions};
            use bevy::picking::pointer::PointerInput;

            #[cfg(debug_assertions)]
            use crate::components::ViewportImage;

            app.add_systems(
                PreUpdate,
                (
                    viewport_picking
                        .in_set(PickingSystems::ProcessInput)
                        .after(PointerInput::receive)
                        .before(RayMap::repopulate),
                    redirect_viewport_hits
                        .in_set(PickingSystems::Hover)
                        .after(generate_hovermap)
                        .before(update_interactions),
                ),
            );

            // Remove when https://github.com/bevyengine/bevy/issues/23750 is fixed.
            #[cfg(debug_assertions)]
            app.add_systems(
                Update,
                (|| warn!("`SpritePickingSettings`' `SpritePickingMode` must be set to `BoundingBox` in order for picking to work with `PixelCamera`s."))
                .run_if(
                    |s: Res<SpritePickingSettings>, p: Query<(), (With<Pickable>, Without<ViewportImage>)>| {
                        !matches!(s.picking_mode, SpritePickingMode::BoundingBox) && !p.is_empty()
                    },
                )
                .run_if(run_once),
            );
        }

        app.add_systems(
            PostUpdate,
            (
                snap_camera_position
                    .in_set(CameraSystems::UpdatePosition)
                    .after(TransformSystems::Propagate),
                (
                    update_viewport_size,
                    sync_camera_fields,
                    update_high_resolution_viewport_size,
                )
                    .in_set(CameraSystems::Update),
            ),
        );
    }
}
