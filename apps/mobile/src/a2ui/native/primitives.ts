// The React Native host components the renderer draws with. They are
// injected rather than imported so the renderer runs under Node in tests
// (with plain string host types) and on device with React Native's own
// (native/react-native.ts).

/** Anything React can render as an element type. */
export type HostComponent = unknown;

export interface NativePrimitives {
  View: HostComponent;
  Text: HostComponent;
  Pressable: HostComponent;
  TextInput: HostComponent;
  Image: HostComponent;
  ScrollView: HostComponent;
  Modal: HostComponent;
  /**
   * A slider (`minimumValue`, `maximumValue`, `step`, `value`,
   * `onValueChange`), such as @react-native-community/slider. React Native
   * has none built in; without one, Slider falls back to a number field.
   */
  Slider?: HostComponent;
  /**
   * react-native-svg's elements, for the app's line icons and progress
   * rings (src/theme/icons.ts). Without them an icon draws as an empty box
   * of its size, still with its text or accessibility label beside it.
   */
  Svg?: HostComponent;
  Path?: HostComponent;
  Rect?: HostComponent;
  Circle?: HostComponent;
  /**
   * React Native's `useColorScheme` hook: the phone's light or dark
   * setting, which the app's theme follows. Called once per render of the
   * app's root; without it the app is light.
   */
  useColorScheme?: () => string | null | undefined;
  /** Android's Back button (React Native's `BackHandler`): Back closes the open screen. */
  backHandler?: {
    addEventListener: (event: 'hardwareBackPress', handler: () => boolean) => { remove: () => void };
  };
}
