/**
 * How the interface talks to the engine.
 *
 * Inside the desktop application it is Tauri's IPC (`invoke` for commands, window
 * events for the stream the engine publishes, the `noir://` protocol for artwork).
 * In a plain browser - development against `noir-devserver`, end-to-end tests - the
 * same commands go over HTTP and the events arrive as server-sent events.
 * Nothing above this file knows which one it is.
 */
import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { EventMap, EventName, IpcErrorShape } from '@/types/api';

export class EngineError extends Error {
  readonly code: string;
  readonly retryable: boolean;
  constructor(shape: IpcErrorShape) {
    super(shape.message);
    this.name = 'EngineError';
    this.code = shape.code;
    this.retryable = shape.retryable;
  }
}

export type Unsubscribe = () => void;

export interface SaveDialogOptions {
  title: string;
  /** The name the dialog starts with. */
  fileName: string;
  /** The folder it opens in; empty: the pictures folder. */
  directory: string;
  /** What the file will be: the dialog offers that type and no other. */
  format: 'png' | 'jpg';
}

export interface Transport {
  readonly kind: 'tauri' | 'http';
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  on<E extends EventName>(event: E, handler: (payload: EventMap[E]) => void): Unsubscribe;
  /** Fires when the link to the engine came back after it was lost (browser only). */
  onReconnect(handler: () => void): Unsubscribe;
  /** The address of an artwork cache key. */
  artUrl(key: string): string;
  /** The operating system's "choose a folder" dialog; `null` when cancelled or unavailable. */
  pickFolder(): Promise<string | null>;
  /**
   * The operating system's "Save As" dialog for a picture, opened on the suggested name in the folder given (the pictures
   * folder when there is none). Resolves with the path chosen once the dialog has closed; `null` when it was cancelled or
   * there is no such dialog (a browser).
   */
  chooseSavePath(options: SaveDialogOptions): Promise<string | null>;
  setFullscreen(on: boolean): Promise<void>;
  /** Whether the window is full screen now, as the window manager has it. */
  isFullscreen(): Promise<boolean>;
  /**
   * Fires when the window goes into or out of full screen, whoever asked for it: the window manager can do it on its
   * own (i3's `fullscreen toggle`, a tiling manager's key), and the player has to follow.
   */
  onFullscreenChange(handler: (on: boolean) => void): Unsubscribe;
}

export const EVENT_NAMES: EventName[] = [
  'scan-progress',
  'sync-progress',
  'discovery',
  'discoveries-changed',
  'library-changed',
  'metadata-queue',
  'connectivity',
  'player-state',
  'player-ended',
  'settings-changed',
  'discord-status',
  'notice',
];

function toEngineError(e: unknown): EngineError {
  if (e instanceof EngineError) return e;
  if (e && typeof e === 'object' && 'code' in e && 'message' in e) {
    const s = e as Partial<IpcErrorShape>;
    return new EngineError({
      code: String(s.code),
      message: String(s.message),
      retryable: Boolean(s.retryable),
    });
  }
  return new EngineError({
    code: 'internal',
    message: typeof e === 'string' ? e : 'Something went wrong inside NOIR.',
    retryable: false,
  });
}

// ---------------------------------------------------------------------------
// Desktop
// ---------------------------------------------------------------------------

function createTauriTransport(): Transport {
  return {
    kind: 'tauri',
    async call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      try {
        return await invoke<T>('noir_engine', { command, args: args ?? null });
      } catch (e) {
        throw toEngineError(e);
      }
    },
    on(event, handler) {
      let off: (() => void) | undefined;
      let cancelled = false;
      void listen<EventMap[typeof event]>(event, (e) => handler(e.payload)).then((unlisten) => {
        if (cancelled) unlisten();
        else off = unlisten;
      });
      return () => {
        cancelled = true;
        off?.();
      };
    },
    onReconnect: () => () => {},
    artUrl: (key) => convertFileSrc(`art/${key}`, 'noir'),
    // The dialogs are opened by the shell (src-tauri/src/dialogs.rs), as children of the window that is on screen: the
    // dialog plugin's own would, on Linux, be a window of its own that a window manager can hide behind a full-screen one.
    async pickFolder() {
      const chosen = await invoke<string | null>('choose_folder', { request: { title: 'Choose Your Media Folder', directory: null } });
      return typeof chosen === 'string' && chosen !== '' ? chosen : null;
    },
    async chooseSavePath({ title, fileName, directory, format }) {
      const chosen = await invoke<string | null>('choose_save_path', {
        request: { title, fileName, directory: directory || null, format },
      });
      return typeof chosen === 'string' && chosen !== '' ? chosen : null;
    },
    async setFullscreen(on) {
      await getCurrentWindow().setFullscreen(on);
    },
    // not the window layer's `isFullscreen()`: it only knows what it was asked to do itself (see src-tauri/src/fullscreen.rs)
    isFullscreen: () => invoke<boolean>('window_is_fullscreen'),
    onFullscreenChange(handler) {
      let cancelled = false;
      let off: (() => void) | undefined;
      void listen<boolean>('window-fullscreen', (e) => handler(Boolean(e.payload))).then((fn) => {
        if (cancelled) fn();
        else off = fn;
      });
      return () => {
        cancelled = true;
        off?.();
      };
    },
  };
}

