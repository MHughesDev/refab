import { createContext, useContext } from "react";
import { tauriApi, type TrayApi } from "./api";

/** The commands the window uses; tests pass a fake. */
export const ApiContext = createContext<TrayApi>(tauriApi);

export function useApi(): TrayApi {
  return useContext(ApiContext);
}
