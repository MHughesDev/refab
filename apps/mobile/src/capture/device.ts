// The phone's parts of the design cards (the renderer's `CaptureDevice`):
// the camera for the capture card (expo-camera, with the phone's orientation
// from expo-sensors for the rings), the 3D view for the 3D preview card
// (expo-gl with three.js, no WebView), and Android's print sheet for the
// scale card (expo-print). Only the app's device entry loads this file;
// tests use a fake device (src/a2ui/tests/support/design-fixtures.ts).

import { createElement as h, useEffect, useMemo, useRef, useState } from 'react';
import { PanResponder, Pressable, Text, View } from 'react-native';
import { CameraView, useCameraPermissions } from 'expo-camera';
import { File } from 'expo-file-system';
import { GLView } from 'expo-gl';
import type { ExpoWebGLRenderingContext } from 'expo-gl';
import * as Print from 'expo-print';
import { DeviceMotion } from 'expo-sensors';
import { PerspectiveCamera, WebGLRenderer } from 'three';
import type { CameraHandle, CameraProps, CapturedPhoto, CaptureDevice, ModelViewProps } from '#a2ui';
import { pressable, useTheme } from '../theme/index.ts';
import { stripJpegLocation } from './jpeg.ts';
import { choosePictureSize, poseFromRotation } from './photo.ts';
import { buildModel, createScene, dragOrbit, frameModel, placeCamera } from './scene.ts';
import type { Orbit } from './scene.ts';

/** Removes location from the photo file in place (src/capture/jpeg.ts). */
async function prepare(uri: string): Promise<void> {
  const file = new File(uri);
  const bytes = await file.bytes();
  const clean = stripJpegLocation(bytes);
  await file.write(clean);
}

function Camera({ testID, onReady }: CameraProps): ReturnType<typeof h> {
  const { styles } = useTheme();
  const [permission, requestPermission] = useCameraPermissions();
  const ref = useRef<CameraView | null>(null);
  const [pictureSize, setPictureSize] = useState<string | undefined>(undefined);
  const rotation = useRef<{ alpha: number; beta: number; gamma: number } | undefined>(undefined);

  useEffect(() => {
    DeviceMotion.setUpdateInterval(100);
    const sub = DeviceMotion.addListener(m => {
      rotation.current = m.rotation;
    });
    return () => {
      sub.remove();
      onReady(undefined);
    };
  }, []);

  const ready = async (): Promise<void> => {
    const camera = ref.current;
    if (!camera) return;
    try {
      setPictureSize(choosePictureSize(await camera.getAvailablePictureSizesAsync()));
    } catch {
      // The camera's default size; the server checks it.
    }
    const handle: CameraHandle = {
      takePhoto: async (): Promise<CapturedPhoto> => {
        const at = rotation.current;
        const pose = at ? poseFromRotation(at) : undefined;
        const current = ref.current;
        if (!current) throw new Error('The camera is closed.');
        const picture = await current.takePictureAsync({ quality: 0.92, exif: false });
        await prepare(picture.uri);
        return { uri: picture.uri, width: picture.width, height: picture.height, pose };
      },
    };
    onReady(handle);
  };

  if (!permission) return h(View, { testID });
  if (!permission.granted) {
    return h(
      View,
      { testID, style: { gap: 8 } },
      h(Text, { style: styles.body }, 'Refab needs the camera to photograph the object. Photos go only to your PC.'),
      h(
        Pressable,
        {
          testID: `${testID}:allow`,
          role: 'button',
          accessibilityLabel: 'Allow the camera',
          style: pressable({ ...styles.outlined, alignSelf: 'flex-start' }) as never,
          onPress: () => void requestPermission(),
        },
        h(Text, { style: styles.secondaryText }, 'Allow the camera'),
      ),
    );
  }
  return h(CameraView, {
    testID,
    ref,
    style: { width: '100%', aspectRatio: 3 / 4, borderRadius: 12, overflow: 'hidden' },
    facing: 'back',
    mode: 'picture',
    pictureSize,
    animateShutter: true,
    onCameraReady: () => void ready(),
  });
}