// ---------------------------------------------------------------------------
// Browser (development and tests): HTTP + server-sent events
// ---------------------------------------------------------------------------

function createHttpTransport(): Transport {
  type Handler = (payload: unknown) => void;
  const handlers = new Map<string, Set<Handler>>();
  const reconnects = new Set<() => void>();
  let source: EventSource | null = null;
  let lost = false;

  const ensureSource = () => {
    if (source || typeof EventSource === 'undefined') return;
    const es = new EventSource('/events');
    es.onopen = () => {
      if (lost) {
        lost = false;
        reconnects.forEach((fn) => fn());
      }
    };
    es.onerror = () => {
      lost = true;
    };
    for (const name of EVENT_NAMES) {
      es.addEventListener(name, (ev) => {
        let payload: unknown;
        try {
          payload = JSON.parse((ev as MessageEvent<string>).data);
        } catch {
          return;
        }
        handlers.get(name)?.forEach((fn) => fn(payload));
      });
    }
    source = es;
  };

  return {
    kind: 'http',
    async call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      let response: Response;
      try {
        response = await fetch(`/api/${command}`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify(args ?? null),
        });
      } catch {
        throw new EngineError({
          code: 'transport',
          message: 'NOIR cannot reach its engine. Is it still running?',
          retryable: true,
        });
      }
      const text = await response.text();
      let body: unknown = null;
      try {
        body = text ? JSON.parse(text) : null;
      } catch {
        /* not JSON */
      }
      if (!response.ok) {
        const shape = (body as { error?: IpcErrorShape } | null)?.error;
        throw toEngineError(
          shape ?? { code: 'internal', message: `The engine answered ${response.status}.`, retryable: false },
        );
      }
      return body as T;
    },
    on(event, handler) {
      ensureSource();
      let set = handlers.get(event);
      if (!set) handlers.set(event, (set = new Set()));
      set.add(handler as Handler);
      return () => set!.delete(handler as Handler);
    },
    onReconnect(handler) {
      ensureSource();
      reconnects.add(handler);
      return () => reconnects.delete(handler);
    },
    artUrl: (key) => `/art/${key}`,
    pickFolder: async () => null,
    // A browser has no native Save dialog. Tests stand in for the person with `window.__NOIR_SAVE_DIALOG__`.
    async chooseSavePath(options) {
      const stand = (window as unknown as { __NOIR_SAVE_DIALOG__?: (o: SaveDialogOptions) => string | null | Promise<string | null> })
        .__NOIR_SAVE_DIALOG__;
      return stand ? ((await stand(options)) ?? null) : null;
    },
    async setFullscreen(on) {
      if (on) await document.documentElement.requestFullscreen?.();
      else if (document.fullscreenElement) await document.exitFullscreen();
    },
    isFullscreen: async () => Boolean(document.fullscreenElement),
    onFullscreenChange(handler) {
      const changed = () => handler(Boolean(document.fullscreenElement));
      document.addEventListener('fullscreenchange', changed);
      return () => document.removeEventListener('fullscreenchange', changed);
    },
  };
}

// ---------------------------------------------------------------------------

const insideTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

let current: Transport = insideTauri ? createTauriTransport() : createHttpTransport();

/** The transport in use. Tests replace it with `setTransport`. */
export const transport: Transport = new Proxy({} as Transport, {
  get: (_target, prop) => Reflect.get(current, prop),
});

export function setTransport(t: Transport): void {
  current = t;
}

export function isDesktop(): boolean {
  return current.kind === 'tauri';
}
