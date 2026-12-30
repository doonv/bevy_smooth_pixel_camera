use crate::CAMERA_POSITION_OFFSET;
use crate::components::{
    HighResolution, PixelCamera, ViewportCamera, ViewportEntities, ViewportImage,
};
use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
#[cfg(feature = "picking")]
use bevy::picking::hover::HoverMap;
#[cfg(feature = "picking")]
use bevy::picking::pointer::{Location, PointerId, PointerLocation};
use bevy::prelude::*;
#[cfg(feature = "picking")]
use bevy::sprite::Anchor;
use bevy::window::{PrimaryWindow, WindowRef};

/// Resolves the logical size of a [`RenderTarget`].
pub(crate) fn resolve_target_size(
    target: &RenderTarget,
    window_query: &Query<&Window>,
    primary_window: Option<Entity>,
    images: &Assets<Image>,
) -> Result<Vec2> {
    match target {
        RenderTarget::Window(window_ref) => {
            let entity = match window_ref {
                WindowRef::Primary => primary_window.ok_or("primary window doesn't exist")?,
                &WindowRef::Entity(e) => e,
            };
            let window = window_query.get(entity)?;

            Ok(Vec2::new(window.width(), window.height()))
        }
        RenderTarget::Image(handle) => Ok(images
            .get(&handle.handle)
            .ok_or("image not found")?
            .size_f32()),
        target => Err(format!("Unsupported result type {target:?}"))?,
    }
}

pub(crate) fn update_viewport_size(
    mut pixel_cameras: Query<
        (&PixelCamera, &ViewportEntities, &mut RenderTarget),
        Without<HighResolution>,
    >,
    mut viewport_cameras: Query<
        (&mut Projection, &RenderTarget),
        (With<ViewportCamera>, Without<PixelCamera>),
    >,
    mut viewport_sprites: Query<&mut Sprite, With<ViewportImage>>,
    windows: Query<&Window>,
    primary_window: Option<Single<Entity, With<PrimaryWindow>>>,
    mut images: ResMut<Assets<Image>>,
) -> Result<()> {
    for (pixel_camera, viewport, mut pixel_target) in &mut pixel_cameras {
        let (viewport_projection, viewport_target) = viewport_cameras.get_mut(viewport.camera)?;

        let Ok(window_size) = resolve_target_size(
            viewport_target,
            &windows,
            primary_window.as_deref().copied(),
            &images,
        ) else {
            // Ignore the error for now, see https://github.com/doonv/bevy_smooth_pixel_camera/issues/4
            continue;
        };

        let (new_tex_size, new_scaling) = pixel_camera
            .viewport_size
            .get_configuration(window_size, pixel_camera.smoothing);

        // Bevy 0.20's sprite material retains the old GPU texture when an image is
        // resized in place. A new handle makes it bind the replacement texture.
        if let RenderTarget::Image(image) = pixel_target.as_ref()
            && let Some(img) = images.get(&image.handle)
            && img.texture_descriptor.size != new_tex_size
        {
            let mut img = img.clone();
            img.resize(new_tex_size);
            img.copy_on_resize = false;
            let handle = images.add(img);
            viewport_sprites.get_mut(viewport.sprite)?.image = handle.clone();
            *pixel_target = RenderTarget::from(handle);
        }

        // Update projection
        if let Projection::Orthographic(ortho) = viewport_projection.into_inner() {
            ortho.scaling_mode = new_scaling;
        }
    }
    Ok(())
}

/// Snaps the [`PixelCamera`] to the pixel grid while smoothing the positioning of the viewport.
///
/// We snap the [`GlobalTransform`] directly instead of the [`Transform`] so that we don't have to use a separate
/// variable for the position of the camera.
///
/// This system runs after [`TransformSystems::Propagate`] to manually
/// decouple the snapped world position from the smooth viewport position.
pub(crate) fn snap_camera_position(
    mut world_cameras: Query<
        (&mut GlobalTransform, &ViewportEntities, &PixelCamera),
        Without<HighResolution>,
    >,
    mut viewport_sprite_transform: Query<
        (&mut Transform, &mut GlobalTransform),
        (With<ViewportImage>, Without<PixelCamera>),
    >,
) -> Result<()> {
    for (mut camera_global, viewport, pixel_camera) in &mut world_cameras {
        let smooth_transform = camera_global.compute_transform();

        // Project into local space to align snapping with the rotated pixel grid.
        let local_translation = smooth_transform.rotation.inverse() * smooth_transform.translation
            - Vec2::splat(0.5).extend(0.0);

        let snapped_local_translation =
            (local_translation.xy().round() + CAMERA_POSITION_OFFSET).extend(local_translation.z);

        // Recompose the snapped world position.
        let snapped_transform = smooth_transform
            .with_translation(smooth_transform.rotation * snapped_local_translation);

        let subpixel_offset = if pixel_camera.smoothing {
            snapped_local_translation - local_translation
        } else {
            Vec3::ZERO
        };

        let (mut sprite_local, mut sprite_global_transform) =
            viewport_sprite_transform.get_mut(viewport.sprite)?;
        sprite_local.translation = sprite_local.translation.with_xy(subpixel_offset.xy());

        // Manually update the child GlobalTransform since propagation is finished.
        *sprite_global_transform = camera_global.mul_transform(*sprite_local);

        // Overwrite the GlobalTransform with the snapped position for rendering.
        *camera_global = GlobalTransform::from(snapped_transform);
    }
    Ok(())
}

