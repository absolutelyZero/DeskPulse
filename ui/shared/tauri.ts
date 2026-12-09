type InvokeArguments = Record<string, unknown> | Uint8Array;

export type UnlistenFn = () => void;

interface EventPayload<T> {
  event: string;
  id: number;
  payload: T;
}

declare global {
  interface Window {
    __TAURI__: {
      core: {
        invoke<T = unknown>(command: string, args?: InvokeArguments): Promise<T>;
      };
      event: {
        listen<T = unknown>(
          event: string,
          handler: (event: EventPayload<T>) => void,
        ): Promise<UnlistenFn>;
      };
    };
  }
}

export function invoke<T = unknown>(command: string, args?: InvokeArguments): Promise<T> {
  return window.__TAURI__.core.invoke<T>(command, args);
}

/** 订阅后端事件；返回的函数用于取消订阅。 */
export function listen<T = unknown>(
  event: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  return window.__TAURI__.event.listen<T>(event, (received) => handler(received.payload));
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export interface Region {
  x: number;
  y: number;
  width: number;
  height: number;
}
