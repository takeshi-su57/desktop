import { contextBridge, ipcRenderer } from 'electron';
import {
  CONTROL_CHANGED,
  channel,
  type ApiMethod,
  type ControlState,
  type DesktopApi,
} from '../shared/ipc';

const call =
  (method: ApiMethod) =>
  (...args: unknown[]): Promise<never> =>
    ipcRenderer.invoke(channel(method), ...args) as Promise<never>;

const api: DesktopApi = {
  version: call('version'),
  getServerUrl: call('getServerUrl'),
  setServerUrl: call('setServerUrl'),
  pingServer: call('pingServer'),
  listDisplays: call('listDisplays'),
  capture: call('capture'),
  getControl: call('getControl'),
  setControlAllowed: call('setControlAllowed'),
  runAction: call('runAction'),
  onControl: (listener) => {
    const handler = (_event: unknown, state: ControlState) => {
      listener(state);
    };
    ipcRenderer.on(CONTROL_CHANGED, handler);
    return () => ipcRenderer.off(CONTROL_CHANGED, handler);
  },
};

contextBridge.exposeInMainWorld('desktop', api);