pub(crate) fn sync_camera_fields(
    pixel_cameras: Query<
        (
            Ref<PixelCamera>,
            &ViewportEntities,
            &Camera,
            Has<HighResolution>,
        ),
        Without<ViewportCamera>,
    >,
    mut viewport_cameras: Query<
        (&mut RenderLayers, &mut Camera),
        (With<ViewportCamera>, Without<PixelCamera>),
    >,
) -> Result<()> {
    for (pixel_camera, viewport, camera, high_resolution) in pixel_cameras {
        let (mut viewport_camera_layers, mut viewport_camera) =
            viewport_cameras.get_mut(viewport.camera)?;

        if viewport_camera.is_active != camera.is_active {
            viewport_camera.is_active = camera.is_active;
        }
        if high_resolution || !pixel_camera.is_changed() {
            continue;
        }

        *viewport_camera_layers = pixel_camera.viewport_layers.clone();
        viewport_camera.order = pixel_camera.viewport_order;
        if let Some(clear_color) = pixel_camera.viewport_size.clear_color() {
            viewport_camera.clear_color = clear_color;
        }
    }

    Ok(())
}

/// Updates the viewport size of [`HighResolution`] [`PixelCamera`]s
///
/// This could've been done in the [`HighResolution`] hook by translating the [`ViewportScalingMode`]
/// into Bevy's [`ScalingMode`], but that can't be done because of [`ViewportScalingMode::Custom`].
///
/// [`ViewportScalingMode`]: crate::viewport::ViewportScalingMode
/// [`ScalingMode`]: bevy::camera::ScalingMode
/// [`ViewportScalingMode::Custom`]: crate::viewport::ViewportScalingMode::Custom
pub(crate) fn update_high_resolution_viewport_size(
    mut pixel_cameras: Query<(&mut Projection, &PixelCamera, &RenderTarget), With<HighResolution>>,
    windows: Query<&Window>,
    primary_window: Option<Single<Entity, With<PrimaryWindow>>>,
    images: Res<Assets<Image>>,
) -> Result<()> {
    for (projection, pixel_camera, render_target) in &mut pixel_cameras {
        let Ok(window_size) = resolve_target_size(
            render_target,
            &windows,
            primary_window.as_deref().copied(),
            &images,
        ) else {
            // Ignore the error for now, see https://github.com/doonv/bevy_smooth_pixel_camera/issues/4
            continue;
        };

        let (_, new_scaling) = pixel_camera
            .viewport_size
            .get_configuration(window_size, pixel_camera.smoothing);

        if let Projection::Orthographic(orthographic_projection) = projection.into_inner() {
            orthographic_projection.scaling_mode = new_scaling;
        }
    }
    Ok(())
}

/// A pointer used only to test hits on a viewport's texture.
#[cfg(feature = "picking")]
#[derive(Component)]
pub(super) struct ViewportPointer {
    viewport: Entity,
    source: PointerId,
}

