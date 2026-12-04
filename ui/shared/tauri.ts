type InvokeArguments = Record<string, unknown> | Uint8Array;

declare global {
  interface Window {
    __TAURI__: {
      core: {
        invoke<T = unknown>(command: string, args?: InvokeArguments): Promise<T>;
      };
    };
  }
}

export function invoke<T = unknown>(command: string, args?: InvokeArguments): Promise<T> {
  return window.__TAURI__.core.invoke<T>(command, args);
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
