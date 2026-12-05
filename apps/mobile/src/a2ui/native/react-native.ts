// React Native's own host components for the renderer. The app (M1-11)
// imports this module; tests use string host types instead, so this file is
// not exercised under Node (react-native is the app's dependency, not this
// package's).

import { BackHandler, Image, Modal, Pressable, ScrollView, Text, TextInput, useColorScheme, View } from 'react-native';
import Svg, { Circle, Path, Rect } from 'react-native-svg';
import type { NativePrimitives } from './primitives.ts';

export const reactNativePrimitives: NativePrimitives = {
  View,
  Text,
  Pressable,
  TextInput,
  Image,
  ScrollView,
  Modal,
  Svg,
  Path,
  Rect,
  Circle,
  useColorScheme,
  backHandler: BackHandler,
};