/// Project each pointer into the pixel camera's image before Bevy builds its picking rays.
#[cfg(feature = "picking")]
pub(super) fn viewport_picking(
    mut commands: Commands,
    pixel_cameras: Query<&ViewportEntities, Without<HighResolution>>,
    viewport_cameras: Query<(&Camera, &GlobalTransform, &RenderTarget), With<ViewportCamera>>,
    viewports: Query<(&GlobalTransform, &Sprite, &Anchor), With<ViewportImage>>,
    primary_window: Query<Entity, With<PrimaryWindow>>,
    pointers: Query<(&PointerId, &PointerLocation), Without<ViewportPointer>>,
    mut projected: Query<(Entity, &ViewportPointer, &mut PointerLocation)>,
    images: Res<Assets<Image>>,
    texture_atlas_layouts: Res<Assets<TextureAtlasLayout>>,
) {
    use bevy::asset::uuid::Uuid;
    use bevy::camera::NormalizedRenderTarget;
    use bevy::platform::collections::HashMap;

    // Each touch needs its own ray, even when several are over the same viewport.
    let mut unused: HashMap<_, _> = projected
        .iter_mut()
        .map(|(entity, pointer, location)| ((pointer.viewport, pointer.source), (entity, location)))
        .collect();

    for viewport in &pixel_cameras {
        let Ok((camera, camera_transform, target)) = viewport_cameras.get(viewport.camera) else {
            continue;
        };
        let Ok((sprite_transform, sprite, &anchor)) = viewports.get(viewport.sprite) else {
            continue;
        };

        if !camera.is_active {
            continue;
        }
        let world_to_sprite = sprite_transform.affine().inverse();
        for (&source, pointer) in &pointers {
            let Some(location) = pointer.location() else {
                continue;
            };
            if !location.is_in_viewport(camera, target, &primary_window) {
                continue;
            }
            let Ok(world_pos) = camera.viewport_to_world_2d(camera_transform, location.position)
            else {
                continue;
            };

            let local_pos = world_to_sprite.transform_point3(world_pos.extend(0.0)).xy();
            let Ok(position) = sprite.compute_pixel_space_point(
                local_pos,
                anchor,
                &images,
                &texture_atlas_layouts,
            ) else {
                continue;
            };
            let location = Location {
                position,
                target: NormalizedRenderTarget::Image(sprite.image.clone().into()),
            };

            if let Some((_, mut pointer)) = unused.remove(&(viewport.sprite, source)) {
                pointer.set_if_neq(PointerLocation::new(location));
            } else {
                commands.spawn((
                    ViewportPointer {
                        viewport: viewport.sprite,
                        source,
                    },
                    PointerId::Custom(Uuid::new_v4()),
                    PointerLocation::new(location),
                ));
            }
        }
    }

    for (entity, _) in unused.into_values() {
        commands.entity(entity).despawn();
    }
}

