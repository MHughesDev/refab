import { createContext, useContext } from "react";
import { tauriApi, type TrayApi } from "./api";
import { windowApi, type WindowApi } from "./server";

/** The commands the window uses; tests pass a fake. */
export const ApiContext = createContext<TrayApi>(tauriApi);

export function useApi(): TrayApi {
  return useContext(ApiContext);
}

/** The server's API, over the `api` command; tests pass one over a fake. */
export const ServerContext = createContext<WindowApi>(windowApi(tauriApi));

export function useServer(): WindowApi {
  return useContext(ServerContext);
}
