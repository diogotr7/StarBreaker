//! Which piece of a line of sight each of the two materials of the clouds draws: [`Builder::cloud_piece`].
//!
//! The first surface that a ray meets draws the clouds in front of all else, up to the first object that a Raycast node finds. So
//! a mountain or a ship in the layer has cloud in front of it, which a shell behind it cannot give (WOR-5000). Where that
//! surface is depends on the place of the camera, so there is one for each ([`CloudMesh`]), and all have the material
//! [`CloudPart::First`]. [`CloudPart::Rest`] is on a shell around the layer, which the ray meets last: it draws what is behind a hole in the
//! object, such as a leaf or a window.
//!
//! A Raycast node finds the meshes of the clouds and of the air too. They must be hidden from it.
//!
//! The meshes are not exact spheres. A camera so near the bottom or the top of the layer that it can be on either side of the faces has
//! the dome, as one in the layer.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand, Setting};
use crate::planet_clouds_camera::{CLOUD_CAMERA, CLOUD_DOME};
use crate::planet_clouds_volume::CloudVolume;
use crate::view::radius_around;

/// The parts of the radius of the dome between which all its faces are, with room for rounding.
const DOME_FACES: [f64; 2] = [0.97, 0.98];
/// A shorter piece has no clouds, in kilometres.
const SHORTEST: f64 = 1e-6;

/// The material of a mesh of the clouds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudPart {
    /// From the camera to the first object.
    First,
    /// From the last object in front of the shell to the end of the layer, if the first part ended at an object.
    Rest,
}

/// The meshes of the clouds. The materials tell them apart by the number [`Self::index`] of the object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudMesh {
    /// A shell with its corners at the bottom of the layer, for a camera under it.
    Inner,
    /// A small ball around the active camera, for one in the layer: [`crate::cloud_dome_group`].
    Dome,
    /// A shell around the layer, for a camera over it and in the air. A second one has the material [`CloudPart::Rest`].
    Top,
    /// A shell around the air, for a camera outside it.
    Space,
}

impl CloudMesh {
    /// The pass index of the object.
    pub fn index(self) -> i16 {
        match self {
            Self::Inner => 1,
            Self::Dome => 2,
            Self::Top => 3,
            Self::Space => 4,
        }
    }
}

/// A line of sight in the axes of the clouds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CloudSight {
    pub(crate) camera: SocketRef,
    pub(crate) sight: SocketRef,
    /// The distance of the camera from the centre.
    radius: SocketRef,
    /// The cosine between the two, times the radius.
    along: SocketRef,
}

/// Where a line comes into a sphere and where it goes out, from the camera, and if it meets the sphere.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Crossings {
    pub(crate) enter: SocketRef,
    leave: SocketRef,
    hits: SocketRef,
}

/// Where the clouds of a mesh start and end on the line, in kilometres from the camera, and 1 if the mesh draws them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CloudPiece {
    pub(crate) from: SocketRef,
    pub(crate) to: SocketRef,
    pub(crate) shows: SocketRef,
    /// 1 if the camera is in the air.
    pub(crate) in_air: SocketRef,
}

/// The piece that a line has if nothing stands in the layer.
struct FreeWay {
    over: Crossings,
    under: Crossings,
    from: SocketRef,
    to: SocketRef,
    /// 1 if the line ends at the ground: it comes from over the bottom of the layer and goes through it.
    goes_under: SocketRef,
}

/// Which mesh is the first surface for this camera: one of them is 1.
struct CameraPlace {
    under: SocketRef,
    in_layer: SocketRef,
    over: SocketRef,
    in_space: SocketRef,
    /// 1 for the first three.
    in_air: SocketRef,
}

/// The ray in the world and in units of the mesh.
struct Ray {
    position: SocketRef,
    /// To the viewer.
    incoming: SocketRef,
    length: SocketRef,
    is_back: SocketRef,
}