/// Bevy computes drag deltas from successive input positions. Route the hits back
/// to the original pointer so those positions stay in logical window pixels.
#[cfg(feature = "picking")]
pub(super) fn redirect_viewport_hits(
    mut hover_map: ResMut<HoverMap>,
    projected: Query<(&PointerId, &ViewportPointer)>,
) {
    for (id, pointer) in &projected {
        let [Some(hits), source] = hover_map.get_disjoint_mut([id, &pointer.source]) else {
            continue;
        };
        // Only replace a visible viewport. A higher layer may be blocking it.
        if let Some(source) = source
            && !hits.is_empty()
            && source.remove(&pointer.viewport).is_some()
        {
            source.extend(hits.drain());
        } else {
            hits.clear();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[cfg(feature = "picking")]
    fn picking_app() -> (App, Entity, Entity, Location) {
        use crate::{PixelCameraPlugin, viewport::ViewportScalingMode};
        use bevy::camera::visibility::ViewVisibility;
        use bevy::render::{camera::camera_system, texture::ManualTextureViews};

        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TransformPlugin,
            AssetPlugin::default(),
            ImagePlugin::default(),
            WindowPlugin::default(),
            PickingPlugin,
            InteractionPlugin,
            SpritePickingPlugin,
            PixelCameraPlugin,
        ))
        .init_resource::<ManualTextureViews>()
        .init_asset::<TextureAtlasLayout>()
        .insert_resource(SpritePickingSettings {
            picking_mode: SpritePickingMode::BoundingBox,
            ..default()
        })
        .add_systems(PostUpdate, camera_system);

        let world = app.world_mut();
        let (window, window_info) = world
            .query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
            .single(world)
            .unwrap();
        // Aim off center so picking would miss if we passed window coordinates to the image.
        let start = window_info.size() * 0.5 + Vec2::new(80.0, 0.0);
        let target = RenderTarget::default().normalize(Some(window)).unwrap();
        let camera = world
            .spawn(PixelCamera::from_size(ViewportScalingMode::PixelSize(4.0)))
            .id();
        let viewport = world.get::<ViewportEntities>(camera).unwrap().sprite;
        world.entity_mut(viewport).insert(ViewVisibility::VISIBLE);
        let sprite = world
            .spawn((
                Sprite::from_color(Color::WHITE, Vec2::splat(12.0)),
                Transform::from_xyz(20.0, 0.0, 0.0),
                Pickable::default(),
                ViewVisibility::VISIBLE,
            ))
            .id();

        app.update();
        (
            app,
            camera,
            sprite,
            Location {
                position: start,
                target,
            },
        )
    }

    #[cfg(feature = "picking")]
    #[test]
    fn dragging_a_pixel_sprite_uses_window_pixels() {
        use bevy::picking::pointer::{PointerAction, PointerButton, PointerInput};

        let (mut app, camera, sprite, start) = picking_app();
        let input = |offset, action| {
            let mut location = start.clone();
            location.position += offset;
            PointerInput::new(PointerId::Mouse, location, action)
        };
        let motion = |offset, delta| input(offset, PointerAction::Move { delta });
        let button = PointerButton::Primary;
        app.world_mut().spawn(PointerId::Mouse);
        app.world_mut().write_message(motion(-Vec2::X, Vec2::X));
        app.update();
        app.world_mut().write_message(motion(Vec2::ZERO, Vec2::X));
        app.world_mut()
            .write_message(input(Vec2::ZERO, PointerAction::Press(button)));
        app.update();

        // Both moves contribute to the drag even though Bevy only picks at the last position.
        let first = Vec2::new(8.0, -4.0);
        let second = Vec2::new(-3.0, 6.0);
        let end = first + second;
        app.world_mut().write_message(motion(first, first));
        app.world_mut().write_message(motion(end, second));
        app.update();
        let drags: Vec<_> = app
            .world()
            .resource::<Messages<PointerDrag>>()
            .iter_current_update_messages()
            .map(|drag| (drag.entity, drag.delta, drag.distance))
            .collect();
        assert_eq!(drags, [(sprite, first, first), (sprite, second, end)]);

        // Switching resolution during a drag must not lose the original pointer.
        app.world_mut().entity_mut(camera).insert(HighResolution);
        app.update();
        app.world_mut()
            .write_message(input(end, PointerAction::Release(button)));
        app.update();
        let ends: Vec<_> = app
            .world()
            .resource::<Messages<PointerDragEnd>>()
            .iter_current_update_messages()
            .map(|drag| (drag.entity, drag.pointer.id, drag.distance))
            .collect();
        assert_eq!(ends, [(sprite, PointerId::Mouse, end)]);
    }

    #[cfg(feature = "picking")]
    #[test]
    fn high_resolution_overlay_blocks_picking_through_the_viewport() {
        use bevy::camera::visibility::ViewVisibility;

        let (mut app, _, sprite, start) = picking_app();
        let touch = PointerId::Touch(1);
        app.world_mut().spawn((touch, PointerLocation::new(start)));
        let overlay = app
            .world_mut()
            .spawn((
                Sprite::from_color(Color::WHITE, Vec2::splat(12.0)),
                Transform::from_xyz(20.0, 0.0, 1.0),
                RenderLayers::layer(1),
                Pickable::default(),
                ViewVisibility::VISIBLE,
            ))
            .id();
        app.update();
        app.update();
        let hovered = &app.world().resource::<HoverMap>()[&touch];
        assert!(hovered.contains_key(&overlay));
        assert!(!hovered.contains_key(&sprite));

        // Re-evaluate the pick without a new move event.
        app.world_mut().despawn(overlay);
        app.update();
        assert!(app.world().resource::<HoverMap>()[&touch].contains_key(&sprite));
    }

    #[test]
    fn viewport_tracks_camera_activation_and_reactivation() {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            ImagePlugin::default(),
            WindowPlugin::default(),
        ));
        app.add_systems(PostUpdate, sync_camera_fields);
        let entity = app
            .world_mut()
            .spawn((
                PixelCamera::default(),
                Camera {
                    is_active: false,
                    ..default()
                },
            ))
            .id();
        let viewport = app.world().get::<ViewportEntities>(entity).unwrap().camera;
        for high_resolution in [false, true, false] {
            if high_resolution {
                app.world_mut().entity_mut(entity).insert(HighResolution);
            } else {
                app.world_mut()
                    .entity_mut(entity)
                    .remove::<HighResolution>();
            }
            for active in [false, true, false] {
                app.world_mut().get_mut::<Camera>(entity).unwrap().is_active = active;
                app.update();
                assert_eq!(
                    app.world().get::<Camera>(viewport).unwrap().is_active,
                    active
                );
            }
        }
    }
}
