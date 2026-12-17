// Transporte de la interfaz (#1232): en el escritorio, el puente de Tauri de siempre; en la
// versión web local (`omabot web`), un WebSocket a `/ws` con el mismo nombre de comandos.
//
// Protocolo del WebSocket, JSON por mensaje:
// - Primer mensaje del cliente: `{"auth":"TOKEN"}`.
// - Llamada: `{"id":N,"cmd":"<comando de Tauri>","args":{...}}`.
// - Respuesta: `{"id":N,"ok":valor}` o `{"id":N,"err":"texto"}`.
// - Eventos del servidor: `{"event":"omabot:event"|"omabot:connection","payload":...}`.
// `upload_attachment` manda `{name, mime, data}` con los bytes en base64 y `attachment_bytes`
// devuelve base64; aquí se convierten para que `api.ts` reciba lo mismo que en el escritorio.

import {
  Channel,
  invoke as tauriInvoke,
  isTauri as tauriIsTauri,
  type InvokeArgs,
  type InvokeOptions,
} from '@tauri-apps/api/core';
import { listen as tauriListen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';

export { Channel };
export type { InvokeArgs, InvokeOptions, UnlistenFn };

export interface TransportEvent<T> {
  event: string;
  id: number;
  payload: T;
}

export interface Transport {
  invoke<T>(cmd: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T>;
  listen<T>(event: string, handler: (event: TransportEvent<T>) => void): Promise<UnlistenFn>;
}

/** El de siempre: llama directamente a Tauri, sin tocar argumentos ni respuestas. */
export const tauriTransport: Transport = {
  invoke: (cmd, args, options) => tauriInvoke(cmd, args, options),
  listen: (event, handler) => tauriListen(event, handler),
};

/** `true` en la interfaz compilada con `npm run build:web`. */
export function isWeb(): boolean {
  return import.meta.env?.MODE === 'web';
}

/** Hay puente nativo de Tauri (nunca en la versión web). */
export function isTauri(): boolean {
  return !isWeb() && tauriIsTauri();
}

/** Etiqueta de la ventana: en la web solo existe la principal. */
export function windowLabel(): string {
  return isWeb() ? 'main' : getCurrentWindow().label;
}

/** Foco de la ventana nativa; en la web no hay ventana propia que vigilar. */
export function onWindowFocusChanged(handler: (focused: boolean) => void): Promise<UnlistenFn> {
  if (isWeb()) return Promise.resolve(() => {});
  return getCurrentWindow().onFocusChanged(({ payload }) => handler(payload));
}

let current: Transport | null = null;

/** Fija el transporte (la web, al arrancar; las pruebas, el suyo). */
export function setTransport(transport: Transport | null): void {
  current = transport;
}

function active(): Transport {
  if (current) return current;
  if (isWeb()) throw new Error('La versión web todavía no está conectada.');
  return tauriTransport;
}

export function invoke<T>(cmd: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> {
  try {
    return active().invoke<T>(cmd, args, options);
  } catch (error) {
    return Promise.reject(error instanceof Error ? error.message : error);
  }
}

export function listen<T>(event: string, handler: (event: TransportEvent<T>) => void): Promise<UnlistenFn> {
  try {
    return active().listen<T>(event, handler);
  } catch (error) {
    return Promise.reject(error instanceof Error ? error.message : error);
  }
}

// ── WebSocket ──

/** Lo que se usa de un WebSocket (el del navegador o uno falso en las pruebas). */
export interface SocketLike {
  readonly readyState: number;
  send(data: string): void;
  close(code?: number, reason?: string): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

export interface WebTransportOptions {
  url: string;
  /** Lo que se manda en `{"auth":…}` al abrir. */
  auth: string;
  socket?: (url: string) => SocketLike;
  /** Abre un enlace http(s) fuera de la página. */
  openUrl?: (url: string) => void;
  setTimer?: (run: () => void, ms: number) => unknown;
  clearTimer?: (timer: unknown) => void;
  maxAttachmentBytes?: number;
}

export interface WebTransport extends Transport {
  close(): void;
}

/** El mismo límite por fichero que aplica omabotd por defecto al escritorio (50 MB). */
export const WEB_MAX_ATTACHMENT_BYTES = 50 * 1024 * 1024;
const OPEN = 1;
const BACKOFF_MIN_MS = 500;
const BACKOFF_MAX_MS = 10_000;
const CLOSED = 'Se ha cerrado la conexión con omaBOT web.';

/** Comandos que la página resuelve sola, sin servidor. */
const LOCAL: Record<string, (args: InvokeArgs | undefined, open: (url: string) => void) => unknown> = {
  // La pestaña no sabe de workspaces de Hyprland: la visibilidad la da `document`.
  visibility: () => true,
  // Sin avisos del escritorio (notify-send): la bandeja «Te necesita» sigue en la página.
  notify: () => null,
  open_url: (args, open) => {
    const url = (args as { url?: unknown } | undefined)?.url;
    if (typeof url !== 'string' || !/^https?:\/\//i.test(url)) throw 'Solo se abren enlaces http(s).';
    open(url);
    return null;
  },
};

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

export function base64ToBytes(data: string): ArrayBuffer {
  const binary = atob(data);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out.buffer;
}

function header(options: InvokeOptions | undefined, name: string): string {
  const headers = options?.headers;
  const raw = headers instanceof Headers ? headers.get(name) : (headers as Record<string, string> | undefined)?.[name];
  if (!raw) return '';
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function webArgs(cmd: string, args: InvokeArgs | undefined, options: InvokeOptions | undefined, max: number): unknown {
  if (cmd !== 'upload_attachment') return args ?? {};
  const bytes = args instanceof Uint8Array ? args : args instanceof ArrayBuffer ? new Uint8Array(args) : null;
  if (!bytes) throw 'se esperaban los bytes del fichero';
  if (bytes.length > max) {
    throw `El fichero supera el tamaño máximo de un adjunto (${Math.round(max / (1024 * 1024))} MB).`;
  }
  const mime = header(options, 'x-mime');
  return { name: header(options, 'x-name'), mime: mime || null, data: bytesToBase64(bytes) };
}

function webResult(cmd: string, value: unknown): unknown {
  if (cmd === 'attachment_bytes' && typeof value === 'string') return base64ToBytes(value);
  return value;
}

/** Transporte por WebSocket con reconexión. Las llamadas hechas mientras conecta esperan. */
export function createWebTransport(options: WebTransportOptions): WebTransport {
  const open = options.socket ?? ((url: string) => new WebSocket(url) as unknown as SocketLike);
  const openUrl = options.openUrl ?? ((url: string) => void window.open(url, '_blank', 'noopener,noreferrer'));
  const setTimer = options.setTimer ?? ((run, ms) => setTimeout(run, ms));
  const clearTimer = options.clearTimer ?? ((timer) => clearTimeout(timer as ReturnType<typeof setTimeout>));
  const max = options.maxAttachmentBytes ?? WEB_MAX_ATTACHMENT_BYTES;
  const listeners = new Map<string, Set<(event: TransportEvent<unknown>) => void>>();
  const pending = new Map<number, { cmd: string; resolve: (v: unknown) => void; reject: (e: unknown) => void }>();
  let queue: string[] = [];
  let nextId = 1;
  let eventId = 0;
  let socket: SocketLike | null = null;
  let ready = false;
  let closed = false;
  let backoff = BACKOFF_MIN_MS;
  let timer: unknown = null;

  const emit = (event: string, payload: unknown) => {
    const event_ = { event, id: ++eventId, payload };
    for (const handler of [...(listeners.get(event) ?? [])]) handler(event_);
  };

  const fail = (reason: string) => {
    for (const [, call] of pending) call.reject(reason);
    pending.clear();
    queue = [];
  };

  const connect = () => {
    timer = null;
    if (closed) return;
    ready = false;
    const ws = open(options.url);
    socket = ws;
    ws.onopen = () => {
      if (socket !== ws) return;
      ws.send(JSON.stringify({ auth: options.auth }));
      ready = true;
      backoff = BACKOFF_MIN_MS;
      const waiting = queue;
      queue = [];
      for (const line of waiting) ws.send(line);
    };
    ws.onmessage = ({ data }) => {
      if (socket !== ws || typeof data !== 'string') return;
      let msg: { id?: unknown; ok?: unknown; err?: unknown; event?: unknown; payload?: unknown };
      try {
        msg = JSON.parse(data);
      } catch {
        return;
      }
      if (typeof msg.event === 'string') {
        emit(msg.event, msg.payload);
        return;
      }
      if (typeof msg.id !== 'number') return;
      const call = pending.get(msg.id);
      if (!call) return;
      pending.delete(msg.id);
      if ('err' in msg) call.reject(msg.err);
      else call.resolve(webResult(call.cmd, msg.ok));
    };
    ws.onerror = () => {};
    ws.onclose = () => {
      if (socket !== ws) return;
      socket = null;
      ready = false;
      fail(CLOSED);
      if (closed) return;
      const retry = backoff;
      backoff = Math.min(backoff * 2, BACKOFF_MAX_MS);
      emit('omabot:connection', { state: 'disconnected', socket: 'web', error: CLOSED, retry_in_ms: retry });
      timer = setTimer(connect, retry);
    };
  };

  connect();

  return {
    invoke<T>(cmd: string, args?: InvokeArgs, invokeOptions?: InvokeOptions): Promise<T> {
      const local = LOCAL[cmd];
      if (local) {
        try {
          return Promise.resolve(local(args, openUrl) as T);
        } catch (error) {
          return Promise.reject(error);
        }
      }
      if (closed) return Promise.reject(CLOSED);
      let payload: unknown;
      try {
        payload = webArgs(cmd, args, invokeOptions, max);
      } catch (error) {
        return Promise.reject(error);
      }
      const id = nextId++;
      const line = JSON.stringify({ id, cmd, args: payload });
      return new Promise<T>((resolve, reject) => {
        pending.set(id, { cmd, resolve: resolve as (v: unknown) => void, reject });
        if (ready && socket?.readyState === OPEN) socket.send(line);
        else queue.push(line);
      });
    },
    listen<T>(event: string, handler: (event: TransportEvent<T>) => void): Promise<UnlistenFn> {
      const set = listeners.get(event) ?? new Set();
      listeners.set(event, set);
      const h = handler as (event: TransportEvent<unknown>) => void;
      set.add(h);
      return Promise.resolve(() => void set.delete(h));
    },
    close() {
      closed = true;
      if (timer !== null) clearTimer(timer);
      timer = null;
      const ws = socket;
      socket = null;
      ready = false;
      fail(CLOSED);
      ws?.close();
    },
  };
}

/** Lee el token del fragmento (`#t=…`), lo quita de la barra y lo guarda en la pestaña. */
export function takeWebToken(
  location: Pick<Location, 'hash' | 'pathname' | 'search'>,
  storage: Pick<Storage, 'getItem' | 'setItem'>,
  replace: (url: string) => void,
): string | null {
  const fromHash = new URLSearchParams(location.hash.replace(/^#/, '')).get('t');
  if (fromHash) {
    storage.setItem('omabot:web-token', fromHash);
    replace(location.pathname + location.search);
    return fromHash;
  }
  return storage.getItem('omabot:web-token');
}

/** URL del WebSocket en el mismo origen que sirve la página. */
export function webSocketUrl(location: Pick<Location, 'protocol' | 'host'>): string {
  return `${location.protocol === 'https:' ? 'wss:' : 'ws:'}//${location.host}/ws`;
}