impl Builder<'_> {
    /// The line from the camera through the point of the mesh. `scale`: kilometres of the game in one unit of the mesh.
    pub(crate) fn cloud_sight(&mut self, scale: f64) -> CloudSight {
        let position = self.position_from(0);
        let sight = self.sight();
        let path = self.add("ShaderNodeLightPath");
        let length = self.output(path, "Ray Length");
        let back = self.scaled(sight.into(), length.into(), "");
        let camera = self.vector("SUBTRACT", &[position.into(), back.into()], "");
        let camera = self.scaled(camera.into(), scale.into(), "Camera");
        let radius = self.measure("LENGTH", &[camera.into()], "Radius Of Camera");
        let along = self.measure("DOT_PRODUCT", &[camera.into(), sight.into()], "Along");
        CloudSight { camera, sight, radius, along }
    }

    pub(crate) fn crossings(&mut self, line: &CloudSight, radius: f64) -> Crossings {
        // Not the difference of two squares: a 32-bit number has no room for them.
        let [less, more] = ["SUBTRACT", "ADD"].map(|operation| self.number(operation, &[line.radius.into(), radius.into()], ""));
        let over = self.number("MULTIPLY", &[less.into(), more.into()], "");
        let square = self.number("MULTIPLY", &[line.along.into(), line.along.into()], "");
        let square = self.number("SUBTRACT", &[square.into(), over.into()], "");
        let hits = self.number("GREATER_THAN", &[square.into(), 0.0.into()], "Hits Sphere");
        let half = self.number("SQRT", &[square.into()], "");
        let middle = self.number("MULTIPLY", &[line.along.into(), (-1.0).into()], "");
        let [enter, leave] = [("SUBTRACT", "Enter"), ("ADD", "Leave")].map(|(operation, label)| self.number(operation, &[middle.into(), half.into()], label));
        Crossings { enter, leave, hits }
    }

    /// The piece of the line that the material `part` draws on the mesh that it is on.
    pub(crate) fn cloud_piece(&mut self, clouds: &CloudVolume, line: &CloudSight, part: CloudPart) -> CloudPiece {
        let scale = clouds.density.ground / clouds.air.ground_radius;
        let air_top = clouds.air.top * clouds.density.ground;
        let way = self.free_way(clouds.density.layer, line);
        let camera = self.camera_place(clouds.density.layer, air_top, line);
        let ray = self.ray();
        let (from, to, shows) = match part {
            CloudPart::First => {
                // No line in the air is longer.
                let reach = 4.0 * clouds.air.top * clouds.air.ground_radius;
                let forward = self.scaled(ray.incoming.into(), (-1.0).into(), "");
                let [is_hit, distance] = self.raycast(ray.position, forward, reach.into(), "First Object");
                let object = self.number("ADD", &[ray.length.into(), distance.into()], "");
                let object = self.number("MULTIPLY", &[object.into(), scale.into()], "Way To Object");
                let nearer = self.number("MINIMUM", &[way.to.into(), object.into()], "");
                let to = self.between(way.to, nearer, is_hit, "End At Object");
                (way.from, to, self.is_first_surface(clouds, &camera, ray.is_back))
            }
            CloudPart::Rest => {
                let (from, is_needed) = self.rest_of_way(&way, &camera, &ray, line, scale, air_top);
                let is_mesh = self.is_mesh(CloudMesh::Top);
                let shows = self.number("MULTIPLY", &[ray.is_back.into(), is_mesh.into()], "");
                let shows = self.number("MULTIPLY", &[shows.into(), is_needed.into()], "");
                let [in_air, in_space] = self.cloud_switches(clouds);
                let is_on = self.between(in_air, in_space, camera.in_space, "Clouds Are On");
                (from, way.over.leave, self.number("MULTIPLY", &[shows.into(), is_on.into()], "Shows Clouds"))
            }
        };
        let to = self.number("MAXIMUM", &[to.into(), from.into()], "End Of Clouds");
        let length = self.number("SUBTRACT", &[to.into(), from.into()], "");
        let is_long = self.number("GREATER_THAN", &[length.into(), SHORTEST.into()], "");
        let shows = self.number("MULTIPLY", &[shows.into(), is_long.into()], "");
        let sees = self.sees_clouds();
        // From space such a ray has the flat layer, which is on the outer side of its shell.
        let around = self.sees_all_around(camera.in_air.into());
        let sees = self.number("MAXIMUM", &[sees.into(), around.into()], "Sees Volume");
        let shows = self.number("MULTIPLY", &[shows.into(), sees.into()], "Shows Volume");
        CloudPiece { from, to, shows, in_air: camera.in_air }
    }

    /// 1 for a ray that shows what the camera sees: one from the camera, also through the glass of a ship.
    pub(crate) fn sees_clouds(&mut self) -> SocketRef {
        let path = self.add("ShaderNodeLightPath");
        let [is_camera, is_through, diffuse, glossy] =
            ["Is Camera Ray", "Is Transmission Ray", "Diffuse Depth", "Glossy Depth"].map(|name| self.output(path, name));
        let bounces = self.number("ADD", &[diffuse.into(), glossy.into()], "");
        let is_direct = self.number("LESS_THAN", &[bounces.into(), 0.5.into()], "");
        let is_through = self.number("MULTIPLY", &[is_through.into(), is_direct.into()], "");
        self.number("MAXIMUM", &[is_camera.into(), is_through.into()], "Seen By Camera")
    }

    fn free_way(&mut self, [bottom, top]: [f64; 2], line: &CloudSight) -> FreeWay {
        let [over, under] = [top, bottom].map(|radius| self.crossings(line, radius));
        let is_under = self.number("LESS_THAN", &[line.radius.into(), bottom.into()], "Camera Under Clouds");
        let is_over_bottom = self.number("SUBTRACT", &[1.0.into(), is_under.into()], "");
        let is_ahead = self.number("GREATER_THAN", &[under.leave.into(), 0.0.into()], "");
        let goes_under = self.number("MULTIPLY", &[under.hits.into(), is_ahead.into()], "");
        let goes_under = self.number("MULTIPLY", &[goes_under.into(), is_over_bottom.into()], "Goes Under Clouds");
        let first = self.number("MAXIMUM", &[over.enter.into(), 0.0.into()], "");
        let from = self.between(first, under.leave, is_under, "Start Of Layer");
        let to = self.between(over.leave, under.enter, goes_under, "End Of Layer");
        FreeWay { over, under, from, to, goes_under }
    }

    fn camera_place(&mut self, [bottom, top]: [f64; 2], air_top: f64, line: &CloudSight) -> CameraPlace {
        // The sphere inside the inner shell, and the one around the top shell: see the head of this file.
        let under = self.number("LESS_THAN", &[line.radius.into(), (bottom / radius_around(1.0)).into()], "Camera In Inner Shell");
        let is_over = self.number("GREATER_THAN", &[line.radius.into(), radius_around(top).into()], "");
        let sum = self.number("ADD", &[under.into(), is_over.into()], "");
        let in_layer = self.number("SUBTRACT", &[1.0.into(), sum.into()], "Camera In Layer");
        let in_air = self.number("LESS_THAN", &[line.radius.into(), air_top.into()], "Camera In Air");
        let over = self.number("MULTIPLY", &[is_over.into(), in_air.into()], "Camera Over Clouds");
        let in_space = self.number("SUBTRACT", &[1.0.into(), in_air.into()], "Camera In Space");
        CameraPlace { under, in_layer, over, in_space, in_air }
    }

    fn ray(&mut self) -> Ray {
        let geometry = self.add("ShaderNodeNewGeometry");
        let [position, incoming, is_back] = ["Position", "Incoming", "Backfacing"].map(|name| self.output(geometry, name));
        let path = self.add("ShaderNodeLightPath");
        Ray { position, incoming, length: self.output(path, "Ray Length"), is_back }
    }

    /// If there is an object on the line from `position`, and its distance. All are in the world.
    fn raycast(&mut self, position: SocketRef, direction: SocketRef, length: Operand, label: &str) -> [SocketRef; 2] {
        let node = self.labelled("ShaderNodeRaycast", label);
        for (name, value) in [("Position", position.into()), ("Direction", direction.into()), ("Length", length)] {
            let input = self.input(node, name);
            self.connect(value, input);
        }
        ["Is Hit", "Hit Distance"].map(|name| self.output(node, name))
    }

    /// 1 if the object that has the material is this mesh.
    fn is_mesh(&mut self, mesh: CloudMesh) -> SocketRef {
        let object = self.add("ShaderNodeObjectInfo");
        let index = self.output(object, "Object Index");
        self.number("COMPARE", &[index.into(), f64::from(mesh.index()).into(), 0.5.into()], &format!("Is {mesh:?}"))
    }

    /// The switches for a camera in the air and for one in space.
    fn cloud_switches(&mut self, clouds: &CloudVolume) -> [SocketRef; 2] {
        let controls = &clouds.controls;
        [(controls.volume, "Clouds As Volume"), (controls.space, "Clouds As Volume In Space")].map(|(property, label)| self.control(controls, property, None, label))
    }

    /// 1 if this side of this mesh is the first surface on the line of this camera, and the clouds are on.
    fn is_first_surface(&mut self, clouds: &CloudVolume, camera: &CameraPlace, is_back: SocketRef) -> SocketRef {
        let is_front = self.number("SUBTRACT", &[1.0.into(), is_back.into()], "");
        let [in_air, in_space] = self.cloud_switches(clouds);
        let mut sum = Operand::from(0.0);
        for (mesh, place, side, switch) in [
            (CloudMesh::Inner, camera.under, is_back, in_air),
            (CloudMesh::Dome, camera.in_layer, is_back, in_air),
            (CloudMesh::Top, camera.over, is_front, in_air),
            (CloudMesh::Space, camera.in_space, is_front, in_space),
        ] {
            let is_mesh = self.is_mesh(mesh);
            let shows = [place, side, switch].into_iter().fold(is_mesh, |product, factor| self.number("MULTIPLY", &[product.into(), factor.into()], ""));
            sum = self.number("ADD", &[sum, shows.into()], "Shows Clouds").into();
        }
        let Operand::Socket(shows) = sum else { unreachable!("there are four meshes") };
        shows
    }

    /// Where the clouds behind the last object start, and 1 if the first part did not draw all of the line.
    fn rest_of_way(&mut self, way: &FreeWay, camera: &CameraPlace, ray: &Ray, line: &CloudSight, scale: f64, air_top: f64) -> (SocketRef, SocketRef) {
        // The dome is around the active camera. A ray that starts at another place in the layer has none: then all of the line is here. Such a ray comes
        // from a view that is not through the camera, or from glass that bends it.
        let back = self.scaled(ray.incoming.into(), ray.length.into(), "");
        let start = self.vector("ADD", &[ray.position.into(), back.into()], "Start Of Ray");
        let [(known, _), (_, radius)] = [CLOUD_CAMERA, CLOUD_DOME].map(|name| {
            let node = self.labelled("ShaderNodeAttribute", name);
            self.set(node, "attribute_type", Setting::Text("INSTANCER"));
            self.set(node, "attribute_name", Setting::Text(name));
            (self.output(node, "Vector"), self.output(node, "Fac"))
        });
        let apart = self.vector("SUBTRACT", &[start.into(), known.into()], "");
        let apart = self.measure("LENGTH", &[apart.into()], "From Active Camera");
        let [nearest, farthest] = DOME_FACES.map(|part| self.number("MULTIPLY", &[radius.into(), part.into()], ""));
        let has_no_dome = self.number("GREATER_THAN", &[apart.into(), farthest.into()], "");
        // The dome is hidden from a diffuse ray, also from one that starts in it.
        let around = self.sees_all_around(1.0.into());
        let has_no_dome = self.number("MAXIMUM", &[has_no_dome.into(), around.into()], "");
        let has_no_dome = self.number("MULTIPLY", &[has_no_dome.into(), camera.in_layer.into()], "Has No Dome");

        // The surface that drew the first part. An object in front of it did not end that part.
        // A ray of a camera starts at its clip start, which is nearer to the dome.
        let dome = self.number("SUBTRACT", &[nearest.into(), apart.into()], "Way To Dome");
        let dome = self.number("MULTIPLY", &[dome.into(), scale.into()], "");
        let dome = self.number("MULTIPLY", &[dome.into(), camera.in_layer.into()], "");
        let surface = self.number("MAXIMUM", &[way.from.into(), dome.into()], "");
        let enters_air = self.crossings(line, air_top).enter;
        let enters_air = self.number("MAXIMUM", &[enters_air.into(), 0.0.into()], "");
        let surface = self.between(surface, enters_air, camera.in_space, "First Surface");

        let surface = self.number("MULTIPLY", &[surface.into(), (1.0 / scale).into()], "");
        let length = self.number("SUBTRACT", &[ray.length.into(), surface.into()], "");
        let length = self.number("MAXIMUM", &[length.into(), 0.0.into()], "");
        let [is_hit, distance] = self.raycast(ray.position, ray.incoming, length.into(), "Last Object");
        let last = self.number("SUBTRACT", &[ray.length.into(), distance.into()], "");
        let last = self.number("MULTIPLY", &[last.into(), scale.into()], "Way To Last Object");

        // Of a line that goes under the clouds the first part has only the near side.
        let is_near = self.number("LESS_THAN", &[last.into(), way.under.enter.into()], "");
        let is_near = self.number("MULTIPLY", &[is_near.into(), is_hit.into()], "Object On Near Side");
        let far_side = self.between(way.under.leave, last, is_near, "");
        let from = self.between(way.from, last, is_hit, "");
        let from = self.between(from, far_side, way.goes_under, "");
        let from = self.between(from, way.from, has_no_dome, "Start Of Rest");
        let is_needed = self.number("ADD", &[is_hit.into(), way.goes_under.into()], "");
        (from, self.clamped("ADD", &[is_needed.into(), has_no_dome.into()], "First Part Ended"))
    }
}

#[cfg(test)]
mod tests;
