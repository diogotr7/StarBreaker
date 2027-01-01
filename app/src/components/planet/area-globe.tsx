// A planet or moon as a globe in its real colours. The user turns and zooms it,
// and a click chooses the place of the area.
import { useEffect, useRef } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import type { PlanetArea } from "../../lib/commands";
import { fromGlobe, onGlobe, outline, type LatitudeLongitude } from "../../lib/planet-area";

interface Props {
  /** The body as an image: longitude -180 to 180 across, latitude 90 to -90 down. */
  picture: Blob;
  /** Radius of the body in metres. The globe has the radius 1. */
  radius: number;
  area: PlanetArea | null;
  /** The globe turns to this place when it changes. */
  focus: LatitudeLongitude;
  onPick: (place: LatitudeLongitude) => void;
}

const MARK_COLOR = 0xff7a3d;
/** Over the flat faces of the globe. */
const MARK_DISTANCE = 1.0005;
const NEAREST = 1.03;
/** A press that moves more pixels than this turns the globe. */
const CLICK_PIXELS = 4;

export function AreaGlobe({ picture, radius, area, focus, onPick }: Props) {
  const containerRef = useRef<HTMLDivElement>(null);
  const stateRef = useRef<{
    camera: THREE.PerspectiveCamera;
    controls: OrbitControls;
    surface: THREE.MeshBasicMaterial;
    square: THREE.LineLoop;
    dot: THREE.Points;
  } | null>(null);
  const pickRef = useRef(onPick);
  useEffect(() => {
    pickRef.current = onPick;
  }, [onPick]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.setClearColor(0x0c0c0e);
    renderer.setPixelRatio(window.devicePixelRatio);
    container.appendChild(renderer.domElement);
    const scene = new THREE.Scene();
    const camera = new THREE.PerspectiveCamera(40, 1, 0.005, 20);
    camera.position.set(0, 0, 3.2);

    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.15;
    controls.enablePan = false;
    controls.minDistance = NEAREST;
    controls.maxDistance = 6;

    const surface = new THREE.MeshBasicMaterial({ color: 0x333333 });
    scene.add(new THREE.Mesh(new THREE.SphereGeometry(1, 256, 128), surface));
    const square = new THREE.LineLoop(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ color: MARK_COLOR }));
    // A small area is less than a pixel from far away, so its centre has a dot that keeps its size.
    const dot = new THREE.Points(
      new THREE.BufferGeometry(),
      new THREE.PointsMaterial({ color: MARK_COLOR, size: 6 * window.devicePixelRatio, sizeAttenuation: false }),
    );
    scene.add(square, dot);

    let animId = 0;
    const animate = () => {
      animId = requestAnimationFrame(animate);
      // From close by, a turn moves the ground as far under the pointer as from far away.
      const above = camera.position.length() - 1;
      controls.rotateSpeed = Math.min(1, above * 0.45);
      controls.zoomSpeed = above < 0.3 ? 0.4 : 1;
      controls.update();
      renderer.render(scene, camera);
    };
    animate();

    const resize = new ResizeObserver(() => {
      const { clientWidth: width, clientHeight: height } = container;
      if (width === 0 || height === 0) return;
      renderer.setSize(width, height);
      camera.aspect = width / height;
      camera.updateProjectionMatrix();
    });
    resize.observe(container);

    let pressed: [number, number] | null = null;
    const down = (event: PointerEvent) => {
      pressed = event.button === 0 ? [event.clientX, event.clientY] : null;
    };
    const up = (event: PointerEvent) => {
      const moved = pressed && Math.hypot(event.clientX - pressed[0], event.clientY - pressed[1]);
      pressed = null;
      if (moved === null || moved > CLICK_PIXELS) return;
      const box = renderer.domElement.getBoundingClientRect();
      const pointer = new THREE.Vector2(
        ((event.clientX - box.left) / box.width) * 2 - 1,
        1 - ((event.clientY - box.top) / box.height) * 2,
      );
      const ray = new THREE.Raycaster();
      ray.setFromCamera(pointer, camera);
      const hit = ray.ray.intersectSphere(new THREE.Sphere(new THREE.Vector3(), 1), new THREE.Vector3());
      if (hit) pickRef.current(fromGlobe(hit.toArray()));
    };
    renderer.domElement.addEventListener("pointerdown", down);
    renderer.domElement.addEventListener("pointerup", up);

    stateRef.current = { camera, controls, surface, square, dot };
    return () => {
      resize.disconnect();
      cancelAnimationFrame(animId);
      controls.dispose();
      scene.traverse((object) => {
        if (object instanceof THREE.Mesh || object instanceof THREE.LineLoop || object instanceof THREE.Points) {
          object.geometry.dispose();
          object.material.dispose();
        }
      });
      surface.map?.dispose();
      renderer.dispose();
      container.removeChild(renderer.domElement);
      stateRef.current = null;
    };
  }, []);

  useEffect(() => {
    const url = URL.createObjectURL(picture);
    let live = true;
    new THREE.TextureLoader().loadAsync(url).then((texture) => {
      URL.revokeObjectURL(url);
      const surface = stateRef.current?.surface;
      if (!live || !surface) return texture.dispose();
      texture.colorSpace = THREE.SRGBColorSpace;
      texture.anisotropy = 8;
      surface.map?.dispose();
      surface.map = texture;
      surface.color.set(0xffffff);
      surface.needsUpdate = true;
    });
    return () => {
      live = false;
    };
  }, [picture]);

  useEffect(() => {
    const state = stateRef.current;
    if (!state) return;
    const { camera, controls } = state;
    // An update without damping ends the turn that a drag has left, or the globe would go on past the place.
    controls.enableDamping = false;
    controls.update();
    controls.enableDamping = true;
    camera.position.set(...onGlobe(focus, camera.position.length()));
  }, [focus]);

  useEffect(() => {
    const state = stateRef.current;
    if (!state) return;
    state.square.visible = state.dot.visible = area !== null;
    if (!area) return;
    const points = (list: [number, number, number][]) => new THREE.Float32BufferAttribute(list.flat(), 3);
    state.square.geometry.setAttribute("position", points(outline(area, radius, MARK_DISTANCE)));
    state.dot.geometry.setAttribute("position", points([onGlobe(area, MARK_DISTANCE)]));
    state.square.geometry.computeBoundingSphere();
    state.dot.geometry.computeBoundingSphere();
  }, [area, radius]);

  return <div ref={containerRef} className="absolute inset-0 cursor-crosshair" />;
}