/** expo-gl's context with the drawing buffer's size (the app is typed without the DOM's WebGL types). */
type GlContext = ExpoWebGLRenderingContext & { drawingBufferWidth: number; drawingBufferHeight: number };

/** A canvas-shaped object over expo-gl's context, as three's WebGLRenderer expects. */
function canvasOf(gl: GlContext): HTMLCanvasElement {
  return {
    width: gl.drawingBufferWidth,
    height: gl.drawingBufferHeight,
    clientWidth: gl.drawingBufferWidth,
    clientHeight: gl.drawingBufferHeight,
    style: {},
    addEventListener: () => {},
    removeEventListener: () => {},
    getContext: () => gl,
  } as unknown as HTMLCanvasElement;
}

function ModelView({ testID, model, accessibilityLabel }: ModelViewProps): ReturnType<typeof h> {
  const { color } = useTheme();
  const orbit = useRef<Orbit | undefined>(undefined);
  const dragging = useRef<{ start: Orbit } | undefined>(undefined);
  const width = useRef(300);
  const frame = useRef<number | undefined>(undefined);
  const [failed, setFailed] = useState(false);
  // A new GL context for each model.
  const key = useMemo(() => Math.random().toString(36).slice(2), [model]);

  useEffect(
    () => () => {
      if (frame.current !== undefined) cancelAnimationFrame(frame.current);
    },
    [key],
  );

  const pan = useMemo(
    () =>
      PanResponder.create({
        onStartShouldSetPanResponder: () => true,
        onMoveShouldSetPanResponder: () => true,
        onPanResponderGrant: () => {
          if (orbit.current) dragging.current = { start: orbit.current };
        },
        onPanResponderMove: (_e, g) => {
          if (dragging.current) orbit.current = dragOrbit(dragging.current.start, g.dx, g.dy, width.current);
        },
        onPanResponderRelease: () => {
          dragging.current = undefined;
        },
        onPanResponderTerminate: () => {
          dragging.current = undefined;
        },
      }),
    [],
  );

  const onContextCreate = async (gl: GlContext): Promise<void> => {
    try {
      const renderer = new WebGLRenderer({ canvas: canvasOf(gl), context: gl as unknown as WebGL2RenderingContext, antialias: true, alpha: true });
      renderer.setPixelRatio(1);
      renderer.setSize(gl.drawingBufferWidth, gl.drawingBufferHeight, false);
      const object = await buildModel(model);
      const scene = createScene(object, 0);
      const camera = new PerspectiveCamera(40, gl.drawingBufferWidth / Math.max(gl.drawingBufferHeight, 1));
      orbit.current = frameModel(object, 40);
      const loop = (): void => {
        let o = orbit.current;
        if (o) {
          // Turns slowly on its own until the person drags it.
          if (!dragging.current) o = orbit.current = { ...o, azimuth: o.azimuth + 0.004 };
          placeCamera(camera, o);
        }
        renderer.render(scene, camera);
        gl.endFrameEXP();
        frame.current = requestAnimationFrame(loop);
      };
      loop();
    } catch {
      setFailed(true);
    }
  };

  if (failed) {
    return h(View, { testID, style: { padding: 12 } }, h(Text, { style: { color: color.text } }, 'This phone could not draw the 3D view; the renders below show the part.'));
  }
  return h(
    View,
    {
      testID,
      accessible: true,
      role: 'img',
      accessibilityLabel,
      accessibilityHint: 'Drag to turn it.',
      style: { width: '100%', aspectRatio: 1, borderRadius: 12, overflow: 'hidden', backgroundColor: color.tile },
      onLayout: (e: { nativeEvent: { layout: { width: number } } }) => {
        width.current = e.nativeEvent.layout.width;
      },
      ...pan.panHandlers,
    },
    h(GLView, { key, style: { flex: 1 }, onContextCreate: (gl: ExpoWebGLRenderingContext) => void onContextCreate(gl as GlContext) }),
  );
}

async function openPdf(base64: string): Promise<void> {
  await Print.printAsync({ uri: `data:application/pdf;base64,${base64}` });
}

/** The phone's camera, 3D view and print sheet for the design cards. */
export const expoCaptureDevice: CaptureDevice = {
  Camera,
  ModelView,
  openPdf,
};
