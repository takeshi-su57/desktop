import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import {
  BrowserWindow,
  app,
  globalShortcut,
  ipcMain,
  session,
  type IpcMainInvokeEvent,
} from 'electron';
import type { ComputerAction } from '../shared/actions';
import { CONTROL_CHANGED, channel, type ApiMethod, type DesktopApi } from '../shared/ipc';
import { ComputerController } from './computer/controller';
import { loadInputDriver, type InputDriver } from './computer/input';
import { captureDisplay, listDisplays, toScreenPoint } from './computer/screen';
import { pingServer } from './ping';
import { Settings } from './settings';

const STOP_SHORTCUT = 'Ctrl+Shift+F12';

const devUrl = app.isPackaged ? undefined : process.env.ELECTRON_RENDERER_URL;
const pageFile = join(import.meta.dirname, '../renderer/index.html');
const pageUrl = devUrl ?? pathToFileURL(pageFile).href;

let window: BrowserWindow | null = null;

function createWindow(): void {
  window = new BrowserWindow({
    width: 960,
    height: 760,
    minWidth: 640,
    minHeight: 480,
    title: 'LuckyPlans',
    autoHideMenuBar: true,
    webPreferences: {
      preload: join(import.meta.dirname, '../preload/index.cjs'),
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
    },
  });
  // The window shows our own page only: no pop-ups, no leaving it.
  window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  window.webContents.on('will-navigate', (event) => {
    event.preventDefault();
  });
  window.on('closed', () => {
    window = null;
  });
  void (devUrl ? window.loadURL(devUrl) : window.loadFile(pageFile));
}

/** Only our own page, in the top frame of our window, may call the main process. */
function isOurPage(event: IpcMainInvokeEvent): boolean {
  const frame = event.senderFrame;
  return (
    event.sender === window?.webContents &&
    frame === event.sender.mainFrame &&
    new URL(frame.url).href.split('#')[0] === new URL(pageUrl).href
  );
}

type Handlers = {
  [M in ApiMethod]: (
    ...args: Parameters<DesktopApi[M]>
  ) =>
    | Extract<Awaited<ReturnType<DesktopApi[M]>>, { ok: true }>['value']
    | Promise<Extract<Awaited<ReturnType<DesktopApi[M]>>, { ok: true }>['value']>;
};

function serve(handlers: Handlers): void {
  for (const [method, handler] of Object.entries(handlers)) {
    ipcMain.handle(channel(method as ApiMethod), async (event, ...args: unknown[]) => {
      if (!isOurPage(event)) return { ok: false, error: 'Not allowed.' };
      try {
        const value = await (handler as (...a: unknown[]) => unknown)(...args);
        return { ok: true, value };
      } catch (err) {
        return { ok: false, error: err instanceof Error ? err.message : String(err) };
      }
    });
  }
}

function start(): void {
  session.defaultSession.setPermissionRequestHandler((_contents, _permission, decide) => {
    decide(false);
  });

  const settings = new Settings(join(app.getPath('userData'), 'settings.json'));

  let driver: InputDriver | null = null;
  let unavailable: string | null = null;
  // No way to stop from the keyboard, no control.
  if (
    globalShortcut.register(STOP_SHORTCUT, () => {
      controller.setAllowed(false);
    })
  ) {
    try {
      driver = loadInputDriver();
    } catch (err) {
      unavailable = err instanceof Error ? err.message : String(err);
    }
  } else {
    unavailable = `Another program uses ${STOP_SHORTCUT}, the keys that stop control.`;
  }

  const controller = new ComputerController({
    driver,
    unavailable,
    stopShortcut: STOP_SHORTCUT,
    capture: captureDisplay,
    toScreenPoint,
    onChange: (state) => window?.webContents.send(CONTROL_CHANGED, state),
  });

  serve({
    version: () => app.getVersion(),
    getServerUrl: () => settings.serverUrl,
    setServerUrl: (url) => settings.setServerUrl(url),
    pingServer: () => pingServer(settings.serverUrl),
    listDisplays,
    capture: (displayId) => controller.look(displayId),
    getControl: () => controller.state(),
    setControlAllowed: (allowed: unknown) => {
      controller.setAllowed(allowed === true);
      return null;
    },
    runAction: (action: ComputerAction) => {
      controller.run(action);
      return null;
    },
  });

  createWindow();
}

// One copy at a time: two would fight over the mouse and the stop keys.
if (app.requestSingleInstanceLock()) {
  app.on('second-instance', () => {
    if (window?.isMinimized()) window.restore();
    window?.focus();
  });
  app.on('window-all-closed', () => {
    app.quit();
  });
  void app.whenReady().then(start);
} else {
  app.quit();
}
